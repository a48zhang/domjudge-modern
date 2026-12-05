"""Read a private contest's booklet from the original problemset route."""
import base64
import json
import os
import secrets
from urllib.error import HTTPError
from urllib.parse import urlsplit
from urllib.request import Request, urlopen

base = os.environ["DJ_BAPC_CORE"].rstrip("/")
origin = urlsplit(base)
assert origin.scheme == "http" and origin.hostname == "127.0.0.1" and not origin.path


def basic(user, password):
    return "Basic " + base64.b64encode(f"{user}:{password}".encode()).decode()


def call(path, status=200, *, method="GET", auth=None, data=None, media=None):
    headers = {"Authorization": auth} if auth else {}
    if isinstance(data, dict):
        data = json.dumps(data).encode()
        media = "application/json"
    if media:
        headers["Content-Type"] = media
    try:
        response = urlopen(Request(base + path, method=method, headers=headers, data=data), timeout=20)
    except HTTPError as error:
        response = error
    with response:
        body = response.read()
        assert response.status == status, (path, response.status, body[:350])
        return body, response.headers.get_content_type()


admin = basic("bapc-conformance", os.environ["DJ_BAPC_ADMIN_PASSWORD"])
suffix = secrets.token_hex(4)
password = secrets.token_urlsafe()
usernames = [f"booklet-member-{suffix}", f"booklet-other-{suffix}"]
users = json.loads(call("/api/identity/users/batch", 201, method="POST", auth=admin, data={
    "accounts": [{"username": user, "password": password, "roles": ["team"]} for user in usernames],
})[0])
member_id = next(x["user"]["id"] for x in users if x["user"]["username"] == usernames[0])
member, other = (basic(user, password) for user in usernames)
external = "private-booklet-" + suffix
contest = json.loads(call("/api/contests", 201, method="POST", auth=admin, data={
    "external_id": external, "name": "Private booklet fixture", "public": False,
})[0])["id"]
control = f"/api/contests/{contest}"
call(control + "/lifecycle", method="POST", auth=admin, data={"action": "activate"})
call(control + "/teams", method="PUT", auth=admin,
     data={"external_id": "member", "name": "Enrolled contestant", "user_id": member_id})
route = f"/api/v4/contests/{external}/problemset"
booklet = b"Booklet fixture: read exactly these bytes.\n"
boundary = "synthetic-booklet"
upload = (
    f'--{boundary}\r\nContent-Disposition: form-data; name="problemset"; filename="booklet.txt"\r\n'
    'Content-Type: text/plain\r\n\r\n'
).encode() + booklet + f"\r\n--{boundary}--\r\n".encode()
call(route, 204, method="POST", auth=admin, data=upload,
     media=f"multipart/form-data; boundary={boundary}")
assert call(route, auth=admin) == (booklet, "text/plain")
call(route, 404, auth=member)
call(control + "/lifecycle", method="POST", auth=admin, data={"action": "start"})
assert call(route, auth=member) == (booklet, "text/plain")
call(route, 404, auth=other)
call(route, 404)
print("PROBLEMSET: enrolled Team read original bytes after start; prestart and outsiders stayed hidden")
