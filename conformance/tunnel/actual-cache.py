"""Exercise cache hits through a real venue gateway and disposable contest origin.

Requires DJ_CACHE_ORIGIN_URL, DJ_CACHE_VENUE_URL and the initialized smoke-admin
DJ_SMOKE_ADMIN_PASSWORD. Use an isolated database/bucket and a production web build.
Leaves a synthetic contest and a small problem package.
"""
import hashlib
import io
import json
import os
import re
import time
import urllib.error
import urllib.request
import uuid
import zipfile

origin = os.environ["DJ_CACHE_ORIGIN_URL"].rstrip("/")
venue = os.environ["DJ_CACHE_VENUE_URL"].rstrip("/")


def request(base, path, *, status=200, method="GET", data=None, token=None):
    headers = {}
    if isinstance(data, bytes):
        headers["Content-Type"] = "application/zip"
    elif data is not None:
        data = json.dumps(data).encode()
        headers["Content-Type"] = "application/json"
    if token:
        headers["Authorization"] = f"Bearer {token}"
    query = urllib.request.Request(base + path, data, headers, method=method)
    try:
        response = urllib.request.urlopen(query, timeout=12)
    except urllib.error.HTTPError as error:
        response = error
    with response:
        body = response.read()
        assert response.status == status, (method, path, response.status, body[:200])
        return response.headers, body


def pdf_bytes():
    rows = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] >>",
    ]
    out = bytearray(b"%PDF-1.4\n")
    offsets = [0]
    for i, row in enumerate(rows, 1):
        offsets.append(len(out))
        out.extend(f"{i} 0 obj\n".encode() + row + b"\nendobj\n")
    start = len(out)
    out.extend(b"xref\n0 4\n0000000000 65535 f \n")
    for offset in offsets[1:]:
        out.extend(f"{offset:010d} 00000 n \n".encode())
    out.extend(f"trailer\n<< /Size 4 /Root 1 0 R >>\nstartxref\n{start}\n%%EOF\n".encode())
    return bytes(out)


_, auth = request(origin, "/api/identity/login", method="POST", data={
    "username": "smoke-admin", "password": os.environ["DJ_SMOKE_ADMIN_PASSWORD"],
})
token = json.loads(auth)["access_token"]


def write(path, data, *, method="POST", status=200):
    return json.loads(request(origin, path, method=method, data=data, token=token, status=status)[1])


suffix = uuid.uuid4().hex[:12]
config = {"external_id": f"venue-{suffix}", "name": "Venue cache acceptance", "public": True}
contest = write("/api/contests", config, status=201)["id"]
contest_path = f"/api/contests/{contest}"
problem = write("/api/problems", {
    "external_id": f"sum-{suffix}", "name": "Add two integers", "visibility": "private",
}, status=201)["id"]
problem_path = f"/api/problems/{problem}"
pdf = pdf_bytes()
package = io.BytesIO()
with zipfile.ZipFile(package, "w") as archive:
    for path, body in {
        "problem.yaml": "name: Add two integers\n",
        "problem_statement/problem.pdf": pdf,
        "data/sample/01.in": "1 2\n",
        "data/sample/01.ans": "3\n",
        "data/secret/01.in": "2 5\n",
        "data/secret/01.ans": "7\n",
    }.items():
        archive.writestr(path, body)
version = write(problem_path + "/versions", package.getvalue(), status=201)["id"]
write(problem_path + "/active-version", {"version_id": version}, method="PUT")
write(contest_path + "/problems", {"problem_id": problem, "short_name": "A"}, method="PUT")
write(contest_path + "/lifecycle", {"action": "activate"})
material = f"{problem_path}/materials/{hashlib.sha256(pdf).hexdigest()}"
public = f"{material}?contest_id={contest}&public_only=true"
scoped = f"{material}?contest_id={contest}"
request(venue, public, status=404)
opened = write(contest_path + "/lifecycle", {"action": "start"})

header, body = request(venue, public)
assert header.get_content_type() == "application/pdf" and body == pdf
assert "s-maxage=5" in header["Cache-Control"] and header.get("Age") is None
header, body = request(venue, public)
assert header.get("Age") is not None and body == pdf
header, body = request(venue, scoped, token=token)
assert header["Cache-Control"] == "private, no-store" and header.get("Age") is None and body == pdf

config.update(start_time=opened["start_time"], start_time_enabled=opened["start_time_enabled"], public=False)
write(contest_path, config, method="PUT")
request(origin, public, status=404)
time.sleep(5.1)  # The gateway must stop using a public response after its advertised TTL.
request(venue, public, status=404)

_, shell = request(venue, "/public/problems")
asset = re.search(rb'src="(/assets/[^"]+\.js)"', shell)[1].decode()
header, body = request(venue, asset)
assert "public" in header["Cache-Control"] and header.get("Age") is None
header, cached = request(venue, asset)
assert header.get("Age") is not None and cached == body
print("VENUE_ACTUAL_PDF_AND_VITE_CACHE_OK: public PDF hit, private PDF bypass, post-expiry access gate, production JS hit")
