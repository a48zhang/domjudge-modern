use axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
    Router,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use sqlx::{postgres::PgPoolOptions, Executor};
use tower::ServiceExt;

const ADMIN: &str = "resolve-admin-only-12345678901234567890";
const VIEWER: &str = "resolve-viewer-only-12345678901234567890";
const ANALYST: &str = "resolve-analyst-only-12345678901234567890";
const PUBLIC_HOOK: &str = "resolve-public-hook-12345678901234567890";
const RESTRICTED_HOOK: &str = "resolve-private-hook-12345678901234567890";

fn basic(username: &str, key: &str) -> String {
    format!("Basic {}", STANDARD.encode(format!("{username}:{key}")))
}

async fn request(
    app: &Router,
    method: &str,
    uri: &str,
    authorization: Option<(&str, &str)>,
    data: Option<Value>,
) -> (StatusCode, String) {
    let mut req = Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json")
        .header("accept", "application/json");
    if let Some((name, value)) = authorization {
        req = req.header(name, value);
    }
    let resp = app
        .clone()
        .oneshot(
            req.body(data.map_or_else(Body::empty, |b| Body::from(b.to_string())))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = resp.status();
    let output = to_bytes(resp.into_body(), 1_048_576).await.unwrap();
    (status, String::from_utf8(output.to_vec()).unwrap())
}

#[tokio::test]
#[ignore = "requires its own empty PostgreSQL database via CDS_NATIVE_RESOLVER_TEST_DATABASE_URL"]
async fn native_put_is_a_private_singleton_and_replays_to_resolver_viewer() {
    let db = PgPoolOptions::new()
        .connect(&std::env::var("CDS_NATIVE_RESOLVER_TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    db.execute(sqlx::raw_sql(include_str!(
        "../../../migrations/0005_cds.sql"
    )))
    .await
    .unwrap();
    let cds = cds::Cds::new(db, ADMIN, PUBLIC_HOOK)
        .unwrap()
        .with_restricted_webhook(RESTRICTED_HOOK)
        .unwrap()
        .with_presentation(VIEWER)
        .with_analyst(ANALYST);
    let app = cds::router(cds);
    let admin = basic("control", ADMIN);
    let viewer = basic("screen", VIEWER);
    let analyst = basic("analyst", ANALYST);
    let admin = Some(("authorization", admin.as_str()));
    let viewer = Some(("authorization", viewer.as_str()));
    let analyst = Some(("authorization", analyst.as_str()));
    let route = "/api/contests/native-fixture";
    let path = format!("{route}/resolve-info");
    let first = json!({
        "clicks":1006,"speed_factor":2.5,"scroll_speed_factor":1.25,"animation_pause":"true",
        "single_step_row":4,"row_offset":2,
        "predetermined_steps":[{"team_label":"42","problem_label":"A"}]
    });
    assert_eq!(
        request(&app, "PUT", &path, admin, Some(first.clone()))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    let restricted = json!({"contest_id":"native-fixture","notifications":[
        {"type":"contests","id":"native-fixture","data":{"id":"native-fixture","name":"Native"}},
        {"type":"teams","id":"42","data":{"id":"42","name":"Team","webcam":[{"href":"https://private.invalid/camera"}]}},
        {"type":"clarifications","id":"secret","data":{"id":"secret","text":"private clarification"}},
        {"type":"judgements","id":"after-freeze","data":{"id":"after-freeze","submission_id":"s1","judgement_type_id":"AC","private_output":"hidden"}},
        {"type":"submissions","id":"s1","data":{"id":"s1","team_id":"42","files":[{"href":"https://private.invalid/code.zip"}]}}
    ]});
    let (status, body) = request(
        &app,
        "POST",
        "/api/cds/webhooks/restricted",
        Some(("webhook-token", RESTRICTED_HOOK)),
        Some(restricted),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let probe = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(route)
                .header("authorization", viewer.unwrap().1)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(probe.status(), StatusCode::OK);
    assert_eq!(probe.headers()["icpc-tools"], "CDS");
    assert_eq!(
        request(&app, "GET", route, viewer, None).await.0,
        StatusCode::OK
    );
    assert_eq!(
        request(&app, "GET", route, None, None).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        request(&app, "PUT", &path, None, Some(first.clone()))
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        request(&app, "PUT", &path, viewer, Some(first.clone()))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        request(&app, "PUT", &path, analyst, Some(first.clone()))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    let (status, body) = request(&app, "PUT", &path, admin, Some(first.clone())).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(serde_json::from_str::<Value>(&body).unwrap(), first);
    let (status, body) = request(&app, "GET", &path, viewer, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(serde_json::from_str::<Value>(&body).unwrap(), first);
    assert_eq!(
        request(&app, "GET", &path, None, None).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        request(&app, "GET", &path, analyst, None).await.0,
        StatusCode::NOT_FOUND
    );
    let feed = format!("{route}/event-feed?once=true");
    let (_, public) = request(&app, "GET", &feed, None, None).await;
    assert!(public.is_empty());
    let (status, body) = request(&app, "GET", &feed, viewer, None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("after-freeze"));
    let contest_notice = body
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|row| row["type"] == "contest")
        .unwrap();
    assert_eq!(contest_notice["id"], "native-fixture");
    assert_eq!(contest_notice["data"]["id"], "native-fixture");
    assert!(contest_notice["token"]
        .as_str()
        .unwrap()
        .parse::<uuid::Uuid>()
        .is_ok());
    assert!(!body.contains("\"type\":\"contests\""));
    for hidden in [
        "webcam",
        "private.invalid",
        "clarifications",
        "private_output",
    ] {
        assert!(!body.contains(hidden), "{hidden}: {body}");
    }
    let update = body
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|event| event["type"] == "resolve-info")
        .unwrap();
    assert_eq!(update["data"], first);
    assert!(update.get("id").is_none());
    let token = update["token"].as_str().unwrap();
    let (status, body) = request(
        &app,
        "PUT",
        &path,
        admin,
        Some(json!({"clicks":7,"animation_pause":false})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap(),
        json!({"clicks":7})
    );
    let (status, body) = request(
        &app,
        "GET",
        &format!("{feed}&since_token={token}"),
        viewer,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body.lines().count(), 1);
    let update: Value = serde_json::from_str(body.lines().next().unwrap()).unwrap();
    assert_eq!(update["type"], "resolve-info");
    assert_eq!(update["data"], json!({"clicks":7}));
    let (_, body) = request(&app, "GET", &feed, analyst, None).await;
    assert!(!body.contains("resolve-info"));
}
