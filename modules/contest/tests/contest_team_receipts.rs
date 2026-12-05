use axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
    Extension, Router,
};
use chrono::{TimeDelta, Utc};
use identity::{AuthContext, Role};
use serde_json::{json, Value};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

async fn call(app: &Router, method: &str, path: &str, body: Value, code: StatusCode) -> Value {
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let resp = app.clone().oneshot(request).await.unwrap();
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 128 * 1024).await.unwrap();
    assert_eq!(status, code, "{}", String::from_utf8_lossy(&bytes));
    serde_json::from_slice(&bytes).unwrap()
}

async fn listed(app: &Router, id: &str) -> Value {
    call(app, "GET", "/api/contests", Value::Null, StatusCode::OK)
        .await
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == id)
        .unwrap()
        .clone()
}

#[tokio::test]
#[ignore = "requires a scratch PostgreSQL URL with workspace migrations applied"]
async fn catalog_shares_the_post_deadline_receipt_policy_and_operator_can_pause_it() {
    let db = PgPool::connect(&std::env::var("DJ_CONTEST_TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let app = contest::router(db.clone()).layer(Extension(AuthContext {
        user_id: Some(Uuid::now_v7()),
        roles: vec![Role::Jury],
    }));
    let now = Utc::now();
    let mut config = json!({
        "external_id": format!("receipt-{}", Uuid::now_v7()),
        "name": "Team receipt",
        "start_time_enabled": true,
        "start_time": now - TimeDelta::hours(2),
        "end_time": now - TimeDelta::hours(1),
    });
    let created = call(
        &app,
        "POST",
        "/api/contests",
        config.clone(),
        StatusCode::CREATED,
    )
    .await;
    assert_eq!(created["submission_enabled"], true);
    let id = created["id"].as_str().unwrap();
    let path = format!("/api/contests/{id}");
    assert_eq!(listed(&app, id).await["allow_submit"], false);
    call(
        &app,
        "POST",
        &format!("{path}/lifecycle"),
        json!({"action": "activate"}),
        StatusCode::OK,
    )
    .await;
    assert_eq!(listed(&app, id).await["allow_submit"], true);

    config["submission_enabled"] = false.into();
    let edited = call(&app, "PUT", &path, config.clone(), StatusCode::OK).await;
    assert_eq!(edited["submission_enabled"], false);
    assert_eq!(listed(&app, id).await["allow_submit"], false);
    config.as_object_mut().unwrap().remove("submission_enabled");
    assert_eq!(
        call(&app, "PUT", &path, config, StatusCode::OK).await["submission_enabled"],
        false
    );
    assert_eq!(
        call(&app, "GET", &path, Value::Null, StatusCode::OK).await["submission_enabled"],
        false
    );

    let id = Uuid::parse_str(id).unwrap();
    sqlx::query("DELETE FROM events WHERE contest_id=$1")
        .bind(id)
        .execute(&db)
        .await
        .unwrap();
    sqlx::query("DELETE FROM contests WHERE id=$1")
        .bind(id)
        .execute(&db)
        .await
        .unwrap();
}
