use axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
};
use identity::{AuthContext, Role};
use object_store::{memory::InMemory, path::Path, ObjectStore};
use serde_json::{json, Value};
use sqlx::PgPool;
use std::sync::Arc;
use tower::ServiceExt;
use uuid::{uuid, Uuid};

const ACTOR: Uuid = uuid!("10000000-0000-7000-8000-000000000003");
const WORKER_USER: Uuid = uuid!("10000000-0000-7000-8000-000000000001");
const WORKER: Uuid = uuid!("20000000-0000-7000-8000-000000000001");
const PROBLEM: Uuid = uuid!("30000000-0000-7000-8000-000000000001");
const VERSION: Uuid = uuid!("30000000-0000-7000-8000-000000000002");
const SAMPLE: &str = "data/sample/one";
const SECRET: &str = "data/secret/two";

#[tokio::test]
#[ignore = "requires a fresh migrated disposable PostgreSQL database via DJ_JUDGING_TEST_URL"]
async fn reference_messages_follow_effective_leases_and_only_return_scoped_status() {
    let db = PgPool::connect(&std::env::var("DJ_JUDGING_TEST_URL").unwrap())
        .await
        .unwrap();
    let seed = include_str!("leases.sql")
        .split_once("BEGIN;")
        .unwrap()
        .1
        .split_once("INSERT INTO submissions")
        .unwrap()
        .0;
    sqlx::raw_sql(seed).execute(&db).await.unwrap();
    let testcases: Vec<_> = [SAMPLE, SECRET]
        .into_iter()
        .map(|path| {
            json!({
                "id":path,"input":{"sha256":"input"},"answer":{"sha256":"answer"}
            })
        })
        .collect();
    sqlx::query("UPDATE problem_versions SET testcases=$1")
        .bind(json!(testcases))
        .execute(&db)
        .await
        .unwrap();

    let path = "submissions/custom/message.cpp";
    let manifest = json!({"reference_submissions":[{
        "path":path,"files":[{"path":path,"sha256":"a".repeat(64)}],"expected_verdicts":[],
        "message_expectations":[
            {"scope":null,"testcase_ids":[SAMPLE,SECRET],"needle":"Exact needle"},
            {"scope":"sample","testcase_ids":[SAMPLE],"needle":"Exact needle"},
            {"scope":"secret","testcase_ids":[SECRET],"needle":"Unavailable needle"},
            {"scope":"unmatched","testcase_ids":[],"needle":"Absent scope"},
            {"scope":"sample/one","testcase_ids":[SAMPLE],"needle":""},
            {"scope":"sample/one","testcase_ids":[SAMPLE],"needle":"Lowercase check"}
        ]
    }]});
    let store = Arc::new(InMemory::new());
    store
        .put(
            &Path::from("blobs/sha256/fixture"),
            manifest.to_string().into(),
        )
        .await
        .unwrap();
    assert_eq!(
        domjudge_judging::schedule_reference_submissions(
            &db,
            store.as_ref(),
            ACTOR,
            PROBLEM,
            VERSION,
            &manifest
        )
        .await
        .unwrap(),
        1
    );
    let app = domjudge_judging::router_with_store(db.clone(), store);
    let judging: Uuid =
        sqlx::query_scalar("SELECT active_judging_id FROM submissions WHERE reference_path=$1")
            .bind(path)
            .fetch_one(&db)
            .await
            .unwrap();
    for (case, expected, matches) in [
        (None, None, None),
        (
            Some(SAMPLE),
            Some(json!([
                "Exact needle",
                "Exact needle",
                "",
                "Lowercase check"
            ])),
            Some(json!([true, true, true, false])),
        ),
        (
            Some(SECRET),
            Some(json!(["Exact needle", "Unavailable needle"])),
            None,
        ),
    ] {
        let (task, payload): (Uuid, Value) = sqlx::query_as(r#"UPDATE judge_tasks
            SET status='running',worker_id=$3,lease_until=clock_timestamp()+interval '60 seconds',lease_epoch=1
            WHERE judging_id=$1 AND testcase_id IS NOT DISTINCT FROM $2::text AND status='pending'
            RETURNING id,payload"#)
            .bind(judging).bind(case).bind(WORKER).fetch_one(&db).await.unwrap();
        assert_eq!(payload.get("judge_message_probes"), expected.as_ref());
        let mut result = json!({"worker_id":WORKER,"lease_epoch":1,"verdict":"AC"});
        if let Some(matches) = matches {
            result["judge_message_matches"] = matches;
        }
        let response = app
            .clone()
            .oneshot(
                Request::post(format!("/api/judging/tasks/{task}/result"))
                    .header("content-type", "application/json")
                    .extension(AuthContext {
                        user_id: Some(WORKER_USER),
                        roles: vec![Role::Judgehost],
                    })
                    .body(Body::from(result.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        assert_eq!(
            status,
            StatusCode::NO_CONTENT,
            "{:?}",
            to_bytes(response.into_body(), 65536).await.unwrap()
        );
    }

    let read_results = || {
        app.clone().oneshot(
            Request::get(format!(
                "/api/judging/problems/{PROBLEM}/versions/{VERSION}/references"
            ))
            .extension(AuthContext {
                user_id: Some(ACTOR),
                roles: vec![Role::Jury],
            })
            .body(Body::empty())
            .unwrap(),
        )
    };
    let response = read_results().await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = to_bytes(response.into_body(), 65536).await.unwrap();
    let rows: Value = serde_json::from_slice(&bytes).unwrap();
    let result = &rows[0];
    assert_eq!(result["actual_verdict"], "AC");
    assert_eq!(result["disposition"], "mismatch");
    let checks = result["message_expectations"].as_array().unwrap();
    assert_eq!(
        checks
            .iter()
            .map(|x| x["disposition"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [
            "match",
            "match",
            "unavailable",
            "unavailable",
            "match",
            "mismatch"
        ]
    );
    assert!(checks
        .iter()
        .all(|check| check.get("needle").is_none() && check.get("testcase_ids").is_none()));
}
