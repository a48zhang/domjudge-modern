"""Exercise the BAPCtools metadata request against a disposable core and PostgreSQL."""
import base64
import json
import os
import subprocess
from urllib.error import HTTPError
from urllib.parse import urlsplit
from urllib.request import Request, urlopen

base = os.environ["DJ_BAPC_CORE"].rstrip("/")
origin = urlsplit(base)
assert origin.scheme == "http" and origin.hostname == "127.0.0.1" and not origin.path
password = os.environ["DJ_BAPC_ADMIN_PASSWORD"]
authorization = "Basic " + base64.b64encode(f"bapc-conformance:{password}".encode()).decode()
contest = "bapc-metadata"


def sql(statement):
    return subprocess.check_output(
        ["psql", os.environ["DATABASE_URL"], "-XqAt", "-v", "ON_ERROR_STOP=1", "-c", statement],
        text=True,
    )


def post_metadata(yaml, status):
    boundary = "bapc-metadata-fixture"
    body = (
        f"--{boundary}\r\n"
        'Content-Disposition: form-data; name="data"; filename="problems.yaml"\r\n'
        "Content-Type: application/yaml\r\n\r\n"
        f"{yaml}\r\n--{boundary}--\r\n"
    ).encode()
    req = Request(
        f"{base}/api/v4/contests/{contest}/problems/add-data",
        data=body,
        headers={
            "Authorization": authorization,
            "Content-Type": f"multipart/form-data; boundary={boundary}",
        },
    )
    try:
        response = urlopen(req, timeout=20)
    except HTTPError as exc:
        response = exc
    with response:
        data = response.read()
        assert response.status == status, (response.status, data)
        return json.loads(data)


def snapshot():
    return json.loads(sql("""
        SELECT json_build_object(
            'catalog', (SELECT json_agg(json_build_array(id, name, catalog_time_limit)
                          ORDER BY external_id) FROM problems WHERE external_id LIKE 'batch-%'),
            'links', (SELECT json_agg(json_build_array(problem_id, short_name, color, ordinal)
                        ORDER BY ordinal) FROM contest_problems WHERE contest_id=c.id),
            'events', (SELECT json_agg(entity_id ORDER BY id)
                         FROM events WHERE contest_id=c.id AND entity_type='problems')
        ) FROM contests c WHERE external_id='bapc-metadata'
    """))


sql("INSERT INTO contests(id,external_id,name) VALUES"
    "('10000000-0000-7000-8000-000000000033','bapc-metadata','Metadata fixture')")
ids = post_metadata("""
- {id: batch-a, name: {en: Alpha}, label: A, rgb: '#ff0000', time_limit: 2.75}
- {id: batch-b, name: Beta}
""", 200)
assert len(ids) == 2 and ids[0] != ids[1], ids
accepted = snapshot()
assert accepted == {
    "catalog": [[ids[0], "Alpha", 2.75], [ids[1], "Beta", None]],
    "links": [[ids[0], "A", "#ff0000", 0], [ids[1], "batch-b", None, 1]],
    "events": ids,
}, accepted

# The third item reaches the contest link rule after its own catalog upsert.
failure = post_metadata("""
- {id: batch-a, name: Renamed, label: X, time_limit: 9}
- {id: batch-c, name: Gamma, label: C}
- {id: batch-d, name: Delta, label: ''}
""", 400)
assert failure == {"error": "invalid_contest_configuration"}, failure
assert snapshot() == accepted, "rejected batch changed the catalog, contest links, or events"
print("METADATA: valid catalog, links and ordered events committed; rejected batch left all unchanged")
