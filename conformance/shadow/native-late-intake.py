"""Witness stock DOMjudge 9.0.2 late receipts in the offline shadow guest."""

import base64
import datetime as dt
import io
import json
import os
from pathlib import Path
import secrets
import subprocess
import urllib.error
import urllib.request
import zipfile

API = "http://127.0.0.1:18080/api"
ADMIN = ("admin", Path("install/domserver/etc/initial_admin_password.secret").read_text().strip())
READER = ("late_fixture_reader", secrets.token_hex(16))
TEAM = ("demo", "demo")
SOURCE = b'#include "suffix.hpp"\n#include <iostream>\nint main(){int a,b; std::cin>>a>>b; std::cout<<a+b<<"\\n";}\n'


def request(path, auth, *, body=None, content_type="application/json", status=200):
    authorization = "Basic " + base64.b64encode(":".join(auth).encode()).decode()
    headers = {"Authorization": authorization, "Accept": "application/json"}
    if body is not None:
        headers["Content-Type"] = content_type
    req = urllib.request.Request(API + path, data=body, headers=headers)
    try:
        result = urllib.request.urlopen(req, timeout=25)
    except urllib.error.HTTPError as exc:
        result = exc
    with result:
        data = result.read()
        assert result.status == status, (path, result.status, data[:350])
        return data


def get(path, auth):
    return json.loads(request(path, auth))


def upload(path, auth, parts):
    boundary = "late" + secrets.token_hex(12)
    body = bytearray()
    for name, filename, data in parts:
        filename = f'; filename="{filename}"' if filename else ""
        body.extend(f'--{boundary}\r\nContent-Disposition: form-data; name="{name}"{filename}\r\n\r\n'.encode())
        body.extend(data + b"\r\n")
    body.extend(f"--{boundary}--\r\n".encode())
    return json.loads(request(path, auth, body=bytes(body),
                              content_type=f"multipart/form-data; boundary={boundary}"))


request("/users", ADMIN, status=201, body=json.dumps({
    "username": READER[0], "password": READER[1],
    "name": "Late fixture reader", "roles": ["api_reader"],
}).encode())
start = dt.datetime.now(dt.timezone.utc) - dt.timedelta(hours=2)
end = start + dt.timedelta(hours=1)
spec = f'id: stock-late\nshort-name: stock-late\nname: Stock late\nduration: "01:00:00"\nstart-time: "{start:%Y-%m-%dT%H:%M:%SZ}"\n'
cid = str(upload("/contests", ADMIN, [("yaml", "contest.yaml", spec.encode())]))
path = f"/contests/{cid}"
assert next(c for c in get("/contests", TEAM) if str(c["id"]) == cid)["allow_submit"] is True
package = io.BytesIO()
with zipfile.ZipFile(package, "w") as archive:
    for name, data in {
        "problem.yaml": "name: Sum\n",
        "domjudge-problem.ini": 'name = "Sum"\nshort-name = A\nexternalid = sum\ntimelimit = 2\n',
        "problem_statement/problem.md": "Read two integers and print their sum.",
        "data/sample/01.in": "12 30\n",
        "data/sample/01.ans": "42\n",
        "data/secret/01.in": "2 5\n",
        "data/secret/01.ans": "7\n",
    }.items():
        archive.writestr(name, data)
upload(path + "/problems", ADMIN, [("zip", "sum.zip", package.getvalue())])
[problem] = get(path + "/problems", READER)
language = next(l["id"] for l in get(path + "/languages", READER) if "cpp" in l.get("extensions", []))
before = get(path + "/scoreboard", READER)["rows"]
assert before and all(r["score"]["num_solved"] == 0 for r in before)
parts = [
    ("problem", None, str(problem["id"]).encode()),
    ("language", None, str(language).encode()),
    ("code[]", "sum.cpp", SOURCE),
    ("code[]", "suffix.hpp", b""),
]
received = upload(path + "/submissions", TEAM, parts)
assert isinstance(received["id"], str)
assert dt.datetime.fromisoformat(received["time"]) >= end
sid = received["id"]
assert all(row["id"] != sid for row in get(path + "/submissions", READER))
assert get(path + "/submissions/" + sid, READER)["id"] == sid
assert any(row["id"] == sid for row in get(path + "/submissions", ADMIN))
feed = request(path + "/event-feed?stream=false", READER)
assert any(line.get("type") == "submissions" and line.get("id") == sid
           for line in map(json.loads, filter(bytes.strip, feed.splitlines())))
with zipfile.ZipFile(io.BytesIO(request(path + "/submissions/" + sid + "/files", ADMIN))) as source_zip:
    assert source_zip.namelist() == ["sum.cpp", "suffix.hpp"]
    assert source_zip.read("suffix.hpp") == b""
    assert source_zip.read("sum.cpp") == SOURCE
assert get(path + "/scoreboard", READER)["rows"] == before
print("STOCK_LATE_RECEIPT_HTTP200_SOURCE_COLLECTION_FEED_SCORE_EXACT", flush=True)

# Change only a disposable fixture setting; exercise denial over the real stock API.
sql = "UPDATE contest SET allow_submit=0 WHERE externalid='stock-late'"
subprocess.run(
    ["mariadb", "--no-defaults", "--socket=" + str(Path("run/mariadb.sock").resolve()),
     "-u", "root", "-D", "domjudge", "-e", sql],
    env={**os.environ, "MYSQL_PWD": Path("run/db_admin").read_text().strip()},
    check=True,
)
assert next(c for c in get("/contests", TEAM) if str(c["id"]) == cid)["allow_submit"] is False
try:
    upload(path + "/submissions", TEAM, parts)
except AssertionError as exc:
    _, status, error = exc.args[0]
    assert status == 400 and b"disabled" in error.lower(), (status, error)
else:
    raise AssertionError("manual disable did not block the late receipt")
assert [row["id"] for row in get(path + "/submissions", ADMIN)] == [sid]
print("STOCK_LATE_MANUAL_DISABLE_REJECTED_HTTP400", flush=True)
