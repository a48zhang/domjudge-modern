"""Smoke for the built, same-origin LAN UI; run against a disposable control plane."""
import os
import re
import urllib.error
import urllib.request

base = os.environ.get("DJ_SMOKE_BASE", "http://127.0.0.1:9000")


def read(path, status=200):
    try:
        response = urllib.request.urlopen(base + path, timeout=10)
    except urllib.error.HTTPError as error:
        response = error
    with response:
        body = response.read()
        assert response.status == status, (path, response.status, status)
        return response.headers["Content-Type"], body


kind, index = read("/")
assert kind.startswith("text/html")
assert read("/jury/submissions")[1] == index
assets = re.findall(rb'(?:src|href)="(/assets/[^"]+)"', index)
assert assets, index
for asset in assets:
    kind, body = read(asset.decode())
    assert body and not kind.startswith("text/html"), (asset, kind)
read("/assets/does-not-exist.js", 404)
read("/api/does-not-exist", 404)
kind, _ = read("/api/capabilities")
assert kind.startswith("application/json")
print("Passed: local React entry, deep link, binary-served assets, missing API/asset, and same-origin control plane.")
