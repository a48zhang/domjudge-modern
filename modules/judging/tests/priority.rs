use axum::{
    body::Body,
    http::{Request, StatusCode},
    Router,
};
use identity::{AuthContext, Role};
use serde_json::{json, Value};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::{uuid, Uuid};

const WORKER: Uuid = uuid!("20000000-0000-7000-8000-000000000001");
const WORKER_USER: Uuid = uuid!("10000000-0000-7000-8000-000000000001");
const ADMIN: Uuid = uuid!("10000000-0000-7000-8000-000000000003");

async fn set_priority(app: &Router, job: u128, level: &str, role: Role) -> StatusCode {
    app.clone()
        .oneshot(
            Request::patch(format!(
                "/api/judging/jobs/{}/priority",
                Uuid::from_u128(job)
            ))
            .header("content-type", "application/json")
            .extension(AuthContext {
                user_id: Some(ADMIN),
                roles: vec![role],
            })
            .body(Body::from(json!({"priority": level}).to_string()))
            .unwrap(),
        )
        .await
        .unwrap()
        .status()
}

#[tokio::test]
#[ignore = "requires a fresh migrated disposable PostgreSQL database via DJ_JUDGING_TEST_URL"]
async fn admin_priority_updates_the_job_and_future_dispatch_without_touching_leases() {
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
    sqlx::raw_sql(r#"
        INSERT INTO submissions(id, problem_id, problem_version_id, language_id, user_id, files_manifest)
        SELECT lpad(to_hex(n+100),32,'0')::uuid, v.problem_id, v.id, l.id,
          '10000000-0000-7000-8000-000000000003','[]'
        FROM generate_series(1,6) n CROSS JOIN problem_versions v CROSS JOIN languages l;
        INSERT INTO judgings(id, submission_id, status, priority)
        SELECT lpad(to_hex(n),32,'0')::uuid, lpad(to_hex(n+100),32,'0')::uuid,
          CASE WHEN n=4 THEN 'done' WHEN n=6 THEN 'running' ELSE 'pending' END, 0
        FROM generate_series(1,6) n;
        INSERT INTO judge_tasks(id, judging_id, kind, payload, status)
        SELECT lpad(to_hex(n+300),32,'0')::uuid, lpad(to_hex(n),32,'0')::uuid,
          'compile','{}', CASE WHEN n=4 THEN 'done' WHEN n=5 OR n=6 THEN 'running' ELSE 'pending' END
        FROM generate_series(1,6) n;
        INSERT INTO judge_tasks(id,judging_id,kind,testcase_id,ordinal,payload,status)
          VALUES(lpad(to_hex(407),32,'0')::uuid,lpad(to_hex(6),32,'0')::uuid,'testcase','blocked',1,'{}','blocked');
        UPDATE judge_tasks SET worker_id='20000000-0000-7000-8000-000000000002',
           lease_epoch=3, lease_until=clock_timestamp()+interval '180 seconds'
           WHERE status='running';
    "#).execute(&db).await.unwrap();

    let app = domjudge_judging::router(db.clone());
    assert_eq!(
        set_priority(&app, 3, "high", Role::Jury).await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        set_priority(&app, 4, "high", Role::Admin).await,
        StatusCode::NOT_FOUND
    ); // finished
    assert_eq!(
        set_priority(&app, 5, "high", Role::Admin).await,
        StatusCode::NOT_FOUND
    ); // only active lease
    let snapshot = || {
        sqlx::query_scalar::<_, Value>(
            "SELECT jsonb_agg(to_jsonb(q) ORDER BY q.id) FROM judge_tasks q",
        )
        .fetch_one(&db)
    };
    let before = snapshot().await.unwrap();
    assert_eq!(
        set_priority(&app, 1, "low", Role::Admin).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        set_priority(&app, 2, "high", Role::Admin).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        set_priority(&app, 2, "default", Role::Admin).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        set_priority(&app, 3, "high", Role::Admin).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        set_priority(&app, 6, "high", Role::Admin).await,
        StatusCode::NO_CONTENT
    ); // blocked work remains
    assert_eq!(snapshot().await.unwrap(), before);
    let priorities: Vec<i32> = sqlx::query_scalar("SELECT priority FROM judgings ORDER BY id")
        .fetch_all(&db)
        .await
        .unwrap();
    assert_eq!(priorities, [-10, 0, 10, 0, 0, 10]);

    sqlx::query("UPDATE judgehosts SET parallel_slots=3 WHERE id=$1")
        .bind(WORKER)
        .execute(&db)
        .await
        .unwrap();
    for expected in [3, 2, 1] {
        let next: Uuid = sqlx::query_scalar("SELECT judging_id FROM claim_judge_task($1,$2)")
            .bind(WORKER)
            .bind(WORKER_USER)
            .fetch_one(&db)
            .await
            .unwrap();
        assert_eq!(next, Uuid::from_u128(expected));
    }
    sqlx::query("UPDATE judge_tasks SET lease_until=clock_timestamp()-interval '1 second' WHERE judging_id=$1")
        .bind(Uuid::from_u128(5)).execute(&db).await.unwrap();
    assert_eq!(
        set_priority(&app, 5, "high", Role::Admin).await,
        StatusCode::NO_CONTENT
    );
}
