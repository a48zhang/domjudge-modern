"""Start local PostgreSQL, CDS and a synthetic live camera; verify private MP4 playback."""
import datetime
import http.client
import http.server
import json
import os
from pathlib import Path
import secrets
import socket
import subprocess
import sys
import tempfile
import threading
import time


REPO = Path(__file__).resolve().parents[3]
CONTEST = "reaction-fixture"
MEDIA = f"/api/cds/contests/{CONTEST}/media"
FFMPEG = os.environ.get("CDS_FFMPEG", "ffmpeg")


class Camera(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200)
        self.send_header("Content-Type", "video/mp2t")
        self.end_headers()
        fps = ["-re", "-f", "lavfi", "-i", "testsrc2=size=128x72:rate=12"]
        with subprocess.Popen(
            [FFMPEG, "-nostdin", "-loglevel", "error", *fps,
             "-t", "16", "-c:v", "mpeg2video", "-f", "mpegts", "pipe:1"],
            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
        ) as producer:
            try:
                while data := producer.stdout.read1(8192):
                    self.wfile.write(data)
            except (BrokenPipeError, ConnectionResetError):
                pass
            finally:
                producer.terminate()


def free_port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def request(port, path, code, *, bearer=None, webhook=None, body=None):
    headers = {}
    if bearer:
        headers["Authorization"] = f"Bearer {bearer}"
    if webhook:
        headers["Webhook-Token"] = webhook
    if body is not None:
        headers["Content-Type"] = "application/json"
        body = json.dumps(body)
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
    try:
        conn.request("GET" if body is None else "POST", path, body=body, headers=headers)
        response = conn.getresponse()
        content = response.read()
        assert response.status == code, (path, response.status, content[:500])
        return response, content
    finally:
        conn.close()


def eventually(action, timeout):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if result := action():
            return result
        time.sleep(0.2)
    raise AssertionError(f"condition not reached within {timeout} seconds")


def main():
    token, public, restricted, viewer = (secrets.token_hex(32) for _ in range(4))
    pg_port, cds_port = free_port(), free_port()
    assert pg_port != cds_port
    with tempfile.TemporaryDirectory(prefix="cds-reaction-") as scratch:
        root = Path(scratch)
        pg, recordings = root / "pg", root / "recordings"
        share = ["-L", os.environ["DJ_PG_SHARE"]] if "DJ_PG_SHARE" in os.environ else []
        pg_env = os.environ.copy()
        if pg_lib := os.environ.get("DJ_PG_LIBRARY_PATH"):
            pg_env["LD_LIBRARY_PATH"] = pg_lib
        subprocess.run(
            ["initdb", "-D", pg, "-U", "fixture", "-A", "trust", "--no-locale", "-E", "UTF8", *share],
            env=pg_env, check=True, stdout=subprocess.DEVNULL,
        )
        subprocess.run(
            ["pg_ctl", "-D", pg, "-l", root / "pg.log", "-w", "-o",
             f"-h 127.0.0.1 -p {pg_port} -c unix_socket_directories=", "start"],
            env=pg_env, check=True, stdout=subprocess.DEVNULL,
        )
        try:
            with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Camera) as camera:
                thread = threading.Thread(target=camera.serve_forever, daemon=True)
                thread.start()
                stream = f"http://127.0.0.1:{camera.server_port}/camera.ts"
                env = {key: value for key, value in os.environ.items() if not key.startswith("CDS_")} | {
                    "CDS_BIND": f"127.0.0.1:{cds_port}",
                    "CDS_DATABASE_URL": f"postgresql://fixture@127.0.0.1:{pg_port}/postgres",
                    "CDS_ADMIN_TOKEN": token,
                    "CDS_WEBHOOK_TOKEN": public,
                    "CDS_RESTRICTED_WEBHOOK_TOKEN": restricted,
                    "CDS_PRESENTATION_TOKEN": viewer,
                    "CDS_RECORDINGS_DIR": str(recordings),
                    "CDS_FFMPEG": FFMPEG,
                }
                with (root / "cds.log").open("w") as log, subprocess.Popen(
                    [os.environ.get("CDS_BIN", REPO / "target/debug/domjudge-cds")],
                    env=env, stdout=log, stderr=subprocess.STDOUT,
                ) as cds:
                    try:
                        verify(cds, cds_port, stream, recordings, token, restricted, viewer)
                    except Exception:
                        print((root / "cds.log").read_text(), file=sys.stderr)
                        raise
                    finally:
                        cds.terminate()
                        camera.shutdown()
                        thread.join()
        finally:
            subprocess.run(
                ["pg_ctl", "-D", pg, "-m", "fast", "-w", "stop"], env=pg_env,
                check=True, stdout=subprocess.DEVNULL,
            )


def verify(cds, port, stream, recordings, token, webhook, viewer):
    def ready():
        assert cds.poll() is None, f"CDS exited with status {cds.returncode}"
        try:
            return request(port, "/healthz", 204)
        except ConnectionRefusedError:
            return None

    eventually(ready, 8)
    request(port, MEDIA, 201, bearer=token, body={
        "kind": "camera_stream", "owner_ref": "t1", "name": "Synthetic camera",
        "url": stream, "public": False,
    })
    end = datetime.datetime.now(datetime.timezone.utc).isoformat()
    request(port, "/api/cds/webhooks/restricted", 204, webhook=webhook, body={
        "contest_id": CONTEST,
        "notifications": [
            {"type": "submissions", "id": "s1", "data": {"id": "s1", "team_id": "t1"}},
            {"type": "judgements", "id": "j1", "data": {
                "id": "j1", "submission_id": "s1", "judgement_type_id": "AC", "end_time": end,
            }},
        ],
    })

    def recorded():
        _, body = request(port, MEDIA, 200, bearer=viewer)
        return [asset for asset in json.loads(body) if asset["kind"] == "reaction_video"]

    reaction, = eventually(recorded, 40)
    assert reaction["owner_ref"] == "s1"
    _, anonymous = request(port, MEDIA, 200)
    assert json.loads(anonymous) == []
    request(port, reaction["url"], 403)
    response, clip = request(port, reaction["url"], 200, bearer=viewer)
    assert response.getheader("Content-Type") == "video/mp4"
    recorded_file, = recordings.glob("*.mp4")
    assert recorded_file.read_bytes() == clip
    probe = json.loads(subprocess.check_output([
        "ffprobe", "-v", "error", "-select_streams", "v:0",
        "-show_entries", "stream=codec_name,width,height:format=duration",
        "-of", "json", recorded_file,
    ]))
    assert probe["streams"] == [{"codec_name": "h264", "width": 128, "height": 72}]
    duration = float(probe["format"]["duration"])
    assert 11.9 <= duration <= 12.1, probe
    print(f"AC -> restricted H.264 MP4 ({duration:.2f}s, {len(clip)} bytes); authorized HTTP 200, anonymous HTTP 403.")


if __name__ == "__main__":
    main()
