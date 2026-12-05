"""Live CCS source reader conformance; use a disposable migrated server and CAS."""
import base64
import io
import json
import os
import pathlib
import secrets
import urllib.error
import urllib.request
import zipfile

base = os.environ["DJ_SMOKE_BASE"].rstrip("/")
admin_password = os.environ["DJ_SMOKE_ADMIN_PASSWORD"]
suffix = secrets.token_hex(5)


def call(path, *, auth=None, method="GET", data=None, media="application/json", expect=200):
    authorization = {}
    if auth:
        authorization["Authorization"] = auth
    if data is not None:
        authorization["Content-Type"] = media
        if media == "application/json":
            data = json.dumps(data).encode()
    req = urllib.request.Request(base + path, data, authorization, method=method)
    try:
        result = urllib.request.urlopen(req, timeout=12)
    except urllib.error.HTTPError as exc:
        result = exc
    assert result.status == expect, (method, path, result.status, result.read())
    return result


def value(path, **kwargs):
    with call(path, **kwargs) as response:
        return json.load(response)


def basic(username, password):
    return "Basic " + base64.b64encode(f"{username}:{password}".encode()).decode()


login = value("/api/identity/login", method="POST", data={
    "username": "smoke-admin", "password": admin_password,
})
admin = "Bearer " + login["access_token"]


def write(path, method, data, *, expect=200, media="application/json"):
    return value(path, auth=admin, method=method, data=data, expect=expect, media=media)


accounts = [
    ("paired", ["api_reader", "api_source_reader"]),
    ("reader", ["api_reader"]),
    ("source", ["api_source_reader"]),
    ("team", ["team"]),
    ("host", ["judgehost"]),
]
password = secrets.token_urlsafe()
users = write("/api/identity/users/batch", "POST", {"accounts": [
    {"username": f"{label}-{suffix}", "password": password, "roles": roles}
    for label, roles in accounts
]}, expect=201)
auths = {label: basic(f"{label}-{suffix}", password) for label, _ in accounts}
user = next(item["user"] for item in users if item["user"]["username"] == f"team-{suffix}")
team_login = value("/api/identity/login", method="POST",
                   data={"username": f"team-{suffix}", "password": password})
team_auth = "Bearer " + team_login["access_token"]

external = f"source-{suffix}"
contest = write("/api/contests", "POST", {"external_id": external, "name": external,
                                       "public": False}, expect=201)["id"]
other = f"source-other-{suffix}"
write("/api/contests", "POST", {"external_id": other, "name": other}, expect=201)
write(f"/api/contests/{contest}/lifecycle", "POST", {"action": "activate"})
write(f"/api/contests/{contest}/lifecycle", "POST", {"action": "start"})
write(f"/api/contests/{contest}/teams", "PUT", {
    "external_id": user["username"], "name": "Source fixture", "user_id": user["id"]
})

problem = write("/api/problems", "POST", {
    "external_id": f"sum-{suffix}", "name": "Sum",
}, expect=201)["id"]
package = io.BytesIO()
with zipfile.ZipFile(package, "w") as z:
    for path, data in {
        "problem.yaml": "name: Sum\n",
        "problem_statement/problem.md": "Add two integers.",
        "data/sample/01.in": "1 2\n",
        "data/sample/01.ans": "3\n",
        "data/secret/01.in": "3 4\n",
        "data/secret/01.ans": "7\n",
    }.items():
        z.writestr(path, data)
version = write(f"/api/problems/{problem}/versions", "POST", package.getvalue(),
                media="application/zip", expect=201)["id"]
write(f"/api/problems/{problem}/active-version", "PUT", {"version_id": version})
write(f"/api/contests/{contest}/problems", "PUT", {"problem_id": problem, "short_name": "A"})
compiler_path = pathlib.Path(__file__).resolve().parent.parent / "web/tests/fixtures/compiler.zip"
compiler = write(f"/api/problems/executables?name=source-{suffix}&type=compile", "POST",
                 compiler_path.read_bytes(), media="application/zip", expect=201)
extension = f"ccs-{suffix}"
language = write("/api/problems/languages", "POST", {
    "name": extension, "extensions": [extension], "entry_point_required": False,
    "allow_submit": True, "time_factor": 1, "compile_exec_hash": compiler["sha256"],
}, expect=201)["id"]

expected = {"main.cpp": b'#include "suffix.hpp"\nint main(){return 0;}\n', "suffix.hpp": b""}
boundary = f"multipart-{suffix}"
pieces = []


def part(attrs, raw):
    pieces.append(f"--{boundary}\r\nContent-Disposition: form-data; {attrs}\r\n\r\n".encode()
                  + raw + b"\r\n")


part('name="problem"', b"A")
part('name="language"', extension.encode())
for name, raw in expected.items():
    part(f'name="code[]"; filename="{name}"', raw)
pieces.append(f"--{boundary}--\r\n".encode())


def submit():
    return value(f"/api/contests/{external}/submissions", auth=team_auth, method="POST",
                 data=b"".join(pieces), media=f"multipart/form-data; boundary={boundary}")["id"]


def source_link(submission):
    return [{"href": f"contests/{external}/submissions/{submission}/files",
             "mime": "application/zip", "filename": "submission.zip"}]


def page(feed):
    for line in feed:
        if not line.strip():
            return
        yield json.loads(line)


def submission_frame(feed, submission):
    return next(event for event in page(feed) if event["type"] == "submissions"
                and event["id"] == submission)


ccs = f"/api/ccs/contests/{external}"
first = submit()

# The webpage uploads each source separately, including legitimate empty headers.
uploaded = []
for name, raw in expected.items():
    blob = value("/api/judging/source", auth=team_auth, method="POST", data=raw,
                 media="application/octet-stream", expect=201)
    assert blob["size_bytes"] == len(raw)
    uploaded.append({"name": name, "sha256": blob["sha256"]})
browser_submission = value("/api/judging/submissions", auth=team_auth, method="POST",
                           data={"contest_id": contest, "problem_id": problem,
                                 "language_id": language, "files": uploaded}, expect=201)["id"]
with call(f"{ccs}/submissions/{browser_submission}/files", auth=auths["paired"]) as reply:
    with zipfile.ZipFile(io.BytesIO(reply.read())) as z:
        assert z.namelist() == list(expected)
        assert {name: z.read(name) for name in z.namelist()} == expected

href = source_link(first)
for prefix in ("/api/ccs", "/api", "/api/v4"):
    scoped = f"{prefix}/contests/{external}/submissions"
    assert next(row for row in value(scoped, auth=auths["paired"]) if row["id"] == first)["files"] == href
    assert value(f"{scoped}/{first}", auth=auths["paired"])["files"] == href
    assert "files" not in value(f"{scoped}/{first}", auth=auths["reader"])
    with call(f"{prefix}/{href[0]['href']}", auth=auths["paired"]) as reply:
        assert reply.headers["Cache-Control"] == "private, no-store"
        assert reply.headers.get_content_type() == "application/zip"
        with zipfile.ZipFile(io.BytesIO(reply.read())) as z:
            assert z.namelist() == list(expected)
            assert {name: z.read(name) for name in z.namelist()} == expected
    for key in ("reader", "team", "host"):
        with call(f"{prefix}/{href[0]['href']}", auth=auths[key], expect=403):
            pass
    with call(f"{prefix}/contests/{other}/submissions/{first}/files", auth=auths["paired"], expect=404):
        pass
    if prefix != "/api/ccs":
        with call(f"{prefix}/submissions/{first}/files", auth=auths["paired"]) as reply:
            with zipfile.ZipFile(io.BytesIO(reply.read())) as z:
                assert z.namelist() == list(expected)

with call(f"{ccs}/submissions/{first}/files", auth=auths["source"], expect=404):
    pass
with call(f"{ccs}/event-feed", auth=auths["source"], expect=403):
    pass
for key in ("paired", "reader"):
    scripts = value(f"{ccs}/access", auth=auths[key])["endpoints"]
    properties = next(endpoint["properties"] for endpoint in scripts if endpoint["type"] == "submissions")
    assert ("files" in properties) == (key == "paired")

for strict in (True, False):
    query = "?strict=" + str(strict).lower()
    with call(f"{ccs}/event-feed{query}", auth=auths["paired"]) as feed:
        data = list(page(feed))
        assert next(e["data"]["files"] for e in data if e["type"] == "submissions" and e["id"] == first) == href
        later = submit()
        for _ in range(4):
            data = list(page(feed))
            found = next((e for e in data if e["type"] == "submissions" and e["id"] == later), None)
            if found:
                break
        assert found is not None and found["data"]["files"] == source_link(later) and found["token"]
    with call(f"{ccs}/event-feed{query}", auth=auths["reader"]) as feed:
        assert "files" not in submission_frame(feed, first)["data"]

# Source-only can read source where contest and submission are already public,
# without gaining staff event-feed access.
current = value(f"/api/contests/{contest}", auth=admin)
write(f"/api/contests/{contest}", "PUT", {**current, "public": True})
assert value(f"{ccs}/submissions/{first}", auth=auths["source"])["files"] == href
with call(f"{ccs}/submissions/{first}/files", auth=auths["source"]) as reply:
    with zipfile.ZipFile(io.BytesIO(reply.read())) as z:
        assert z.namelist() == list(expected)
with call(f"{ccs}/event-feed", auth=auths["source"], expect=403):
    pass

print("Passed: role-scoped CCS collection/detail, strict and extended feed bootstrap/tail, "
      "native scoped and root aliases, and byte-exact ordered ZIP (including empty auxiliary source) from both submission paths.")
