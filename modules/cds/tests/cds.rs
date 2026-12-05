use axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
    Router,
};
use serde_json::{json, Value};
use sqlx::{postgres::PgPoolOptions, Executor};
use tower::ServiceExt;

const ADMIN: &str = "test-only-admin-012345678901234567890";
const WEBHOOK: &str = "test-only-webhook-012345678901234567890";
const RESTRICTED_WEBHOOK: &str = "test-restricted-webhook-012345678901234567890";
const COACH: &str = "test-only-coach-012345678901234567890";
const ANALYST: &str = "test-only-analyst-012345678901234567890";

async fn send(
    app: &Router,
    method: &str,
    path: &str,
    header: Option<(&str, &str)>,
    body: Value,
) -> (StatusCode, String) {
    let mut req = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json");
    if let Some((name, value)) = header {
        req = req.header(name, value);
    }
    let mut response = app
        .clone()
        .oneshot(req.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let content = to_bytes(std::mem::take(response.body_mut()), 1024 * 1024)
        .await
        .unwrap();
    (status, String::from_utf8(content.to_vec()).unwrap())
}

#[tokio::test]
#[ignore = "requires an empty isolated PostgreSQL database via CDS_TEST_DATABASE_URL"]
async fn webhook_projection_resume_role_views_and_presentation_ack() {
    let pool = PgPoolOptions::new()
        .connect(&std::env::var("CDS_TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    pool.execute(sqlx::raw_sql(include_str!(
        "../../../migrations/0005_cds.sql"
    )))
    .await
    .unwrap();
    let cds = cds::Cds::new(pool, ADMIN, WEBHOOK)
        .unwrap()
        .with_restricted_webhook(RESTRICTED_WEBHOOK)
        .unwrap()
        .with_coach("main".into(), "C".into(), COACH)
        .with_analyst(ANALYST)
        .with_reactions();
    let app = cds::router(cds.clone());
    let webhook = Some(("webhook-token", WEBHOOK));
    let restricted_auth = format!("Bearer {ANALYST}");
    let restricted_hook = Some(("webhook-token", RESTRICTED_WEBHOOK));
    let admin_auth = format!("Bearer {ADMIN}");
    let publish = |frames: Vec<Value>| json!({"contest_id":"main","notifications":frames});
    let team = |token: &str, id: &str, name: &str| json!({"token":token,"type":"teams","id":id,"data":{"id":id,"name":name}});
    let route = "/api/contests/main";
    assert_eq!(
        send(
            &app,
            "POST",
            "/api/cds/webhooks/public",
            None,
            publish(vec![team("e1", "A", "A")])
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        send(
            &app,
            "POST",
            "/api/cds/webhooks/public",
            webhook,
            publish(vec![team("e1", "A", "A")])
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        send(
            &app,
            "POST",
            "/api/cds/webhooks/public",
            webhook,
            publish(vec![
                team("e1", "A", "Stale duplicate"),
                team("e2", "B", "B")
            ])
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    let (status, full) = send(
        &app,
        "GET",
        &format!("{route}/event-feed?once=true"),
        None,
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let first: Value = serde_json::from_str(full.lines().next().unwrap()).unwrap();
    let token = first["token"].as_str().unwrap();
    assert_eq!(token.parse::<uuid::Uuid>().unwrap().get_version_num(), 7);
    let (status, payload) = send(
        &app,
        "GET",
        &format!("{route}/event-feed?once=true&since_token={token}"),
        None,
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(payload.lines().count(), 1);
    assert_eq!(
        serde_json::from_str::<Value>(payload.lines().next().unwrap()).unwrap()["id"],
        "B"
    );
    let event = json!({"token":"e3","type":"teams","id":null,"data":[{"id":"C","name":"C"}]});
    assert_eq!(
        send(
            &app,
            "POST",
            "/api/cds/webhooks/public",
            webhook,
            publish(vec![event])
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    let (status, payload) = send(&app, "GET", &format!("{route}/teams"), None, Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        serde_json::from_str::<Value>(&payload).unwrap(),
        json!([{"id":"C","name":"C"}])
    );
    let event = json!({"token":"x1","type":"clarifications","id":"private","data":{"id":"private","text":"jury"}});
    assert_eq!(
        send(
            &app,
            "POST",
            "/api/cds/webhooks/restricted",
            restricted_hook,
            publish(vec![event])
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        send(
            &app,
            "GET",
            &format!("{route}/clarifications"),
            None,
            Value::Null
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        send(
            &app,
            "GET",
            &format!("{route}/clarifications"),
            Some(("authorization", &restricted_auth)),
            Value::Null
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    let (status, payload) = send(
        &app,
        "GET",
        &format!("{route}/clarifications"),
        Some(("authorization", &admin_auth)),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(payload.contains("jury"));
    let up_public = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let up_public_handler = up_public.clone();
    let upstream = Router::new()
        .route("/upstream/main",axum::routing::get(move |headers:axum::http::HeaderMap| {
            let open = up_public_handler.clone();
            async move {
                use axum::response::IntoResponse;
                assert!(!headers.contains_key("authorization"));
                if !open.load(std::sync::atomic::Ordering::SeqCst) { return StatusCode::NOT_FOUND.into_response(); }
                axum::Json(json!({"id":"main","name":"Synthetic contest"})).into_response()
            }
        }))
        .route("/upstream/main/state",axum::routing::get(|| async { axum::Json(json!({"started":"2026-01-01T12:00:00Z"})) }))
        .route("/upstream/main/{kind}",axum::routing::get(|axum::extract::Path(kind):axum::extract::Path<String>, headers:axum::http::HeaderMap| async move {
            assert!(!headers.contains_key("authorization"));
            assert!(!matches!(kind.as_str(),"persons"|"accounts"|"clarifications"));
            axum::Json(match kind.as_str() {
                "teams" => json!([{"id":"C","name":"C","group_ids":["g"]},{"id":"D","name":"D","group_ids":["g"]}]),
                "groups" => json!([{"id":"g","name":"group"}]),
                "submissions" => json!([{"id":"public-sub","team_id":"C"}]),
                _ => json!([]),
            })
        }))
        .route("/upstream/main/access",axum::routing::get(|| async { axum::Json(json!({"capabilities":[],"endpoints":[{"type":"teams","properties":["id","name","group_ids"]}]})) }))
        .route("/upstream/main/scoreboard",axum::routing::get(|headers: axum::http::HeaderMap| async move {
            use axum::response::IntoResponse;
            if headers.get("if-none-match").and_then(|h|h.to_str().ok())==Some("\"fixture-board\"") {
                StatusCode::NOT_MODIFIED.into_response()
            } else {
                ([("etag","\"fixture-board\"")],axum::Json(json!({
                    "rows":[{"team_id":"O","rank":1},{"team_id":"C","rank":2},{"team_id":"D","rank":2}]
                }))).into_response()
            }
        }))
        .route("/upstream/main/event-feed",axum::routing::get(|axum::extract::Query(args):axum::extract::Query<std::collections::HashMap<String,String>>| async move {
            if args.get("since_token").map(String::as_str)==Some("remote-group") { return String::new(); }
            let messages = [
                json!({"type":"contests","id":"main","data":{"id":"main","name":"Synthetic contest"},"token":"remote-contest"}),
                json!({"type":"teams","id":"C","data":{"id":"C","name":"C","group_ids":["g"]},"token":"remote-c"}),
                json!({"type":"teams","id":"D","data":{"id":"D","name":"D","group_ids":["g"]},"token":"remote-d"}),
                json!({"type":"groups","id":"g","data":{"id":"g","name":"group"},"token":"remote-group"}),
            ];
            format!("{}\n\n{}\n{}\n{}\n",messages[0],messages[1],messages[2],messages[3])
        }));
    let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = server.local_addr().unwrap();
    let upstream = tokio::spawn(async move { axum::serve(server, upstream).await.unwrap() });
    let restricted_source = cds::Source {
        contest: "main".into(),
        upstream_contest_url: format!("http://{address}/upstream/main"),
        restricted: true,
        authorization: Some("Bearer test-restricted-upstream".to_owned()),
    };
    for _ in 0..2 {
        cds::refresh(&cds, &restricted_source, std::time::Duration::from_secs(2))
            .await
            .unwrap();
    }
    let (restricted_status, restricted_metadata) = send(
        &app,
        "GET",
        route,
        Some(("authorization", &restricted_auth)),
        Value::Null,
    )
    .await;
    assert_eq!(restricted_status, StatusCode::OK);
    assert_eq!(
        serde_json::from_str::<Value>(&restricted_metadata).unwrap()["name"],
        "Synthetic contest"
    );
    let source = cds::Source {
        restricted: false,
        authorization: Some("Bearer must-not-be-sent".to_owned()),
        upstream_contest_url: restricted_source.upstream_contest_url.clone(),
        contest: "main".to_owned(),
    };
    for _ in 0..2 {
        cds::refresh(&cds, &source, std::time::Duration::from_secs(2))
            .await
            .unwrap();
    }
    let feed_url = format!("{route}/event-feed?once=true&types=submissions");
    let (_, public_sub) = send(&app, "GET", &feed_url, None, Value::Null).await;
    assert_eq!(
        public_sub
            .lines()
            .filter(|line| line.contains("public-sub"))
            .count(),
        1
    );

    let (status, metadata) = send(&app, "GET", route, None, Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        serde_json::from_str::<Value>(&metadata).unwrap()["name"],
        "Synthetic contest"
    );
    let (status, rank) = send(
        &app,
        "GET",
        &format!("{route}/scoreboard?group_id=g"),
        None,
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{rank}");
    assert_eq!(
        serde_json::from_str::<Value>(&rank).unwrap()["rows"],
        json!([{"team_id":"C","rank":1},{"team_id":"D","rank":1}])
    );
    let ops = "/api/cds/contests/main";
    let admin = Some(("authorization", admin_auth.as_str()));
    let award = json!({"id":"gold","citation":"Gold Medal","team_ids":["C"],"show":true});
    assert_eq!(
        send(&app, "PUT", &format!("{ops}/awards"), admin, award)
            .await
            .0,
        StatusCode::OK
    );
    let (status, awards) = send(&app, "GET", &format!("{route}/awards"), None, Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert!(awards.contains("Gold Medal"));
    let (status, commentary) = send(
        &app,
        "POST",
        &format!("{ops}/commentary"),
        admin,
        json!({"message":"public commentary","public":true}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{commentary}");
    let (status, changes) = send(
        &app,
        "GET",
        &format!("{route}/event-feed?once=true&types=awards,commentary"),
        None,
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(changes.lines().count(), 2);
    assert!(changes.contains("Gold Medal"));
    assert!(changes.contains("public commentary"));
    let (status, payload) = send(&app,"POST",&format!("{ops}/media"),admin,
        json!({"kind":"camera_stream","owner_ref":"C","url":"https://example.invalid/camera","name":"camera","public":false})).await;
    assert_eq!(status, StatusCode::CREATED, "{payload}");
    let now = chrono::Utc::now().to_rfc3339();
    let judged = vec![
        json!({"type":"submissions","id":"sub-1","data":{"id":"sub-1","team_id":"C"},"token":"rx-1"}),
        json!({"type":"judgements","id":"judge-1","data":{"id":"judge-1","submission_id":"sub-1","judgement_type_id":"AC","end_time":now},"token":"rx-2"}),
    ];
    assert_eq!(
        send(
            &app,
            "POST",
            "/api/cds/webhooks/restricted",
            restricted_hook,
            publish(judged)
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    let coach_auth = format!("Bearer {COACH}");
    let (status, coach) = send(
        &app,
        "GET",
        &format!("{ops}/coach"),
        Some(("authorization", &coach_auth)),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{coach}");
    assert!(coach.contains("sub-1"));
    assert_eq!(
        send(
            &app,
            "GET",
            "/api/cds/contests/another/coach",
            Some(("authorization", &coach_auth)),
            Value::Null
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    let job = cds.claim_recording().await.unwrap().unwrap();
    assert_eq!(job.input_url, "https://example.invalid/camera");
    assert!(cds
        .record_complete(&job, format!("/api/cds/recordings/{}/video", job.id))
        .await
        .unwrap());
    assert_eq!(
        cds.recording_epoch(job.id, Some(ANALYST)).await.unwrap(),
        Some(1)
    );
    assert!(cds.recording_epoch(job.id, None).await.is_err());
    let (status, payload) = send(
        &app,
        "POST",
        &format!("{ops}/presentations"),
        Some(("authorization", &admin_auth)),
        json!({"name":"screen A"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let client: Value = serde_json::from_str(&payload).unwrap();
    let id = client["id"].as_str().unwrap();
    let key = format!("Bearer {}", client["token"].as_str().unwrap());
    let (status, payload) = send(
        &app,
        "POST",
        &format!("{ops}/presentations/{id}/commands"),
        Some(("authorization", &admin_auth)),
        json!({"type":"show","presentation":"scoreboard"}),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(
        serde_json::from_str::<Value>(&payload).unwrap()["sequence"],
        1
    );
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("{ops}/presentations/{id}/commands"))
                .header("authorization", &key)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let mut output = response.into_body().into_data_stream();
    let first = futures_util::StreamExt::next(&mut output)
        .await
        .unwrap()
        .unwrap();
    assert!(std::str::from_utf8(&first).unwrap().contains("id: 1"));
    let (status, _) = send(
        &app,
        "PUT",
        &format!("{ops}/presentations/{id}/ack"),
        Some(("authorization", &key)),
        json!({"sequence":1}),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    up_public.store(false, std::sync::atomic::Ordering::SeqCst);
    cds::refresh(&cds, &source, std::time::Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(
        send(&app, "GET", route, None, Value::Null).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        send(
            &app,
            "GET",
            &format!("{route}/scoreboard"),
            None,
            Value::Null
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        send(
            &app,
            "GET",
            route,
            Some(("authorization", &restricted_auth)),
            Value::Null
        )
        .await
        .0,
        StatusCode::OK
    );
    upstream.abort();
}
