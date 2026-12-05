"""Disposable PostgreSQL + real control HTTP + runner isolate-init circuit breaker.

Run as a regular user with a built control server/runner and a PostgreSQL bin directory:

    DJ_SERVER_BIN=target/debug/domjudge-server DJ_RUNNER_BIN=target/debug/domjudge-runner \
      DJ_PG_BIN=/usr/lib/postgresql/17/bin python3 conformance/judgehost/host-fuse.py

The runner process reports the init failure. Healthy-peer and manually recovered claims
use the HTTP worker protocol; this fixture does not execute tasks on either of those claims.
"""
import json
import os
from pathlib import Path
import secrets
import socket
import subprocess
import tempfile
import time
from urllib.error import HTTPError, URLError
from urllib.request import ProxyHandler, Request, build_opener
from uuid import uuid4


def port():
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        return listener.getsockname()[1]


def wait_until(probe):
    for _ in range(160):
        if value := probe():
            return value
        time.sleep(0.1)
    raise AssertionError("timed out waiting for local fixture")


def stop(process):
    if process.poll() is None:
        process.terminate()
        try:
            process.wait(timeout=3)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()


def run(root):
    pgbin = Path(os.environ["DJ_PG_BIN"]).resolve()
    control = Path(os.environ["DJ_SERVER_BIN"]).resolve()
    runner = Path(os.environ["DJ_RUNNER_BIN"]).resolve()
    pg_env = os.environ.copy()
    if libs := os.environ.get("DJ_PG_LIB"):
        pg_env["LD_LIBRARY_PATH"] = libs

    def pg(binary, *args, **kwargs):
        return subprocess.run([pgbin / binary, *args], env=pg_env, check=True, **kwargs)

    pg_port, http_port = port(), port()
    db = f"postgresql://fixture@127.0.0.1:{pg_port}/postgres"
    base = f"http://127.0.0.1:{http_port}"
    http = build_opener(ProxyHandler({}))
    control_env = {**os.environ, "DATABASE_URL": db, "DOMJUDGE_BIND": f"127.0.0.1:{http_port}",
                   "DOMJUDGE_JWT_SECRET": secrets.token_hex(32)}

    def request(path, method="GET", body=None, token=None, expect=200):
        headers = {} if token is None else {"Authorization": f"Bearer {token}"}
        data = None
        if body is not None:
            headers["Content-Type"] = "application/json"
            data = json.dumps(body).encode()
        req = Request(base + path, data, headers, method=method)
        try:
            response = http.open(req, timeout=5)
        except HTTPError as error:
            response = error
        with response:
            raw = response.read()
            assert response.status == expect, (method, path, response.status, expect, raw)
            return json.loads(raw) if raw else None

    def sql(statement):
        return pg("psql", "-XAt", "--set=ON_ERROR_STOP=1", "-d", db,
                  input=statement, capture_output=True, text=True).stdout.strip()

    def login(username):
        return request("/api/identity/login", "POST",
                       {"username": username, "password": password})["access_token"]

    def claim(host, token, expect):
        return request("/api/judging/tasks/claim", "POST", {"worker_id": host}, token, expect)

    pg("initdb", "-D", str(root / "pg"), "-U", "fixture", "--auth=trust", "--locale=C",
       "--encoding=UTF8", stdout=subprocess.DEVNULL)
    pg("pg_ctl", "-D", str(root / "pg"), "-l", str(root / "pg.log"), "-w", "start", "-o",
       f"-h 127.0.0.1 -p {pg_port} -c unix_socket_directories=", stdout=subprocess.DEVNULL)
    password = secrets.token_urlsafe(24)
    server = worker = None
    try:
        subprocess.run([control, "migrate"], env=control_env, check=True)
        subprocess.run([control, "bootstrap-admin", "fixture-admin"], env=control_env,
                       input=password + "\n", text=True, check=True)
        with (root / "server.log").open("w") as log:
            server = subprocess.Popen([control], env=control_env, stdout=log, stderr=log)

        def health():
            try:
                request("/healthz", expect=204)
                return True
            except URLError:
                return False

        wait_until(health)
        admin = login("fixture-admin")
        accounts = request("/api/identity/users/batch", "POST", {"accounts": [
            {"username": name, "password": password, "roles": [role]}
            for name, role in [("host-a", "judgehost"), ("host-b", "judgehost"), ("fixture-team", "team")]
        ]}, admin, 201)
        actor_a, actor_b, team = [entry["user"]["id"] for entry in accounts]
        host_a, host_b = [
            request("/api/judging/hosts", "POST", {"user_id": actor, "hostname": name}, admin, 201)["id"]
            for actor, name in [(actor_a, "host-a"), (actor_b, "host-b")]
        ]
        token_a, token_b = [
            request("/api/identity/tokens", "POST", {"scopes": ["judgehost"]}, login(name), 201)["token"]
            for name in ["host-a", "host-b"]
        ]
        p, version, language = [str(uuid4()) for _ in range(3)]
        sql(f"""
            INSERT INTO problems(id,external_id,name) VALUES ('{p}','fuse','Fuse fixture');
            INSERT INTO problem_versions(id,problem_id,manifest_hash,limits,validation_mode,testcases)
            VALUES ('{version}','{p}','fixture','{{}}','default','[]');
            INSERT INTO languages(id,name,extensions,compile_exec_hash)
            VALUES ('{language}','fixture',ARRAY['fixture'],'fixture');
        """)
        tasks = []
        payload = json.dumps({"command": ["/bin/true"], "limits": {
            "cpu_ms": 1000, "wall_ms": 2000, "memory_kib": 65536, "output_kib": 16, "processes": 1}})
        for priority in (3, 2, 1):
            submission, judging, task = [str(uuid4()) for _ in range(3)]
            tasks.append(task)
            sql(f"""
                INSERT INTO submissions(id,problem_id,problem_version_id,language_id,user_id,files_manifest)
                VALUES ('{submission}','{p}','{version}','{language}','{team}','[]');
                INSERT INTO judgings(id,submission_id,priority) VALUES ('{judging}','{submission}',{priority});
                INSERT INTO judge_tasks(id,judging_id,kind,status,payload)
                VALUES ('{task}','{judging}','compile','pending','{payload}');
            """)

        runner_env = {**os.environ, "DOJ_SERVER_URL": base, "DOJ_WORKER_TOKEN": token_a,
                      "DOJ_WORKER_ID": host_a, "DOJ_ISOLATE": str(root / "intentionally-absent-isolate"),
                      "DOJ_RUNNER_CACHE": str(root / "runner-cache"), "DOJ_POLL_MS": "50",
                      "DOJ_RUNNER_SLOTS": "1", "DOJ_BOX_ID_BASE": "34",
                      "NO_PROXY": "127.0.0.1", "no_proxy": "127.0.0.1",
                      "DOJ_S3_BUCKET": "unused-fixture", "DOJ_S3_REGION": "us-east-1",
                      "DOJ_S3_ENDPOINT": "http://127.0.0.1:1",
                      "AWS_ACCESS_KEY_ID": "fixture", "AWS_SECRET_ACCESS_KEY": "fixture-only"}
        runner_env.pop("DOJ_CPUSET", None)
        with (root / "runner.log").open("w") as log:
            worker = subprocess.Popen([runner], env=runner_env, stdout=log, stderr=log)
        first = tasks[0]

        def result():
            assert worker.poll() is None, (root / "runner.log").read_text()
            row = sql(f"SELECT result::text FROM judge_tasks WHERE id='{first}'")
            return json.loads(row) if row else None

        failed = wait_until(result)
        assert failed["verdict"] == "JE" and failed["internal_error_scope"] == "host", failed
        errors = request("/api/judging/errors", token=admin)
        assert [(e["judgehost_id"], e["scope"], e["resolved"]) for e in errors] == [(host_a, "host", False)]
        assert sql(f"SELECT enabled FROM judgehosts WHERE id='{host_a}'") == "f"
        claim(host_a, token_a, 204)
        assert claim(host_b, token_b, 200)["id"] == tasks[1]
        print("HOST_FUSE_AUTO_DISABLED healthy-peer-claimed")
        stop(worker)
        updated = request(f"/api/judging/hosts/{host_a}", "PATCH", {"enabled": True}, admin)
        assert updated["enabled"] is True
        assert claim(host_a, token_a, 200)["id"] == tasks[2]
        print("HOST_FUSE_REENABLED recovered-node-claimed")
    except Exception:
        for name in ("server.log", "runner.log"):
            path = root / name
            if path.exists():
                print(f"--- {name} ---\n{path.read_text()}")
        raise
    finally:
        if worker:
            stop(worker)
        if server:
            stop(server)
        pg("pg_ctl", "-D", str(root / "pg"), "-m", "immediate", "-w", "stop", stdout=subprocess.DEVNULL)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="dj-host-fuse-") as temporary:
        run(Path(temporary))
