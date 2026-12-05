"""Run unmodified BAPCtools against a disposable core on loopback."""
import base64
import io
import json
import os
from pathlib import Path
import subprocess
import shutil
from urllib.error import HTTPError
from urllib.parse import urlsplit
from urllib.request import Request, urlopen
from zipfile import ZipFile

base = os.environ["DJ_BAPC_CORE"].rstrip("/")
parsed = urlsplit(base)
assert parsed.scheme == "http" and parsed.hostname == "127.0.0.1" and not parsed.path
fixture = Path(os.environ["DJ_BAPC_FIXTURE"]).resolve()
tool = str(Path(os.environ["DJ_BAPC_BT"]).resolve())
username = "bapc-conformance"
password = os.environ["DJ_BAPC_ADMIN_PASSWORD"]
basic = "Basic " + base64.b64encode(f"{username}:{password}".encode()).decode()


def call(path, method="GET", body=None, token=basic, status=200, media_type=None):
    headers = {"Authorization": token} if token else {}
    if isinstance(body, dict):
        headers["Content-Type"] = "application/json"
        body = json.dumps(body).encode()
    elif body is not None:
        headers["Content-Type"] = "application/zip"
    req = Request(base + path, method=method, headers=headers, data=body)
    try:
        response = urlopen(req, timeout=20)
    except HTTPError as exc:
        response = exc
    with response:
        data = response.read()
        assert response.status == status, (path, response.status, data[:500])
        if media_type:
            assert response.headers.get_content_type() == media_type, (path, response.headers)
        return data


def bt_command(command, contest_id):
    return subprocess.run(
        [tool, command, "--contest-id", contest_id, "--api", base,
         "-u", username, "-p", password, "-B",
         *(["--legacy"] if command == "export" else [])],
        env={k: v for k, v in os.environ.items() if k != "PYTHONPATH"},
        text=True, cwd=fixture, capture_output=True, timeout=60,
    )


stats = bt_command("solve_stats", "icpc-fixture")
assert stats.returncode == 0, (stats.stdout, stats.stderr)
directory = fixture / "solve_stats"
metadata = (directory / "problem_stats.tex").read_text()
assert r"\providecommand{\solvestatsA}{\printsolvestats{1}{1}{0}}" in metadata, metadata
assert (directory / "activity/A.pdf").read_bytes().startswith(b"%PDF-")
assert (directory / "language_stats.pdf").read_bytes().startswith(b"%PDF-")
assert (directory / "active_teams.pdf").read_bytes().startswith(b"%PDF-")
active = json.loads(call("/api/v4/contests/icpc-fixture/judgements"))[0]
assert active["judgement_type_id"] == "AC" and active["valid"] is True
artifacts = Path(os.environ["DJ_BAPC_ARTIFACTS"]).resolve()
shutil.copytree(directory, artifacts / "solve_stats", dirs_exist_ok=True)
print("DIRECT: unmodified bt solve_stats produced A: 1 submission, 1 solved team, 0 pending")

# Problem transfer uses the current core API. This is deliberately not bt export.
login = json.loads(call("/api/identity/login", "POST", {"username": username, "password": password}))
admin = "Bearer " + login["access_token"]
problem = json.loads(call("/api/problems", "POST", {
    "external_id": "bapctools-sum", "name": "Sum", "visibility": "public",
}, admin, 201))
route = f"/api/problems/{problem['id']}"
package = fixture / "sum" / "sum.zip"
version = json.loads(call(f"{route}/versions", "POST", package.read_bytes(), admin, 201))
assert "time_limit" not in version["limits"], "fixture Kattis ZIP must omit the limit"
cases = version["testcases"]
assert {v["id"] for v in cases} == {"data/sample/01", "data/secret/01"}
call(f"{route}/active-version", "PUT", {"version_id": version["id"]}, admin)
with ZipFile(io.BytesIO(call(f"{route}/samples.zip", token=None))) as samples:
    assert samples.read("01.in") == b"1 2\n"
    assert samples.read("01.ans") == b"3\n"
with ZipFile(package) as src, ZipFile(io.BytesIO(call(
    f"{route}/versions/{version['id']}/package.zip", token=admin,
))) as out:
    for name in ["statement/problem.en.tex", "data/secret/01.in",
                 "input_validators/sum/validate.cpp", "answer_validators/sum/validate.cpp",
                 "submissions/accepted/sum.py"]:
        assert src.read("sum/" + name) == out.read(name), name
materials = json.loads(call(f"{route}/materials", token=None))
assert [b["path"] for b in materials["statements"]] == ["statement/problem.en.tex"], materials
statement = materials["statements"][0]
assert call(f"{route}/materials/{statement['sha256']}", token=None) == b"\\problemname{Sum}\nAdd two integers.\n"
assert len(materials["samples"]) == 1
print("ZIP: bt ZIP uploaded, activated and read back through current core + PostgreSQL + RustFS; .tex exposed only as statement source")

if legacy_path := os.environ.get("DJ_BAPC_LEGACY_ZIP"):
    legacy = Path(legacy_path).read_bytes()
    with ZipFile(io.BytesIO(legacy)) as container:
        assert container.read(".timelimit").strip() == b"2.75"
    legacy_version = json.loads(call(f"{route}/versions", "POST", legacy, admin, 201))
    assert legacy_version["limits"]["time_limit"] == 2.75, legacy_version["limits"]
    print("ZIP: real BAPCtools legacy .timelimit 2.75 was read; fixture archive does not prove PDF generation")

if os.environ.get("DJ_BAPC_REQUIRE_EXPORT", "1") == "0":
    print("SKIP: direct legacy bt export was not checked in this run")
    raise SystemExit(0)

# bt export opens a pre-built local contest PDF. Use a tiny synthetic fixture.
objects = [
    b"<< /Type /Catalog /Pages 2 0 R >>",
    b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
    b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 72] >>",
]
pdf = bytearray(b"%PDF-1.4\n")
offsets = [0]
for i, obj in enumerate(objects, 1):
    offsets.append(len(pdf))
    pdf.extend(f"{i} 0 obj\n".encode() + obj + b"\nendobj\n")
xref = len(pdf)
pdf.extend(f"xref\n0 {len(offsets)}\n0000000000 65535 f \n".encode())
for offset in offsets[1:]:
    pdf.extend(f"{offset:010d} 00000 n \n".encode())
pdf.extend(f"trailer\n<< /Size {len(offsets)} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n".encode())
(fixture / "contest.en.pdf").write_bytes(pdf)

exported = bt_command("export", "bapc-export")
(artifacts / "export.log").write_text(exported.stdout + exported.stderr)
assert "Uploaded problems.yaml" in exported.stderr + exported.stdout, (exported.stdout, exported.stderr)
exported_contest = json.loads(call("/api/v4/contests/bapc-export/"))
assert exported_contest["id"] == "bapc-export"
exported_problems = json.loads(call("/api/v4/contests/bapc-export/problems"))
assert len(exported_problems) == 1 and exported_problems[0]["label"] == "A", exported_problems
assert exported_problems[0]["time_limit"] == 2.75, exported_problems[0]
current = json.loads(call("/api/problems", token=admin))
imported = next(p for p in current if p["id"] == exported_problems[0]["id"])
assert imported["external_id"] == "sum" and imported["active_version_id"], imported
version = json.loads(call(f"/api/problems/{imported['id']}/versions/{imported['active_version_id']}", token=admin))
assert {tc["id"] for tc in version["testcases"]} == {"data/sample/01", "data/secret/01"}
assert version["limits"]["time_limit"] == 2.75, version["limits"]
print("EXPORT: contest created, A attached and activated, and catalog time limit 2.75 verified", flush=True)
assert exported.returncode == 0, (exported.stdout, exported.stderr)
assert call("/api/v4/contests/bapc-export/problemset", media_type="application/pdf") == bytes(pdf)
print("DIRECT: unmodified bt export exited 0; contest PDF round-tripped exactly as application/pdf")
