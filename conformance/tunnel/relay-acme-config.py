"""Start the pinned production-mode relay against a loopback ACME directory stub."""
import http.server
import os
from pathlib import Path
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time
import tomllib

ROOT = Path(__file__).resolve().parents[2]
TEMPLATE = ROOT / "apps/tunnel/relay-v1.6.0.toml.example"

def free_ports():
    with socket.socket() as http, socket.socket() as https, socket.socket(type=socket.SOCK_DGRAM) as udp:
        for sock in (http, https, udp):
            sock.bind(("127.0.0.1", 0))
        return tuple(sock.getsockname()[1] for sock in (http, https, udp))

def listen_ready(port):
    try:
        with socket.create_connection(("127.0.0.1", port), timeout=.25):
            return True
    except OSError:
        return False

def main(wrapper, relay):
    version = subprocess.check_output([relay, "--version"], text=True).strip()
    assert version == "iroh-relay 1.6.0", version
    ids = [next(line.split("=", 1)[1] for line in subprocess.check_output(
        [wrapper, "keygen"], text=True).splitlines() if line.startswith("endpoint_id="))
        for _ in range(2)]
    seen = threading.Event()

    class Directory(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            if self.path == "/directory":
                seen.set()
            self.send_error(503, "Fixture intentionally stops before issuing certificates")
        def log_message(self, *args):
            pass

    with tempfile.TemporaryDirectory(prefix="relay-acme-test-") as scratch:
        work = Path(scratch)
        state = work / "acme-cache"
        state.mkdir()
        with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Directory) as server:
            thread = threading.Thread(target=server.serve_forever, daemon=True)
            thread.start()
            http_port, https_port, udp_port = free_ports()
            rendered = TEMPLATE.read_text()
            for a, b in (
                ("[::]:80", f"127.0.0.1:{http_port}"),
                ("[::]:443", f"127.0.0.1:{https_port}"),
                ("[::]:7842", f"127.0.0.1:{udp_port}"),
                ("https://relay.example.org/", f"http://127.0.0.1:{https_port}/"),
                ("<connector-endpoint-id>", ids[0]),
                ("<venue-endpoint-id>", ids[1]),
                ("/var/lib/domjudge-relay/acme", str(state)),
            ):
                rendered = rendered.replace(a, b)
            config = tomllib.loads(rendered)
            assert config["tls"]["cert_mode"] == "LetsEncrypt" and config["tls"]["prod_tls"]
            (work / "relay.toml").write_text(rendered)
            runenv = {**os.environ, "DOJ_IROH_RELAY": relay,
                      "DOJ_RELAY_CONFIG": str(work / "relay.toml"),
                      "IROH_RELAY_ACME_URL": f"http://127.0.0.1:{server.server_port}/directory",
                      "NO_PROXY": "*", "no_proxy": "*"}
            # This test's only request is to its own disposable local server.
            for name in ("HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"):
                runenv.pop(name, None)
                runenv.pop(name.lower(), None)
            runenv.pop("IROH_RELAY_ACME_CA", None)
            log = work / "relay.log"
            with log.open("w") as output:
                proc = subprocess.Popen([wrapper, "relay"], env=runenv, cwd=work,
                                        stdout=output, stderr=subprocess.STDOUT, start_new_session=True)
                try:
                    assert seen.wait(12), log.read_text()
                    until = time.monotonic() + 3
                    while not (listen_ready(http_port) and listen_ready(https_port)):
                        assert proc.poll() is None and time.monotonic() < until, log.read_text()
                        time.sleep(.05)
                    assert proc.poll() is None, log.read_text()
                    print("RELAY_ACME_TEMPLATE_OK: actual 1.6.0 opened loopback listeners and fetched only the local directory stub; no issuance")
                finally:
                    try:
                        os.killpg(proc.pid, signal.SIGTERM)
                    except ProcessLookupError:
                        pass
                    proc.wait(timeout=5)
                    server.shutdown()
                    thread.join(timeout=3)

if __name__ == "__main__":
    if len(sys.argv) != 3:
        raise SystemExit(f"Usage: {sys.argv[0]} <domjudge-tunnel> <iroh-relay-1.6.0>")
    main(*(str(Path(p).resolve(strict=True)) for p in sys.argv[1:]))
