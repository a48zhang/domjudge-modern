use axum::{
    body::{to_bytes, Body},
    http::{Method, Request, StatusCode},
    Router,
};
use identity::{AuthContext, Role};
use object_store::{memory::InMemory, path::Path, ObjectStore};
use serde_json::{json, Value};
use sqlx::PgPool;
use std::sync::Arc;
use tower::ServiceExt;
use uuid::{uuid, Uuid};

const HOST_A: Uuid = uuid!("20000000-0000-7000-8000-000000000001");
const HOST_B: Uuid = uuid!("20000000-0000-7000-8000-000000000002");
const ACTOR_A: Uuid = uuid!("10000000-0000-7000-8000-000000000001");
const ACTOR_B: Uuid = uuid!("10000000-0000-7000-8000-000000000002");
const TEAM: Uuid = uuid!("10000000-0000-7000-8000-000000000003");
const CONTEST: Uuid = uuid!("10000000-0000-7000-8000-000000000004");
const PROBLEM: Uuid = uuid!("30000000-0000-7000-8000-000000000001");
const LANGUAGE: Uuid = uuid!("30000000-0000-7000-8000-000000000003");

async fn request(
    app: &Router,
    method: Method,
    path: &str,
    auth: (Uuid, Role),
    body: Option<Value>,
) -> (StatusCode, Value) {
    let builder = Request::builder()
        .uri(path)
        .method(method)
        .extension(AuthContext {
            user_id: Some(auth.0),
            roles: vec![auth.1],
        });
    let req = match body {
        Some(v) => builder
            .header("Content-Type", "application/json")
            .body(Body::from(v.to_string())),
        None => builder.body(Body::empty()),
    }
    .unwrap();
    let result = app.clone().oneshot(req).await.unwrap();
    let status = result.status();
    let bytes = to_bytes(result.into_body(), usize::MAX).await.unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database with all workspace migrations applied"]
async fn team_java_entry_point_is_required_only_without_package_driver() {
    let db = PgPool::connect(&std::env::var("DJ_JUDGING_TEST_URL").unwrap())
        .await
        .unwrap();
    let seeded = include_str!("leases.sql")
        .split_once("BEGIN;")
        .unwrap()
        .1
        .split_once("INSERT INTO submissions")
        .unwrap()
        .0;
    sqlx::raw_sql(seeded).execute(&db).await.unwrap();
    sqlx::raw_sql(r#"
      INSERT INTO contests(id,external_id,name,lifecycle,start_time,start_time_enabled) VALUES('10000000-0000-7000-8000-000000000004','fixture','Fixture','active',now()-interval '1 minute',true);
      INSERT INTO teams(id,contest_id,user_id,external_id,name) VALUES('10000000-0000-7000-8000-000000000005','10000000-0000-7000-8000-000000000004','10000000-0000-7000-8000-000000000003','t','Team');
      INSERT INTO contest_problems(contest_id,problem_id,short_name) VALUES('10000000-0000-7000-8000-000000000004','30000000-0000-7000-8000-000000000001','A');
      UPDATE problem_versions SET testcases='[{"id":"a","input":{"sha256":"a"},"answer":{"sha256":"b"}}]';
      UPDATE problems SET active_version_id='30000000-0000-7000-8000-000000000002';
      UPDATE languages SET name='Java',extensions=ARRAY['java'],entry_point_required=true,compile_exec_hash=repeat('c',64);
    "#).execute(&db).await.unwrap();
    let store = Arc::new(InMemory::new());
    let manifest = Path::from("blobs/sha256/fixture");
    store.put(&manifest, "{}".into()).await.unwrap();
    let app = domjudge_judging::router_with_store(db.clone(), store.clone());
    let upload = app
        .clone()
        .oneshot(
            Request::post("/api/judging/source")
                .extension(AuthContext {
                    user_id: Some(TEAM),
                    roles: vec![Role::Team],
                })
                .body(Body::from(
                    "public class Solution { public static void main(String[] args) {} }",
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(upload.status(), StatusCode::CREATED);
    let source: Value =
        serde_json::from_slice(&to_bytes(upload.into_body(), usize::MAX).await.unwrap()).unwrap();
    let submit = |entry: Option<&str>| {
        let mut payload = json!({"contest_id":CONTEST,"problem_id":PROBLEM,"language_id":LANGUAGE,
            "files":[{"name":"Solution.java","sha256":source["sha256"]}]});
        if let Some(entry) = entry {
            payload["entry_point"] = json!(entry);
        }
        request(
            &app,
            Method::POST,
            "/api/judging/submissions",
            (TEAM, Role::Team),
            Some(payload),
        )
    };

    let (status, body) = submit(None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body, json!({"error":"entry_point_required"}));
    let (status, body) = submit(Some("Solution")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let driver = json!({"files":[{"path":"include/java/Main.java","sha256":"d".repeat(64)}]});
    store
        .put(&manifest, driver.to_string().into())
        .await
        .unwrap();
    let (status, body) = submit(None).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let compile: Value = sqlx::query_scalar(
        "SELECT t.payload FROM submissions s JOIN judge_tasks t ON s.active_judging_id=t.judging_id
         WHERE s.id=$1 AND t.kind='compile'",
    )
    .bind(body["id"].as_str().unwrap().parse::<Uuid>().unwrap())
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(compile["command"][1], "ENTRY_POINT=Main");
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database with all workspace migrations applied"]
async fn submission_through_two_runner_leases_and_staged_rejudge() {
    let db =
        PgPool::connect(&std::env::var("DJ_JUDGING_TEST_URL").expect("disposable test database"))
            .await
            .unwrap();
    let seeded = include_str!("leases.sql")
        .split_once("INSERT INTO submissions")
        .unwrap()
        .0;
    let seeded = seeded.split_once("BEGIN;").unwrap().1;
    sqlx::raw_sql(seeded).execute(&db).await.unwrap();
    sqlx::raw_sql(r#"
      INSERT INTO contests(id,external_id,name,lifecycle,start_time,start_time_enabled) VALUES('10000000-0000-7000-8000-000000000004','fixture','Fixture','active',now()-interval '1 minute',true);
      INSERT INTO teams(id,contest_id,user_id,external_id,name) VALUES('10000000-0000-7000-8000-000000000005','10000000-0000-7000-8000-000000000004','10000000-0000-7000-8000-000000000003','t','Team');
      INSERT INTO contest_problems(contest_id,problem_id,short_name) VALUES('10000000-0000-7000-8000-000000000004','30000000-0000-7000-8000-000000000001','A');
      UPDATE problem_versions SET testcases='[{"id":"a","sample":true,"input":{"sha256":"a"},"answer":{"sha256":"b"}},{"id":"b","sample":false,"input":{"sha256":"a"},"answer":{"sha256":"b"}}]';
      UPDATE problems SET active_version_id='30000000-0000-7000-8000-000000000002';
    "#).execute(&db).await.unwrap();
    let store = Arc::new(InMemory::new());
    store
        .put(&Path::from("blobs/sha256/fixture"), "{}".into())
        .await
        .unwrap();
    let app = domjudge_judging::router_with_store(db.clone(), store.clone());
    let upload = app
        .clone()
        .oneshot(
            Request::post("/api/judging/source")
                .extension(AuthContext {
                    user_id: Some(TEAM),
                    roles: vec![Role::Team],
                })
                .body(Body::from("int main(){}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(upload.status(), StatusCode::CREATED);
    let data: Value =
        serde_json::from_slice(&to_bytes(upload.into_body(), usize::MAX).await.unwrap()).unwrap();
    let id = Uuid::now_v7();
    let submission = json!({"id":id,"contest_id":CONTEST,"problem_id":PROBLEM,"language_id":LANGUAGE,
        "files":[{"name":"solution.cpp","sha256":data["sha256"]}]});
    sqlx::query("UPDATE contests SET submission_enabled=false WHERE id=$1")
        .bind(CONTEST)
        .execute(&db)
        .await
        .unwrap();
    assert_eq!(
        request(
            &app,
            Method::POST,
            "/api/judging/submissions",
            (TEAM, Role::Team),
            Some(submission.clone())
        )
        .await,
        (StatusCode::FORBIDDEN, json!({"error":"submissions_paused"}))
    );
    let admitted: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM submissions WHERE id=$1)")
        .bind(id)
        .fetch_one(&db)
        .await
        .unwrap();
    assert!(!admitted);
    sqlx::query("UPDATE contests SET submission_enabled=true WHERE id=$1")
        .bind(CONTEST)
        .execute(&db)
        .await
        .unwrap();
    let (code, body) = request(
        &app,
        Method::POST,
        "/api/judging/submissions",
        (TEAM, Role::Team),
        Some(submission.clone()),
    )
    .await;
    assert_eq!(code, StatusCode::CREATED, "{body}");
    assert_eq!(
        request(
            &app,
            Method::POST,
            "/api/judging/submissions",
            (TEAM, Role::Team),
            Some(submission)
        )
        .await
        .0,
        StatusCode::OK
    );

    // Team's legacy list, paginated list, and detail must agree through the first lease.
    let check_app = &app;
    let expect_state = |expected: &'static str| async move {
        let auth = (TEAM, Role::Team);
        let (code, list) = request(
            check_app,
            Method::GET,
            "/api/judging/submissions",
            auth,
            None,
        )
        .await;
        assert_eq!(code, StatusCode::OK, "{list}");
        assert_eq!(list[0]["id"], json!(id));
        assert_eq!(list[0]["status"], expected);
        let (code, page) = request(
            check_app,
            Method::GET,
            "/api/judging/submissions/page",
            auth,
            None,
        )
        .await;
        assert_eq!(code, StatusCode::OK, "{page}");
        assert_eq!(page["items"][0]["status"], expected);
        let (code, detail) = request(
            check_app,
            Method::GET,
            &format!("/api/judging/submissions/{id}"),
            auth,
            None,
        )
        .await;
        assert_eq!(code, StatusCode::OK, "{detail}");
        assert_eq!(detail["status"], expected);
    };
    expect_state("pending").await;
    let claim = "/api/judging/tasks/claim";
    let (code, compile) = request(
        &app,
        Method::POST,
        claim,
        (ACTOR_A, Role::Judgehost),
        Some(json!({"worker_id":HOST_A})),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{compile}");
    assert_eq!(compile["kind"], "compile");
    expect_state("running").await;
    let finish = |t: &Value| format!("/api/judging/tasks/{}/result", t["id"].as_str().unwrap());
    assert_eq!(
        request(
            &app,
            Method::POST,
            &finish(&compile),
            (ACTOR_A, Role::Judgehost),
            Some(json!({"worker_id":HOST_A,
         "lease_epoch":compile["lease_epoch"],"verdict":"accepted","artifact_key":"1".repeat(64)}))
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    let ((code_a, a), (code_b, b)) = tokio::join!(
        request(
            &app,
            Method::POST,
            claim,
            (ACTOR_A, Role::Judgehost),
            Some(json!({"worker_id":HOST_A}))
        ),
        request(
            &app,
            Method::POST,
            claim,
            (ACTOR_B, Role::Judgehost),
            Some(json!({"worker_id":HOST_B}))
        )
    );
    assert_eq!((code_a, code_b), (StatusCode::OK, StatusCode::OK));
    assert_ne!(a["id"], b["id"]);
    assert_eq!(a["judging_id"], b["judging_id"]);
    assert_eq!(a["payload"]["files"][0]["name"], "program");
    let (status, hosts) = request(
        &app,
        Method::GET,
        "/api/judging/hosts",
        (TEAM, Role::Jury),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    for host in [HOST_A, HOST_B] {
        let row = hosts
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == json!(host))
            .unwrap();
        assert_eq!(row["active_slots"], 1);
    }
    let (status, _) = request(
        &app,
        Method::POST,
        &format!("/api/judging/hosts/{HOST_A}/heartbeat"),
        (ACTOR_A, Role::Judgehost),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let occupied: Value = sqlx::query_scalar("SELECT payload FROM events WHERE entity_type='judgehosts' AND entity_id=$1 AND op='heartbeat' ORDER BY id DESC LIMIT 1")
        .bind(HOST_A).fetch_one(&db).await.unwrap();
    assert_eq!(occupied["active_slots"], 1);
    let compare_key = "7".repeat(64);
    let validator_key = "8".repeat(64);
    let interaction_key = "9".repeat(64);
    for (hash, bytes) in [
        (&compare_key, b"one bounded comparison".to_vec()),
        (&validator_key, vec![b'b'; 70 * 1024]),
        (&interaction_key, b"private transcript".to_vec()),
    ] {
        store
            .put(&Path::from(format!("blobs/sha256/{hash}")), bytes.into())
            .await
            .unwrap();
    }
    for (t, host, actor, verdict) in [(&a, HOST_A, ACTOR_A, "AC"), (&b, HOST_B, ACTOR_B, "WA")] {
        assert_eq!(
            request(
                &app,
                Method::POST,
                &finish(t),
                (actor, Role::Judgehost),
                Some(json!({"worker_id":host,"lease_epoch":t["lease_epoch"],"verdict":verdict,
                   "cpu_time_ms":23,"wall_time_ms":24,"mem_kb":25,
                   "output_diff_key":compare_key,"validator_log_key":validator_key,"interaction_log_key":interaction_key}))
            )
            .await
            .0,
            StatusCode::NO_CONTENT
        );
    }
    let (_, detail) = request(
        &app,
        Method::GET,
        &format!("/api/judging/submissions/{id}"),
        (TEAM, Role::Team),
        None,
    )
    .await;
    assert_eq!(detail["verdict"], "WA");
    assert_eq!(detail["sample_details_enabled"], false);
    assert_eq!(detail["runs"], json!([]));
    let toggle = format!("/api/judging/contests/{CONTEST}/sample-details");
    let staff = (TEAM, Role::Jury);
    let (_, listing) = request(
        &app,
        Method::GET,
        &format!("/api/judging/submissions/{id}"),
        staff,
        None,
    )
    .await;
    assert_eq!(listing["runs"].as_array().unwrap().len(), 2);
    let private = &listing["runs"][1];
    assert_eq!(private["testcase_id"], "b");
    assert_eq!(private["mem_kb"], 25);
    assert_eq!(private["has_compare_log"], true);
    assert_eq!(private["has_validator_log"], true);
    assert_eq!(private["has_interaction_log"], true);
    assert!(private.get("output_diff_key").is_none());
    let run = private["id"].as_str().unwrap();
    let diag = format!("/api/judging/submissions/{id}/runs/{run}/diagnostics/validator");
    assert_eq!(
        request(&app, Method::GET, &diag, (TEAM, Role::Team), None)
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        request(&app, Method::GET, &diag, (ACTOR_A, Role::Judgehost), None)
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    let reply = app
        .clone()
        .oneshot(
            Request::get(&diag)
                .extension(AuthContext {
                    user_id: Some(TEAM),
                    roles: vec![Role::Jury],
                })
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(reply.status(), StatusCode::OK);
    assert_eq!(reply.headers()["content-type"], "text/plain; charset=utf-8");
    let bytes = to_bytes(reply.into_body(), usize::MAX).await.unwrap();
    assert!(bytes.len() <= 64 * 1024);
    assert!(String::from_utf8_lossy(&bytes).contains("truncated"));
    let mismatch = format!(
        "/api/judging/submissions/{}/runs/{run}/diagnostics/compare",
        Uuid::now_v7()
    );
    assert_eq!(
        request(&app, Method::GET, &mismatch, staff, None).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        request(
            &app,
            Method::PUT,
            &toggle,
            (TEAM, Role::Team),
            Some(json!({"team_sample_details":true}))
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        request(
            &app,
            Method::PUT,
            &toggle,
            staff,
            Some(json!({"team_sample_details":true}))
        )
        .await
        .0,
        StatusCode::OK
    );
    let (_, detail) = request(
        &app,
        Method::GET,
        &format!("/api/judging/submissions/{id}"),
        (TEAM, Role::Team),
        None,
    )
    .await;
    assert_eq!(detail["sample_details_enabled"], true);
    let sample = detail["runs"].as_array().unwrap();
    assert_eq!(sample.len(), 1);
    assert_eq!(sample[0]["testcase_id"], "a");
    assert_eq!(sample[0]["sample"], true);
    assert_eq!(sample[0]["cpu_time_ms"], 23);
    assert_eq!(sample[0]["mem_kb"], Value::Null);
    assert_eq!(sample[0]["has_compare_log"], false);
    assert_eq!(sample[0]["has_validator_log"], false);
    assert_eq!(sample[0]["has_interaction_log"], false);
    let sample_run = sample[0]["id"].as_str().unwrap();
    let sample_transcript = format!(
        "/api/judging/submissions/{id}/runs/{sample_run}/diagnostics/interaction"
    );
    assert_eq!(
        request(&app, Method::GET, &sample_transcript, (TEAM, Role::Team), None)
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert!(!detail.to_string().contains(&validator_key));
    assert_eq!(
        request(
            &app,
            Method::GET,
            &format!("/api/judging/submissions/{id}"),
            (ACTOR_A, Role::Team),
            None
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );

    let (code, batch) = request(
        &app,
        Method::POST,
        "/api/judging/rejudgings",
        (TEAM, Role::Jury),
        Some(json!({"reason":"fixture","filter":{"contest_id":CONTEST},"repeat_count":2})),
    )
    .await;
    assert_eq!(code, StatusCode::CREATED, "{batch}");
    let batch_id = batch["id"].as_str().unwrap();
    assert_eq!(
        request(
            &app,
            Method::POST,
            &format!("/api/judging/rejudgings/{batch_id}/cancel"),
            (TEAM, Role::Jury),
            None
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    let (_, detail) = request(
        &app,
        Method::GET,
        &format!("/api/judging/submissions/{id}"),
        (TEAM, Role::Team),
        None,
    )
    .await;
    assert_eq!(detail["verdict"], "WA");
    let boundary = "domjudge-fixture";
    let parts=[
      ("problem",None,"p"),
      ("language",None,"cpp"),
      ("code[]",Some("main.cpp"),"int main(){}"),
      ("code[]",Some("header.hpp"),"#pragma once"),
    ].into_iter().map(|(name,file,body)|{
        let filename=file.map(|f|format!(r#"; filename="{f}""#)).unwrap_or_default();
        format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"{filename}\r\n\r\n{body}\r\n")
    }).collect::<String>()+&format!("--{boundary}--\r\n");
    let out = app
        .clone()
        .oneshot(
            Request::post("/api/contests/fixture/submissions")
                .header(
                    "Content-Type",
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .extension(AuthContext {
                    user_id: Some(TEAM),
                    roles: vec![Role::Team],
                })
                .body(Body::from(parts.clone()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(out.status(), StatusCode::OK);
    let cli: Value =
        serde_json::from_slice(&to_bytes(out.into_body(), usize::MAX).await.unwrap()).unwrap();
    let _: Uuid = cli["id"].as_str().unwrap().parse().unwrap();
    assert!(cli["time"].is_string());
    let refs = json!({"reference_submissions":[{
       "path":"submissions/accepted/main.cpp","files":[{"path":"submissions/accepted/main.cpp","sha256":data["sha256"]}],
       "expected_verdicts":["CORRECT"]
    }]});
    let version = uuid!("30000000-0000-7000-8000-000000000002");
    assert_eq!(
        domjudge_judging::schedule_reference_submissions(
            &db,
            store.as_ref(),
            TEAM,
            PROBLEM,
            version,
            &refs
        )
        .await
        .unwrap(),
        1
    );
    assert_eq!(
        domjudge_judging::schedule_reference_submissions(
            &db,
            store.as_ref(),
            TEAM,
            PROBLEM,
            version,
            &refs
        )
        .await
        .unwrap(),
        0
    );
    let reference: Value = sqlx::query_scalar(
        "SELECT expected_verdicts FROM submissions WHERE scope_type='reference'",
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(reference, json!(["CORRECT"]));
    sqlx::query(r#"
      INSERT INTO submissions(id,contest_id,problem_id,problem_version_id,team_id,user_id,language_id,files_manifest,valid,created_at)
      SELECT md5('pagination-fixture-'||n)::uuid,$1,$2,$3,'10000000-0000-7000-8000-000000000005',
             CASE WHEN n%2=0 THEN $4 ELSE $5 END,$6,'[]',n%2=0,'2025-01-01T01:02:03.456789Z'::timestamptz
      FROM generate_series(1,270) n"#)
      .bind(CONTEST).bind(PROBLEM).bind(version).bind(TEAM).bind(ACTOR_A).bind(LANGUAGE).execute(&db).await.unwrap();
    let page_url = format!("/api/judging/submissions/page?limit=37&contest_id={CONTEST}");
    let mut cursor = None::<String>;
    let mut seen = std::collections::HashSet::new();
    let mut previous = None::<(chrono::DateTime<chrono::Utc>, Uuid)>;
    let staff = (TEAM, Role::Jury);
    loop {
        let uri = match &cursor {
            Some(cursor) => format!("{page_url}&cursor={cursor}"),
            None => page_url.clone(),
        };
        let (status, page) = request(&app, Method::GET, &uri, staff, None).await;
        assert_eq!(status, StatusCode::OK, "{page}");
        let items = page["items"].as_array().unwrap();
        assert!(items.len() <= 37);
        for row in items {
            let id: Uuid = row["id"].as_str().unwrap().parse().unwrap();
            let at: chrono::DateTime<chrono::Utc> =
                row["created_at"].as_str().unwrap().parse().unwrap();
            assert!(seen.insert(id), "duplicate key between pages");
            if let Some(p) = previous {
                assert!(p > (at, id), "non-descending row order");
            }
            previous = Some((at, id));
        }
        cursor = page["next_cursor"].as_str().map(str::to_owned);
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(seen.len(), 272);
    let (_, page) = request(
        &app,
        Method::GET,
        &format!("{page_url}&verdict=WA&valid=true&status=done"),
        staff,
        None,
    )
    .await;
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    let (_, page) = request(
        &app,
        Method::GET,
        &format!("{page_url}&valid=false"),
        (TEAM, Role::Team),
        None,
    )
    .await;
    assert_eq!(
        page["items"],
        json!([]),
        "team may not read other user's invalid submissions"
    );
    assert_eq!(
        request(
            &app,
            Method::GET,
            &format!("{page_url}&cursor=invalid!"),
            staff,
            None
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );

    let paced = domjudge_judging::router_with_store_and_submission_interval(db.clone(), store, 60);
    let mut new_submission = json!({"id":Uuid::now_v7(),"contest_id":CONTEST,
      "problem_id":PROBLEM,"language_id":LANGUAGE,
      "files":[{"name":"solution.cpp","sha256":data["sha256"]}]});
    let send = |body| {
        request(
            &paced,
            Method::POST,
            "/api/judging/submissions",
            (TEAM, Role::Team),
            Some(body),
        )
    };
    let (a, b) = tokio::join!(send(new_submission.clone()), send(new_submission.clone()));
    let mut statuses = [a.0, b.0];
    statuses.sort_unstable();
    assert_eq!(statuses, [StatusCode::OK, StatusCode::CREATED]);
    assert_eq!(a.1["id"], b.1["id"]);
    new_submission["id"] = json!(Uuid::now_v7());
    let blocked = send(new_submission).await;
    assert_eq!(
        blocked,
        (
            StatusCode::TOO_MANY_REQUESTS,
            json!({"error":"submission_rate_limit"})
        )
    );
    let cli_request = || {
        Request::post("/api/contests/fixture/submissions")
            .header(
                "Content-Type",
                format!("multipart/form-data; boundary={boundary}"),
            )
            .extension(AuthContext {
                user_id: Some(TEAM),
                roles: vec![Role::Team],
            })
            .body(Body::from(parts.clone()))
            .unwrap()
    };
    assert_eq!(
        paced.clone().oneshot(cli_request()).await.unwrap().status(),
        StatusCode::TOO_MANY_REQUESTS
    );
    sqlx::query("UPDATE submission_rate SET accepted_at=clock_timestamp()-interval '61 seconds' WHERE contest_id=$1")
       .bind(CONTEST).execute(&db).await.unwrap();
    assert_eq!(
        paced.oneshot(cli_request()).await.unwrap().status(),
        StatusCode::OK
    );

    // The scoring deadline has passed, but the active contest still accepts receipts.
    sqlx::query("UPDATE contests SET lifecycle='ended', end_time=now() WHERE id=$1")
        .bind(CONTEST)
        .execute(&db)
        .await
        .unwrap();
    let late_body = |id: Uuid| {
        json!({"id":id,"contest_id":CONTEST,
      "problem_id":PROBLEM,"language_id":LANGUAGE,
      "files":[{"name":"solution.cpp","sha256":data["sha256"]}]})
    };
    let late_id = Uuid::now_v7();
    let (status, late_web) = request(
        &app,
        Method::POST,
        "/api/judging/submissions",
        (TEAM, Role::Team),
        Some(late_body(late_id)),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{late_web}");
    let out = app.clone().oneshot(cli_request()).await.unwrap();
    assert_eq!(out.status(), StatusCode::OK);
    let late_cli: Value =
        serde_json::from_slice(&to_bytes(out.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_eq!(late_cli.as_object().unwrap().len(), 2);
    assert!(late_cli["time"].is_string());
    let late_cli_id: Uuid = late_cli["id"].as_str().unwrap().parse().unwrap();
    let scheduled: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM submissions s JOIN judge_tasks j ON j.judging_id=s.active_judging_id
         WHERE s.id=ANY($1) AND s.contest_id=$2 AND j.kind='compile'",
    )
    .bind([late_id, late_cli_id].as_slice())
    .bind(CONTEST)
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(scheduled, 2);

    sqlx::query(
        "UPDATE judgings SET status='done', verdict='AC', compile_output='late diagnostic'
                 WHERE submission_id=$1",
    )
    .bind(late_id)
    .execute(&db)
    .await
    .unwrap();
    let detail = format!("/api/judging/submissions/{late_id}");
    let (_, team_detail) = request(&app, Method::GET, &detail, (TEAM, Role::Team), None).await;
    assert_eq!(team_detail["late"], true);
    assert_eq!(team_detail["verdict"], Value::Null);
    assert_eq!(team_detail["compile_output"], Value::Null);
    assert_eq!(team_detail["runs"], json!([]));
    let (_, staff_detail) = request(&app, Method::GET, &detail, staff, None).await;
    assert_eq!(staff_detail["late"], true);
    assert_eq!(staff_detail["verdict"], "AC");
    assert_eq!(staff_detail["compile_output"], "late diagnostic");
    let (_, team_list) = request(
        &app,
        Method::GET,
        "/api/judging/submissions",
        (TEAM, Role::Team),
        None,
    )
    .await;
    let row = team_list
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["id"] == json!(late_id))
        .unwrap();
    assert_eq!(row["late"], true);
    assert_eq!(row["verdict"], Value::Null);
    let (_, verdict_filter) = request(
        &app,
        Method::GET,
        &format!("{page_url}&verdict=AC"),
        (TEAM, Role::Team),
        None,
    )
    .await;
    assert!(verdict_filter["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|v| v["id"] != json!(late_id)));

    let settings = format!("/api/judging/contests/{CONTEST}/sample-details");
    let (status, changed) = request(
        &app,
        Method::PUT,
        &settings,
        staff,
        Some(json!({"team_show_late_result":true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{changed}");
    assert_eq!(changed["team_show_late_result"], true);
    let (status, changed) = request(
        &app,
        Method::PUT,
        &settings,
        staff,
        Some(json!({"team_sample_details":false})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{changed}");
    assert_eq!(changed["team_show_late_result"], true);
    let (_, detail_with_result) =
        request(&app, Method::GET, &detail, (TEAM, Role::Team), None).await;
    assert_eq!(detail_with_result["late"], true);
    assert_eq!(detail_with_result["verdict"], "AC");

    sqlx::query("UPDATE contests SET submission_enabled=false WHERE id=$1")
        .bind(CONTEST)
        .execute(&db)
        .await
        .unwrap();
    assert_eq!(
        request(
            &app,
            Method::POST,
            "/api/judging/submissions",
            (TEAM, Role::Team),
            Some(late_body(Uuid::now_v7()))
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    let disabled = app.clone().oneshot(cli_request()).await.unwrap();
    assert_eq!(disabled.status(), StatusCode::BAD_REQUEST);
    let error: Value =
        serde_json::from_slice(&to_bytes(disabled.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_eq!(
        error,
        json!({"code":400,"message":"Submissions for contest (temporarily) disabled"})
    );

    sqlx::query(
        "UPDATE contests SET lifecycle='active', start_time=now()+interval '1 minute' WHERE id=$1",
    )
    .bind(CONTEST)
    .execute(&db)
    .await
    .unwrap();
    assert_eq!(
        app.oneshot(cli_request()).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
}
