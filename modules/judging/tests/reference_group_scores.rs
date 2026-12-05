use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use identity::{AuthContext, Role};
use object_store::{ObjectStore, memory::InMemory, path::Path};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;
use tower::ServiceExt;
use uuid::{Uuid, uuid};

const ACTOR: Uuid = uuid!("10000000-0000-7000-8000-000000000003");
const WORKER_USER: Uuid = uuid!("10000000-0000-7000-8000-000000000001");
const WORKER: Uuid = uuid!("20000000-0000-7000-8000-000000000001");
const PROBLEM: Uuid = uuid!("30000000-0000-7000-8000-000000000001");
const VERSION: Uuid = uuid!("30000000-0000-7000-8000-000000000002");

async fn finish(db: &PgPool, judging: Uuid, testcase: Option<&str>, result: Value) {
    // Grant the known fixture task its own short live lease; exercise actual
    // completion/scoring without changing queue order for fixture references.
    let task: Uuid = sqlx::query_scalar("UPDATE judge_tasks SET status='running',worker_id=$3,lease_until=clock_timestamp()+interval '60 seconds',lease_epoch=1 WHERE judging_id=$1 AND testcase_id IS NOT DISTINCT FROM $2::text AND status='pending' RETURNING id")
        .bind(judging).bind(testcase).bind(WORKER).fetch_one(db).await.unwrap();
    let outcome: String = sqlx::query_scalar("SELECT complete_judge_task($1,$2,$3,1,$4,$5,$6)")
        .bind(task)
        .bind(WORKER)
        .bind(WORKER_USER)
        .bind(result)
        .bind(Uuid::now_v7())
        .bind(Uuid::now_v7())
        .fetch_one(db)
        .await
        .unwrap();
    assert_eq!(outcome, "accepted");
}

#[tokio::test]
#[ignore = "requires a fresh migrated disposable PostgreSQL database via DJ_JUDGING_TEST_URL"]
async fn subgroup_bounds_use_authoritative_effective_aggregation() {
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
    let testcase_paths = [
        "data/secret/easy/01",
        "data/secret/hard/01",
        "data/secret/bonus/01",
    ];
    let testcases: Vec<_> = testcase_paths.iter().map(|path| json!({
        "id":path,"group":path.rsplit_once('/').unwrap().0,"input":{"sha256":"input"},"answer":{"sha256":"answer"}
    })).collect();
    sqlx::query("UPDATE problem_versions SET testcases=$1")
        .bind(json!(testcases))
        .execute(&db)
        .await
        .unwrap();
    let store = Arc::new(InMemory::new());
    let score_path = "submissions/score/groups.cpp";
    let unscored_path = "submissions/score/unscored.cpp";
    let group_expectations = json!([
        {"scope":"secret/easy","groups":["data/secret/easy"],"expected_score":{"min":0.5,"max":1.5}},
        {"scope":"secret/hard","groups":["data/secret/hard"],"expected_score":{"min":7,"max":7}},
        {"scope":"secret/bonus","groups":["data/secret/bonus"],"expected_score":{"min":0,"max":0}},
        {"scope":"secret","groups":["data/secret"],"expected_score":{"min":8.5,"max":8.5}},
        {"scope":"secret/eas*","groups":["data/secret/easy"],"expected_score":{"min":1.5000001,"max":1.5000001}},
        {"scope":"sample","groups":[],"expected_score":{"min":0,"max":0}}
    ]);
    let manifest = json!({
        "scoring":true,
        "testcases":testcases,
        "groups":{
            "data/secret":{"max_score":12},
            "data/secret/easy":{"max_score":3,"score_aggregation":"sum","score_mode":"relative"},
            "data/secret/hard":{"max_score":7,"score_aggregation":"pass-fail"},
            "data/secret/bonus":{"max_score":2,"score_aggregation":"sum","score_mode":"relative"}
        },
        "reference_submissions":[
            {"path":score_path,"files":[{"path":score_path,"sha256":"a".repeat(64)}],"expected_verdicts":[],"group_score_expectations":group_expectations},
            {"path":unscored_path,"files":[{"path":unscored_path,"sha256":"b".repeat(64)}],"expected_verdicts":[],"group_score_expectations":[group_expectations[0]]}
        ]
    });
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
        2
    );
    let scored: Uuid =
        sqlx::query_scalar("SELECT active_judging_id FROM submissions WHERE reference_path=$1")
            .bind(score_path)
            .fetch_one(&db)
            .await
            .unwrap();
    let unscored: Uuid =
        sqlx::query_scalar("SELECT active_judging_id FROM submissions WHERE reference_path=$1")
            .bind(unscored_path)
            .fetch_one(&db)
            .await
            .unwrap();
    finish(&db, scored, None, json!({"verdict":"AC"})).await;
    finish(
        &db,
        scored,
        Some(testcase_paths[0]),
        json!({"verdict":"AC","score_multiplier":0.5}),
    )
    .await;
    finish(
        &db,
        scored,
        Some(testcase_paths[1]),
        json!({"verdict":"AC"}),
    )
    .await;
    finish(
        &db,
        scored,
        Some(testcase_paths[2]),
        json!({"verdict":"AC","score_multiplier":0.0}),
    )
    .await;
    finish(&db, unscored, None, json!({"verdict":"CE"})).await;

    let staged = Uuid::now_v7();
    sqlx::query(
        r#"
        WITH alt AS (
          INSERT INTO judgings(id,submission_id,status,verdict,score,score_config)
          SELECT $1,submission_id,'done','AC',10,score_config FROM judgings WHERE id=$2 RETURNING id
        )
        INSERT INTO judge_tasks(id,judging_id,kind,testcase_id,status,payload,result)
        SELECT $3,id,'testcase','data/secret/easy/01','done',
            '{"group":"data/secret/easy"}','{"verdict":"AC","score_multiplier":1}' FROM alt"#,
    )
    .bind(staged)
    .bind(scored)
    .bind(Uuid::now_v7())
    .execute(&db)
    .await
    .unwrap();
    let alternate_easy: f64 = sqlx::query_scalar(
        "SELECT scoring_group_value(id,'data/secret/easy',score_config) FROM judgings WHERE id=$1",
    )
    .bind(staged)
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(alternate_easy, 3.0);

    let app = domjudge_judging::router_with_store(db, store);
    let response = app
        .oneshot(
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
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap();
    assert_eq!(body[0]["actual_score"], json!(8.5));
    assert_eq!(body[0]["disposition"], "mismatch");
    for (index, (actual, disposition)) in [
        (Some(1.5), "match"),
        (Some(7.0), "match"),
        (Some(0.0), "match"),
        (Some(8.5), "match"),
        (Some(1.5), "mismatch"),
        (None, "unavailable"),
    ]
    .into_iter()
    .enumerate()
    {
        let row = &body[0]["group_score_expectations"][index];
        assert_eq!(row["actual_score"], json!(actual));
        assert_eq!(row["disposition"], disposition);
    }
    assert!(body[0]["group_score_expectations"][5]["group"].is_null());
    assert_eq!(body[1]["actual_verdict"], "CE");
    assert!(body[1]["actual_score"].is_null());
    assert!(body[1]["group_score_expectations"][0]["actual_score"].is_null());
    assert_eq!(body[1]["disposition"], "unavailable");
}
