#!/usr/bin/env python3
"""Exercise the real LAN gate and maintenance scripts using only synthetic units and stores."""

import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import time


ROOT = Path(__file__).resolve().parents[2]
STUB = r'''#!/usr/bin/env python3
import os
from pathlib import Path
import signal
import subprocess
import sys
import time

state = Path(os.environ["CAS_GATE_FIXTURE"])
home = state / "install"
args = sys.argv[1:]
name = Path(sys.argv[0]).name

def record(line):
    with (state / "events").open("a") as out:
        print(line, file=out)

if name == "systemctl":
    if args[:3] == ["show", "--property=ActiveState", "--value"]:
        print("active" if args[-1] == "domjudge-lan-core.service" else "inactive")
    elif args == ["stop", "domjudge-lan-core.service", "domjudge-lan-runner.service"]:
        os.kill(int((state / "core.pid").read_text()), signal.SIGTERM)
        record("systemctl-stop")
    else:
        assert args == ["start", "domjudge-lan-core.service"], args
        subprocess.run([home / "lan-managed/writer", "true"], check=True, timeout=5)
        record("systemctl-start-core-only")
elif name == "docker":
    assert args[:11] == [
        "--host", "unix:///var/run/docker.sock", "compose", "--project-name", "domjudge-lan",
        "--project-directory", str(home), "--env-file", str(home / ".env"), "-f", str(home / "compose.yaml"),
    ], args
    assert os.environ["MINIO_BIND_IP"] == "127.0.0.1"
    action = args[11:]
    if action == ["stop", "--timeout", "30", "postgres", "minio"]:
        record("stop-postgres-minio")
    elif action == ["up", "-d", "--pull", "never", "--no-build", "--force-recreate", "postgres", "minio"]:
        record("recreate-postgres-minio")
    else:
        assert action == ["exec", "-T", "postgres", "pg_isready", "-U", "domjudge", "-d", "domjudge"], action
        record("postgres-ready")
elif name == "curl":
    assert args[-1] == "http://127.0.0.1:39000/minio/health/ready"
    record("minio-ready")
else:
    assert name == "domjudge-server" and len(args) == 3, args
    assert args[0] == "cas-sweep-offline" and args[2] == "--writers-stopped", args
    record("sweep-enter")
    while not (state / "finish-sweep").exists():
        time.sleep(0.01)
    record("sweep-fail")
    sys.exit(17)
'''


def until(predicate):
    deadline = time.monotonic() + 8
    while not predicate():
        assert time.monotonic() < deadline, "fixture timed out"
        time.sleep(0.01)


with tempfile.TemporaryDirectory(prefix="domjudge-lan-gate-") as scratch:
    state = Path(scratch)
    home = state / "install"
    bins = state / "bin"
    gates = state / "gates"
    bins.mkdir()
    gates.mkdir()
    shutil.copytree(ROOT / "deploy/lan-managed", home / "lan-managed")
    shutil.copy(ROOT / "deploy/compose.yaml", home / "compose.yaml")
    for script in [home / "domjudge-server", *(bins / name for name in ("systemctl", "docker", "curl"))]:
        script.write_text(STUB)
        script.chmod(0o755)
    env = {
        **os.environ,
        "PATH": f"{bins}:{os.environ['PATH']}",
        "DOMJUDGE_LAN_GATE_DIR": str(gates),
        "CAS_GATE_FIXTURE": scratch,
        "DATABASE_URL": "postgres://domjudge:fixture@127.0.0.1:5432/domjudge",
        "DOJ_S3_ENDPOINT": "http://127.0.0.1:39000",
    }
    events = state / "events"
    events.touch()
    writer = home / "lan-managed/writer"
    processes = []

    def start(*args):
        process = subprocess.Popen(args, env=env)
        processes.append(process)
        return process

    try:
        core = start(writer, "bash", "-c", 'touch "$CAS_GATE_FIXTURE/core-admitted"; exec sleep 60')
        until(lambda: (state / "core-admitted").exists())
        (state / "core.pid").write_text(str(core.pid))
        cli = start(
            writer, "bash", "-c",
            'touch "$CAS_GATE_FIXTURE/cli-admitted"; '
            'while [ ! -e "$CAS_GATE_FIXTURE/finish-cli" ]; do sleep .01; done',
        )
        until(lambda: (state / "cli-admitted").exists())
        maintenance = start(home / "lan-managed/cas-maintenance")
        until(lambda: "systemctl-stop" in events.read_text())
        core.wait(timeout=5)
        assert events.read_text().splitlines() == ["systemctl-stop"]

        late = start(writer, "touch", state / "late-admitted")
        (state / "finish-cli").touch()
        assert cli.wait(timeout=5) == 0
        until(lambda: "sweep-enter" in events.read_text())
        assert not (state / "late-admitted").exists()
        (state / "finish-sweep").touch()
        assert maintenance.wait(timeout=5) == 17
        assert late.wait(timeout=5) == 0
        assert (state / "late-admitted").exists()
        assert events.read_text().splitlines() == [
            "systemctl-stop", "stop-postgres-minio", "recreate-postgres-minio",
            "postgres-ready", "minio-ready", "sweep-enter", "sweep-fail", "systemctl-start-core-only",
        ]
    finally:
        for process in processes:
            if process.poll() is None:
                process.kill()
        for process in processes:
            process.wait()

print("LAN_CAS_GATE_COMPLETE cli-drained late-writer-blocked storage-recreated restore-after-failure=17")
