use axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
    Extension, Router,
};
use identity::{AuthContext, Role};
use serde_json::{json, Value};
use sqlx::PgPool;
use std::time::Duration;
use tower::ServiceExt;
use uuid::Uuid;

async fn get(app: &Router, path: &str) -> axum::response::Response {
    app.clone()
        .oneshot(Request::get(path).body(Body::empty()).unwrap())
        .await
        .unwrap()
}

async fn read_closed(response: axum::response::Response) -> Vec<Value> {
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "application/x-ndjson");
    let bytes = tokio::time::timeout(
        Duration::from_secs(5),
        to_bytes(response.into_body(), 64 * 1024),
    )
    .await
    .expect("feed stayed open after end_of_updates")
    .unwrap();
    bytes
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_slice(line).unwrap())
        .collect()
}

#[tokio::test]
#[ignore = "requires a scratch PostgreSQL URL with workspace migrations applied"]
async fn terminal_state_is_last_on_connected_fresh_and_resumed_feeds() {
    let db = PgPool::connect(&std::env::var("DJ_CONTEST_TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let contest = Uuid::now_v7();
    let seed = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO contests
            (id,external_id,name,lifecycle,public,start_time_enabled,start_time,end_time,ended_at)
         VALUES($1,$2,'Finalized CCS fixture','inactive',true,true,
                now()-interval '2 hours',now()-interval '1 hour',now()-interval '1 hour')",
    )
    .bind(contest)
    .bind(contest.to_string())
    .execute(&db)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO events(id,contest_id,entity_type,entity_id,op,payload)
         VALUES($1,$2,'contests',$2,'create','{}')",
    )
    .bind(seed)
    .bind(contest)
    .execute(&db)
    .await
    .unwrap();

    let app = contest::router(db.clone()).layer(Extension(AuthContext {
        user_id: Some(Uuid::now_v7()),
        roles: vec![Role::Jury],
    }));
    let path = format!("/api/ccs/contests/{contest}/event-feed");
    let resume = |token| format!("{path}?since_token={token}");
    // Connect before finalization so this feed observes the terminal event via tailing.
    let connected = get(&app, &resume(seed)).await;
    let reply = app
        .clone()
        .oneshot(
            Request::post(format!("/api/contests/{contest}/lifecycle"))
                .header("content-type", "application/json")
                .body(Body::from(json!({"action": "finalize"}).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(reply.status(), StatusCode::OK);
    let original = read_closed(connected).await;
    let terminal = original.last().unwrap();
    assert_eq!(terminal["type"], "state");
    assert_eq!(terminal.get("id"), Some(&Value::Null));
    assert!(!terminal["data"]["end_of_updates"].is_null());
    let cursor = Uuid::parse_str(terminal["token"].as_str().unwrap()).unwrap();
    assert_eq!(cursor.get_version_num(), 7);

    // The operator may still adjust metadata. It cannot append to a terminal stream.
    let later = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO events(id,contest_id,entity_type,entity_id,op,payload)
         VALUES($1,$2,'contests',$2,'update','{}')",
    )
    .bind(later)
    .bind(contest)
    .execute(&db)
    .await
    .unwrap();
    let replay = read_closed(get(&app, &resume(seed)).await).await;
    assert_eq!(&replay, &original);
    for token in [cursor, later] {
        assert!(read_closed(get(&app, &resume(token)).await)
            .await
            .is_empty());
    }

    let fresh = read_closed(get(&app, &path).await).await;
    assert!(fresh.iter().any(|e| e["type"] == "judgement-types"));
    assert_eq!(fresh.iter().filter(|e| e["type"] == "state").count(), 1);
    assert_eq!(fresh.last(), Some(terminal));

    sqlx::query("DELETE FROM events WHERE contest_id=$1")
        .bind(contest)
        .execute(&db)
        .await
        .unwrap();
    sqlx::query("DELETE FROM contests WHERE id=$1")
        .bind(contest)
        .execute(&db)
        .await
        .unwrap();
}
