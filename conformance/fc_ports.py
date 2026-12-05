"""Smoke two staged release binaries, launched with FC_CUSTOM_LISTEN_PORT."""
import json
import os
import time
import urllib.error
import urllib.request

core = os.environ['DJ_FC_CORE_URL']
cds = os.environ['DJ_FC_CDS_URL']
route = '/api/contests/icpc-fixture'


def get(url, expected=200):
    with urllib.request.urlopen(url, timeout=5) as response:
        assert response.status == expected, (url, response.status)
        if expected != 204:
            return json.load(response)


get(core + '/healthz', 204)
get(cds + '/healthz', 204)
sse_path = '/api/contests/10000000-0000-7000-8000-000000000002/updates?view=public'
sse = urllib.request.Request(core + sse_path, headers={
    'Accept': 'text/event-stream', 'Accept-Encoding': 'identity',
})
with urllib.request.urlopen(sse, timeout=5) as stream:
    assert stream.headers.get_content_type() == 'text/event-stream'
    assert stream.headers.get('Transfer-Encoding') == 'chunked'
    assert stream.readline().strip() == b'event: update'
expected = get(core + '/api/ccs/contests/icpc-fixture/scoreboard')
for i in range(20):
    try:
        assert get(cds + route)['id'] == 'icpc-fixture'
        result = get(cds + route + '/scoreboard')
        assert result['rows'] == expected['rows']
        break
    except urllib.error.HTTPError as error:
        if error.code != 404 or i == 19:
            raise
        time.sleep(.5)
print('Passed: FC listener environment, independent CDS database, anonymous same-scoreboard projection, and HTTP/1.1 chunked SSE.')
