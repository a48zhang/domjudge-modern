"""Verify CCS resume and unbuffered heartbeats through the intended FC ingress."""
import base64
import json
import os
import time
import urllib.parse
import urllib.request
import uuid

base = os.environ["DJ_FC_CORE_URL"].rstrip("/")
contest = urllib.parse.quote(os.environ["DJ_FC_CCS_CONTEST"], safe="")
path = f"/api/ccs/contests/{contest}/event-feed"
cursor = uuid.UUID(os.environ["DJ_FC_CCS_CURSOR"])
expected = uuid.UUID(os.environ["DJ_FC_CCS_NEXT_EVENT"])
assert cursor.version == expected.version == 7 and cursor < expected
auth = os.environ["DJ_FC_CCS_USER"] + ":" + os.environ["DJ_FC_CCS_PASSWORD"]
headers = {
    "Authorization": "Basic " + base64.b64encode(auth.encode()).decode(),
    "Accept": "application/x-ndjson",
    "Accept-Encoding": "identity",
}
hold = float(os.environ.get("DJ_FC_CCS_HOLD_SECONDS", "125"))
idle = float(os.environ.get("DJ_FC_CCS_MAX_HEARTBEAT_SECONDS", "120"))
query = urllib.parse.urlencode({"since_token": str(cursor)})
request = urllib.request.Request(f"{base}{path}?{query}", headers=headers)
count = 0
first_line = expected_event = None
longest_gap = 0.0
start = time.monotonic()
with urllib.request.urlopen(request, timeout=idle) as response:
    headers_at = last_line = time.monotonic()
    assert response.headers.get_content_type() == "application/x-ndjson"
    for line in response:
        now = time.monotonic()
        elapsed = now - start
        gap = now - last_line
        assert gap <= idle, f"CCS went {gap:.2f}s without a line (limit {idle:.2f}s)"
        longest_gap = max(longest_gap, gap)
        last_line = now
        if first_line is None:
            first_line = elapsed
        if line.strip():
            event = json.loads(line)
            if expected_event is None and event.get("token") == str(expected):
                expected_event = elapsed
        else:
            count += 1
            if expected_event is not None and count >= 2 and now - headers_at >= hold:
                print(f"CCS resume passed: headers={headers_at-start:.2f}s, "
                      f"first_line={first_line:.2f}s, resumed_event={expected_event:.2f}s, "
                      f"heartbeats={count}, max_line_gap={longest_gap:.2f}s, held={now-headers_at:.2f}s.")
                break
        if now - headers_at > hold + idle:
            raise AssertionError("Expected event or heartbeat missing after resume")
    else:
        raise AssertionError("CCS stream closed before the acceptance interval")
