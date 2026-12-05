"""Verify validator circuit breaking through real HTTP and PostgreSQL.

Run against a fresh, disposable migrated database and a loopback control server.
Set DJ_PROBLEM_FUSE_DB (PostgreSQL URL), DJ_PROBLEM_FUSE_BASE (HTTP origin),
DJ_PROBLEM_FUSE_PASSWORD (fixture-admin password) and optionally DJ_PSQL.
The worker result is synthetic; the separate validation-output isolate fixture
covers how a real validator yields problem scope.
"""
import json
import os
import secrets
import subprocess
from urllib.error import HTTPError
from urllib.request import ProxyHandler, Request, build_opener
from uuid import uuid4


def run():
    db = os.environ["DJ_PROBLEM_FUSE_DB"]
    origin = os.environ["DJ_PROBLEM_FUSE_BASE"]
    local = build_opener(ProxyHandler({}))

    def request(path, method="GET", body=None, token=None, expect=200):
        headers = {} if token is None else {"Authorization": f"Bearer {token}"}
        data = None if body is None else json.dumps(body).encode()
        if data is not None:
            headers["Content-Type"] = "application/json"
        try:
            response = local.open(Request(origin + path, data, headers, method=method), timeout=5)
        except HTTPError as error:
            response = error
        with response:
            raw = response.read()
            assert response.status == expect, (method, path, response.status, expect, raw)
            return json.loads(raw) if raw else None

    def sql(statement):
        return subprocess.run(
            [os.environ.get("DJ_PSQL", "psql"), "-XAt", "--set=ON_ERROR_STOP=1", "-d", db],
            input=statement, check=True, text=True, capture_output=True,
        ).stdout.strip()

    def login(username, password):
        return request("/api/identity/login", "POST",
                       {"username": username, "password": password})["access_token"]

    admin = login("fixture-admin", os.environ["DJ_PROBLEM_FUSE_PASSWORD"])
    password = secrets.token_urlsafe(24)
    worker_name = "problem-fuse-" + uuid4().hex[:12]
    [account] = request("/api/identity/users/batch", "POST", {"accounts": [
        {"username": worker_name, "password": password, "roles": ["judgehost"]}
    ]}, admin, 201)
    actor = account["user"]["id"]
    host = request("/api/judging/hosts", "POST",
                   {"user_id": actor, "hostname": worker_name}, admin, 201)["id"]
    worker_token = request("/api/identity/tokens", "POST", {"scopes": ["judgehost"]},
                           login(worker_name, password), 201)["token"]

    pid, pver, other, over, language = [str(uuid4()) for _ in range(5)]
    sql(f"""
        INSERT INTO problems(id,external_id,name) VALUES
        ('{pid}','{pid}','Validator fault'), ('{other}','{other}','Unaffected problem');
        INSERT INTO problem_versions(id,problem_id,manifest_hash,limits,validation_mode,testcases) VALUES
        ('{pver}','{pid}','{pver}','{{}}','custom','[]'),
        ('{over}','{other}','{over}','{{}}','default','[]');
        INSERT INTO languages(id,name,extensions,compile_exec_hash)
        VALUES ('{language}','problem fuse fixture',ARRAY['fixture'],'fixture');
    """)
    tasks = []
    for problem, version, priority in [(pid, pver, 3), (pid, pver, 2), (other, over, 1)]:
        submission, judging, task = [str(uuid4()) for _ in range(3)]
        tasks.append(task)
        sql(f"""
            INSERT INTO submissions(id,problem_id,problem_version_id,language_id,user_id,files_manifest)
            VALUES ('{submission}','{problem}','{version}','{language}','{actor}','[]');
            INSERT INTO judgings(id,submission_id,priority) VALUES ('{judging}','{submission}',{priority});
            INSERT INTO judge_tasks(id,judging_id,kind,testcase_id,status,payload)
            VALUES ('{task}','{judging}','testcase','fixture','pending','{{}}');
        """)

    def claim(expect=200):
        return request("/api/judging/tasks/claim", "POST", {"worker_id": host}, worker_token, expect)

    def finish(lease, verdict, **details):
        request(f"/api/judging/tasks/{lease['id']}/result", "POST",
                {"worker_id": host, "lease_epoch": lease["lease_epoch"], "verdict": verdict, **details},
                worker_token, 204)

    failed = claim()
    assert failed["id"] == tasks[0], failed
    finish(failed, "internal-error", internal_error_scope="problem",
           internal_error="fixture output validator failed")
    [error] = request("/api/judging/errors", token=admin)
    assert (error["problem_id"], error["scope"], error["resolved"]) == (pid, "problem", False)
    assert sql(f"SELECT enabled FROM judgehosts WHERE id='{host}'") == "t"

    unaffected = claim()
    assert unaffected["id"] == tasks[2], unaffected
    finish(unaffected, "accepted")
    claim(204)
    assert sql(f"SELECT status FROM judge_tasks WHERE id='{tasks[1]}'") == "pending"
    print("PROBLEM_FUSE_BLOCKED_ONLY_AFFECTED_PROBLEM")

    request(f"/api/judging/errors/{error['id']}/resolve", "POST", token=admin, expect=204)
    [resolved] = request("/api/judging/errors", token=admin)
    assert (resolved["id"], resolved["resolved"]) == (error["id"], True)
    assert claim()["id"] == tasks[1]
    print("PROBLEM_FUSE_RESOLVED_AFFECTED_TASK_CLAIMED")


if __name__ == "__main__":
    run()
