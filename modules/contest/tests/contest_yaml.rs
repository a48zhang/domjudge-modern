use axum::{
    body::{to_bytes, Body, Bytes},
    http::{Request, StatusCode},
    Extension, Router,
};
use identity::{AuthContext, Role};
use serde_json::Value;
use sqlx::PgPool;
use std::io::{Cursor, Write};
use tower::ServiceExt;

async fn send(app: &Router, request: Request<Body>, expected: StatusCode) -> Bytes {
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 128 * 1024).await.unwrap();
    assert_eq!(status, expected, "{}", String::from_utf8_lossy(&bytes));
    bytes
}

async fn import(app: &Router, yaml: String) -> Value {
    let bytes = send(
        app,
        Request::post("/api/contests/contest.yaml")
            .header("content-type", "application/yaml")
            .body(Body::from(yaml))
            .unwrap(),
        StatusCode::CREATED,
    )
    .await;
    serde_json::from_slice(&bytes).unwrap()
}

async fn round_trip(app: &Router, fixture: &str, copy_id: &str) -> (Value, serde_yaml::Value) {
    let before = import(app, fixture.into()).await;
    let raw = send(
        app,
        Request::get(format!(
            "/api/contests/{}/contest.yaml",
            before["id"].as_str().unwrap()
        ))
        .body(Body::empty())
        .unwrap(),
        StatusCode::OK,
    )
    .await;
    let mut exported: serde_yaml::Value = serde_yaml::from_slice(&raw).unwrap();
    exported["id"] = copy_id.into();
    let after = import(app, serde_yaml::to_string(&exported).unwrap()).await;
    assert_config_eq(&before, &after);
    assert_archive_round_trip(app, fixture, &before, copy_id).await;
    (before, exported)
}

fn assert_config_eq(before: &Value, after: &Value) {
    for field in [
        "name",
        "start_time",
        "start_time_enabled",
        "submission_enabled",
        "freeze_time",
        "end_time",
        "unfreeze_time",
        "penalty_time",
        "scoring_mode",
        "public",
        "removed_intervals",
        "lifecycle",
    ] {
        assert_eq!(after[field], before[field], "{field}");
    }
}

async fn assert_archive_round_trip(app: &Router, fixture: &str, original: &Value, copy_id: &str) {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    zip.start_file("contest.yaml", zip::write::SimpleFileOptions::default())
        .unwrap();
    zip.write_all(fixture.as_bytes()).unwrap();
    let zip = zip.finish().unwrap().into_inner();
    let setup_id = import_archive(app, &format!("{copy_id}-setup"), zip.into()).await;
    let setup = contest(app, &setup_id).await;
    assert_config_eq(original, &setup);
    let exported = send(
        app,
        Request::get(format!("/api/contests/{setup_id}/archive"))
            .body(Body::empty())
            .unwrap(),
        StatusCode::OK,
    )
    .await;
    let reimport_id = import_archive(app, &format!("{copy_id}-zip"), exported).await;
    assert_config_eq(original, &contest(app, &reimport_id).await);
}

async fn import_archive(app: &Router, external_id: &str, zip: Bytes) -> String {
    let reply = send(
        app,
        Request::post(format!("/api/contests/archive?external_id={external_id}"))
            .header("content-type", "application/zip")
            .body(Body::from(zip))
            .unwrap(),
        StatusCode::CREATED,
    )
    .await;
    let body: Value = serde_json::from_slice(&reply).unwrap();
    body["contest_id"].as_str().unwrap().into()
}

async fn contest(app: &Router, id: &str) -> Value {
    let reply = send(
        app,
        Request::get(format!("/api/contests/{id}"))
            .body(Body::empty())
            .unwrap(),
        StatusCode::OK,
    )
    .await;
    serde_json::from_slice(&reply).unwrap()
}

#[tokio::test]
#[ignore = "requires an empty migrated scratch PostgreSQL database"]
async fn contest_yaml_retains_local_schedule_and_canonical_fields() {
    let db = PgPool::connect(&std::env::var("DJ_CONTEST_TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let app = contest::router(db).layer(Extension(AuthContext {
        user_id: Some(uuid::Uuid::now_v7()),
        roles: vec![Role::Jury],
    }));
    let (paused, exported) = round_trip(
        &app,
        r#"
id: yaml-paused
name: Paused scoring contest
start_time: null
duration: '5:00:00.125'
scoreboard_freeze_duration: '1:00:00.025'
scoreboard_thaw_time: 2026-12-06T08:30:00+01
scoreboard_type: score
penalty_time: 17
public: false
x-domjudge:
  submission_enabled: false
  pending_start_time: 2026-12-06T02:00:00Z
  removed_intervals:
    - start: 2026-12-06T03:01:00Z
      end: 2026-12-06T03:06:00Z
"#,
        "yaml-paused-copy",
    )
    .await;
    assert_eq!(paused["start_time"], "2026-12-06T02:00:00+00:00");
    assert_eq!(paused["start_time_enabled"], false);
    assert_eq!(paused["submission_enabled"], false);
    assert_eq!(
        exported["x-domjudge"]["submission_enabled"].as_bool(),
        Some(false)
    );
    assert_eq!(paused["end_time"], "2026-12-06T07:00:00.125+00:00");
    assert_eq!(paused["freeze_time"], "2026-12-06T06:00:00.1+00:00");
    assert_eq!(paused["unfreeze_time"], "2026-12-06T07:30:00+00:00");
    assert_eq!(paused["scoring_mode"], "ioi");
    assert_eq!(paused["public"], false);
    assert_eq!(paused["removed_intervals"].as_array().unwrap().len(), 1);
    assert!(exported["start_time"].is_null());
    assert_eq!(exported["scoreboard_type"].as_str(), Some("score"));
    assert_eq!(exported["public"].as_bool(), Some(false));

    let (pending, exported) = round_trip(
        &app,
        r#"
id: yaml-pending
name: Pending schedule
public: true
x-domjudge:
  freeze_time: 2026-12-06T06:00:00Z
"#,
        "yaml-pending-copy",
    )
    .await;
    assert!(pending["start_time"].is_null());
    assert!(pending["end_time"].is_null());
    assert_eq!(pending["freeze_time"], "2026-12-06T06:00:00+00:00");
    assert_eq!(pending["start_time_enabled"], false);
    assert_eq!(pending["submission_enabled"], true);
    assert_eq!(pending["public"], true);
    assert!(exported.get("duration").is_none());
}
