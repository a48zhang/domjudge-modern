"""Observe an authenticated worker heartbeat on the actual jury stream."""
from datetime import datetime
import json
import os
import secrets
import urllib.error
import urllib.request
from uuid import UUID, uuid4

base = os.environ["DJ_SMOKE_BASE"]


def request(path, method="GET", token=None, body=None, expected=200):
    headers = {}
    if token:
        headers["Authorization"] = f"Bearer {token}"
    if body is not None:
        headers["Content-Type"] = "application/json"
        body = json.dumps(body).encode()
    req = urllib.request.Request(base + path, body, headers, method=method)
    try:
        res = urllib.request.urlopen(req, timeout=8)
    except urllib.error.HTTPError as error:
        res = error
    assert res.status == expected, (method, path, res.status, res.read())
    return res


def read(path, method="GET", token=None, body=None, expected=200):
    with request(path, method, token, body, expected) as res:
        data = res.read()
    return json.loads(data) if data else None


def frame(stream):
    fields = {}
    while line := stream.readline():
        line = line.decode().strip()
        if not line:
            if "data" in fields:
                return fields.get("id"), json.loads(fields["data"])
            fields.clear()
        elif ":" in line and not line.startswith(":"):
            name, value = line.split(":", 1)
            fields[name] = value.strip()
    raise AssertionError("SSE stream closed before an update")


suffix = uuid4().hex[:10]
admin = read("/api/identity/login", "POST", body={
    "username": "smoke-admin", "password": os.environ["DJ_SMOKE_ADMIN_PASSWORD"],
})["access_token"]
contest = read("/api/contests", "POST", admin, {
    "external_id": "heartbeat-" + suffix, "name": "Heartbeat fixture",
}, 201)["id"]
name = "worker-" + suffix
password = secrets.token_urlsafe(24)
worker = read("/api/identity/users/batch", "POST", admin, {
    "accounts": [{"username": name, "password": password, "roles": ["judgehost"]}],
}, 201)[0]["user"]["id"]
worker_token = read("/api/identity/login", "POST", body={
    "username": name, "password": password,
})["access_token"]
worker_token = read("/api/identity/tokens", "POST", worker_token, {"scopes": ["judgehost"]}, 201)["token"]
host = read("/api/judging/hosts", "POST", admin, {"user_id": worker, "hostname": name}, 201)["id"]

with request(f"/api/contests/{contest}/updates?view=jury", token=admin) as stream:
    _, initial = frame(stream)
    assert "judgehosts" in initial["sections"], initial
    read(f"/api/judging/hosts/{host}/heartbeat", "POST", worker_token, expected=204)
    token, delta = frame(stream)
assert UUID(token).version == 7 and delta["token"] == token
assert delta["sections"] == [], delta
current = next(row for row in read("/api/judging/hosts", token=admin) if row["id"] == host)
[heartbeat] = delta["heartbeats"]
assert heartbeat["id"] == host and datetime.fromisoformat(heartbeat["last_heartbeat"]) == datetime.fromisoformat(current["last_heartbeat"]), delta
assert heartbeat["active_slots"] == current["active_slots"] == 0, delta
print("JUDGEHOST_HEARTBEAT_REACHED_JURY_AS_INCREMENTAL_PATCH")
