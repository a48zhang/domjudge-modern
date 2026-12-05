"""Exercise two UI SSE requests alongside submissions on a disposable Web Function contest.

Set DJ_FC_CORE_URL, DJ_FC_SSE_CONTEST, DJ_FC_SSE_PROBLEM, DJ_FC_SSE_LANGUAGE
(UUIDs), and DJ_FC_SSE_USER / DJ_FC_SSE_PASSWORD for one existing team account.
Use a running contest with a C++ sum-of-two-integers problem, submission
pacing disabled, and no other submitters or runners. This probe leaves two
synthetic submissions in that contest.
"""
import json
import os
import urllib.parse
import urllib.request
from contextlib import ExitStack
from hashlib import sha256
from uuid import UUID, uuid4


base = os.environ["DJ_FC_CORE_URL"].rstrip("/")
contest, problem, language = (
    str(UUID(os.environ[f"DJ_FC_SSE_{part}"]))
    for part in ("CONTEST", "PROBLEM", "LANGUAGE")
)
updates = f"/api/contests/{contest}/updates"
timeout = 24  # Allows the 15-second SSE heartbeat but bounds a buffered/stalled response.


def request(path, token=None, data=None, content_type="application/json", **extra):
    headers = {"Accept-Encoding": "identity", **extra}
    if token:
        headers["Authorization"] = f"Bearer {token}"
    if data is not None:
        headers["Content-Type"] = content_type
        if content_type == "application/json":
            data = json.dumps(data).encode()
    return urllib.request.urlopen(
        urllib.request.Request(base + path, data, headers), timeout=timeout
    )


def open_stream(stack, token, since=None):
    query = {"view": "team"}
    if since is not None:
        query["since_token"] = since  # Same resume parameter as the React client.
    stream = stack.enter_context(
        request(f"{updates}?{urllib.parse.urlencode(query)}",
                token, Accept="text/event-stream")
    )
    assert stream.headers.get_content_type() == "text/event-stream"
    return stream


def frames(stream):
    fields = {}
    for raw in stream:
        line = raw.decode().rstrip("\r\n")
        if not line:
            if "data" in fields:
                yield fields.get("id"), json.loads(fields["data"])
            fields = {}
        else:
            field, _, value = line.partition(":")
            if field in ("id", "data"):
                fields[field] = value.lstrip(" ")
    raise AssertionError("SSE closed before the expected submission update")


def changed(events, after=None):
    for event, frame in events:
        if event and "submissions" in frame["sections"] and (
            after is None or UUID(event) > UUID(after)
        ):
            assert frame["token"] == event
            return event


def submit(token):
    name = f"fc-sse-{uuid4().hex}.cpp"
    source = (f"// {name}\n#include <iostream>\n"
              "int main() { int a, b; std::cin >> a >> b; "
              "std::cout << a+b << '\\n'; }\n").encode()
    with request("/api/judging/source", token, source, "application/octet-stream") as r:
        digest = json.load(r)["sha256"]
    assert digest == sha256(source).hexdigest()
    with request("/api/judging/submissions", token, {
        "contest_id": contest, "problem_id": problem, "language_id": language,
        "files": [{"name": name, "sha256": digest}],
    }) as r:
        assert r.status == 201
        submission = json.load(r)["id"]
    with request(f"/api/judging/submissions/{submission}", token) as r:
        assert {"name": name, "sha256": digest} in json.load(r)["files_manifest"]
    with request(f"/api/judging/submissions/{submission}/source/{digest}", token) as r:
        assert r.read() == source


with request("/api/identity/login", data={
    "username": os.environ["DJ_FC_SSE_USER"], "password": os.environ["DJ_FC_SSE_PASSWORD"],
}) as response:
    token = json.load(response)["access_token"]

with ExitStack() as stack:
    first = frames(open_stream(stack, token))
    transient = open_stream(stack, token)
    second = frames(transient)
    for events in (first, second):
        event, frame = next(events)
        assert event is None and "submissions" in frame["sections"]

    submit(token)
    cursor = changed(first)
    assert changed(second) == cursor
    transient.close()

    submit(token)
    expected = changed(first, cursor)
    assert changed(frames(open_stream(stack, token, cursor)), cursor) == expected

print("Two UI SSE streams observed the same submission update; "
      "submit/detail/source read completed in flight; resume replayed the next update.")
