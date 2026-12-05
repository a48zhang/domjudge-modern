"""Capture the completed synthetic CCS fixture's bootstrap, through its first heartbeat."""
import base64
import os
import urllib.request

base = os.environ.get('DJ_SMOKE_BASE', 'http://127.0.0.1:9000')
path = '/api/ccs/contests/icpc-fixture/event-feed?strict=1'
credentials = 'smoke-admin:' + os.environ['DJ_SMOKE_ADMIN_PASSWORD']
auth = 'Basic ' + base64.b64encode(credentials.encode()).decode('ascii')
with urllib.request.urlopen(urllib.request.Request(base + path, headers={'Authorization': auth}), timeout=10) as resp:
    assert resp.headers['Content-Type'].startswith('application/x-ndjson')
    for line in resp:
        if not line.strip():
            break
        print(line.decode().rstrip('\n'))
