"""Import one portable historical contest through the real control plane."""
import io
import json
import os
import pathlib
import urllib.error
import urllib.request
import zipfile
from uuid import uuid4

BASE = os.environ["DJ_SMOKE_BASE"]
ADMIN_PASSWORD = os.environ["DJ_SMOKE_ADMIN_PASSWORD"]


def request(path, method="GET", data=None, auth=None, status=200, content_type=None):
    headers = {"Authorization": f"Bearer {auth}"} if auth else {}
    if data is not None:
        headers["Content-Type"] = content_type or "application/json"
        if content_type is None:
            data = json.dumps(data).encode()
    req = urllib.request.Request(BASE + path, data, headers, method=method)
    try:
        resp = urllib.request.urlopen(req, timeout=20)
    except urllib.error.HTTPError as error:
        resp = error
    with resp:
        body = resp.read()
        assert resp.status == status, (method, path, resp.status, status, body)
        if body and "json" in resp.headers.get("Content-Type", ""):
            return json.loads(body)
        return body


def pack(files):
    dest = io.BytesIO()
    with zipfile.ZipFile(dest, "w", compression=zipfile.ZIP_DEFLATED) as z:
        for name, content in files.items():
            z.writestr(name, content)
    return dest.getvalue()


tag = uuid4().hex[:12]
auth = request("/api/identity/login", "POST", {"username": "smoke-admin", "password": ADMIN_PASSWORD})["access_token"]
problem = request("/api/problems", "POST", {
    "external_id": "history-problem-" + tag, "name": "Historical Sum", "visibility": "public"
}, auth, 201)
fixture = pathlib.Path(__file__).resolve().parent.parent / "web/tests/fixtures/compiler.zip"
compiler = request(f"/api/problems/executables?name=history-cpp-{tag}&type=compile",
                   "POST", fixture.read_bytes(), auth, 201, "application/zip")
language = request("/api/problems/languages", "POST", {
    "name": f"Archived C++ {tag}", "extensions": ["cpp"], "entry_point_required": False,
    "allow_submit": True, "time_factor": 1, "compile_exec_hash": compiler["sha256"],
}, auth, 201)
external = "imported-" + tag
start = "2025-11-30T12:00:00Z"
first = "2025-11-30T12:03:00Z"
last = "2025-11-30T12:05:00Z"
meta = {"id": "source-" + tag, "name": "Source contest", "start_time": start,
        "duration": "5:00:00", "penalty_time": 20, "public": True}
teams = [{"id": "team:one", "name": "Archived team", "group_ids": []}]
problems = [{"id": problem["external_id"], "label": "A", "name": problem["name"], "ordinal": 0}]
source = {"sum.cpp": b'#include "helper.hpp"\nint main(){return sum();}\n',
          "helper.hpp": b"int sum(){return 0;}\n"}


def frame(kind, item):
    return {"type": kind, "id": item["id"], "data": item}


def submission(id_, timestamp, files=None):
    return frame("submissions", {"id": id_, "team_id": "team:one", "problem_id": problem["external_id"],
                                  "language_id": "cpp:legacy", "time": timestamp, "files": files})


def verdict(id_, submission_id, code, time, selected):
    return frame("judgements", {"id": id_, "submission_id": submission_id, "judgement_type_id": code,
                                 "start_time": time, "end_time": time, "valid": selected})


frames = [
    {"type": "contest", "id": None, "data": meta},
    frame("languages", {"id": "cpp:legacy", "name": language["name"]}),
    *(frame("teams", t) for t in teams),
    *(frame("problems", p) for p in problems),
    submission("source-first", first, [{"href": "https://archive.invalid/sources.zip",
                                        "filename": "submission.zip", "mime": "application/zip"}]),
    submission("source-last", last),
    verdict("native-wa", "source-first", "WA", first, True),
    verdict("excluded-ac", "source-first", "AC", last, False),
    verdict("selected-ac", "source-last", "AC", last, True),
    frame("runs", {"id": "native-run-ac", "judgement_id": "native-wa", "ordinal": 1,
                   "judgement_type_id": "AC", "time": first, "run_time": 0.01025}),
    frame("clarifications", {"id": "old-question", "from_team_id": "team:one",
                             "problem_id": problem["external_id"], "text": "Private question", "time": first}),
    frame("clarifications", {"id": "old-answer", "reply_to_id": "old-question",
                             "to_team_id": "team:one", "text": "Private answer", "time": last}),
    frame("clarifications", {"id": "old-public", "text": "Public notice", "time": last}),
]
archive_members = {
    "api.json": json.dumps({"version": "2022-07"}),
    "contest.json": json.dumps(meta), "teams.json": json.dumps(teams), "problems.json": json.dumps(problems),
    "event-feed.ndjson": "\n".join(json.dumps(f) for f in frames) + "\n",
    "submissions/source-first/submission.zip": pack(source),
}
archive = pack(archive_members)
bad_members = dict(archive_members)
bad_members["event-feed.ndjson"] = archive_members["event-feed.ndjson"].replace(
    '"language_id": "cpp:legacy"', '"language_id": "unmapped:legacy"')
bad_id = "rollback-" + tag
bad = request(f"/api/contests/archive?profile=history&external_id={bad_id}",
              "POST", pack(bad_members), auth, 422, "application/zip")
assert bad["error"] == "archive_history_reference_not_mapped"
request(f"/api/ccs/contests/{bad_id}/contest", auth=auth, status=404)
url = f"/api/contests/archive?profile=history&external_id={external}"
request(url, "POST", archive, status=401, content_type="application/zip")
result = request(url, "POST", archive, auth, 201, "application/zip")
assert result["profile"] == "history", result
assert result["history"] == {"source_contest_id": meta["id"], "submissions": 2, "judgements": 3,
                              "runs": 1, "clarifications": 3, "embedded_sources": 1}, result
cid = result["contest_id"]
assert request(f"/api/contests/{cid}", auth=auth)["lifecycle"] == "finalized"
rows = request(f"/api/ccs/contests/{external}/scoreboard", auth=auth)["rows"]
assert len(rows) == 1 and rows[0]["score"] == {"num_solved": 1, "total_time": 25}, rows
clars = request(f"/api/ccs/contests/{external}/clarifications")
assert [clar["id"] for clar in clars] == ["old-public"], clars
all_clars = {clar["id"]: clar for clar in request(f"/api/ccs/contests/{external}/clarifications", auth=auth)}
assert all_clars["old-answer"]["reply_to_id"] == "old-question"
assert all_clars["old-answer"]["to_team_id"] == all_clars["old-question"]["from_team_id"]
download = f"/api/contests/{cid}/archive-history/sources/source-first"
request(download, status=401)
with zipfile.ZipFile(io.BytesIO(request(download, auth=auth))) as files:
    assert files.namelist() == list(source)
    assert {name: files.read(name) for name in files.namelist()} == source
request(f"/api/contests/{cid}/archive-history/sources/source-last", auth=auth, status=404)
ccs_base = f"/api/ccs/contests/{external}/submissions"
linked = request(f"{ccs_base}/source-first", auth=auth)
assert linked["files"] == [{"href": f"contests/{external}/submissions/source-first/files",
                            "filename": "submission.zip", "mime": "application/zip"}]
assert "files" not in request(f"{ccs_base}/source-first")
assert "files" not in request(f"{ccs_base}/source-last", auth=auth)
request(f"{ccs_base}/source-last/files", auth=auth, status=404)
with zipfile.ZipFile(io.BytesIO(request(f"/api/ccs/{linked['files'][0]['href']}", auth=auth))) as files:
    assert files.namelist() == list(source)
    assert {name: files.read(name) for name in files.namelist()} == source
archived_verdicts = request(f"/api/ccs/contests/{external}/judgements", auth=auth)
assert {j["id"]: j["judgement_type_id"] for j in archived_verdicts} == {"native-wa": "WA", "selected-ac": "AC"}
archived_runs = request(f"/api/ccs/contests/{external}/runs", auth=auth)
assert len(archived_runs) == 1 and archived_runs[0]["judgement_id"] == "native-wa"
assert archived_runs[0]["judgement_type_id"] == "AC" and archived_runs[0]["run_time"] == 0.01025

portable = request(f"/api/contests/{cid}/archive?include_sources=true", auth=auth)
with zipfile.ZipFile(io.BytesIO(portable)) as exported:
    assert "submissions/source-last/submission.zip" not in exported.namelist()
    assert {j["id"] for j in json.loads(exported.read("judgements.json"))} == {"native-wa", "selected-ac"}
    with zipfile.ZipFile(io.BytesIO(exported.read("submissions/source-first/submission.zip"))) as files:
        assert files.namelist() == list(source)
        assert {name: files.read(name) for name in files.namelist()} == source
again = "restored-" + tag
again_url = f"/api/contests/archive?profile=history&external_id={again}"
restored = request(again_url, "POST", portable, auth, 201, "application/zip")
assert restored["history"]["embedded_sources"] == 1 and restored["history"]["clarifications"] == 3
again_rows = request(f"/api/ccs/contests/{again}/scoreboard", auth=auth)["rows"]
assert again_rows[0]["rank"] == rows[0]["rank"] and again_rows[0]["score"] == rows[0]["score"]
assert {j["id"]: j["judgement_type_id"] for j in request(f"/api/ccs/contests/{again}/judgements", auth=auth)} == {
    "native-wa": "WA", "selected-ac": "AC",
}
request(again_url, "POST", portable, auth, 409, "application/zip")
print("HISTORY_PROFILE_EFFECTIVE_SCORE_CLARIFICATIONS_SOURCE_AND_REIMPORT_OK")
