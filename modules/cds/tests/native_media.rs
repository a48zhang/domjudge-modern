use axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
    Router,
};
use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;
use uuid::Uuid;

const ADMIN: &str = "test-only-admin-012345678901234567890";
const WEBHOOK: &str = "test-only-webhook-012345678901234567890";
const ANALYST: &str = "test-only-analyst-012345678901234567890";
const PRESENTATION: &str = "test-only-display-012345678901234567890";
const COACH: &str = "test-only-coach-a-012345678901234567890";
const REGISTERED_PUBLIC: &str = "https://public.example/arena.m3u8";
const OWN_PRIVATE: &str = "https://private.example/team-a.m2ts?fixture=only";
const OTHER_PRIVATE: &str = "https://private.example/team-b.m3u8";
const CROSS_CONTEST: &str = "https://private.example/another-contest.m3u8";
const NEW_PRIVATE: &str = "https://private.example/new-team-a-camera.m3u8";
const UNREGISTERED: &str = "https://private.example/upstream-unregistered";

async fn get(app: &Router, path: &str, token: Option<&str>) -> (StatusCode, String) {
    let mut req = Request::get(path);
    if let Some(t) = token {
        req = req.header("Authorization", format!("Bearer {t}"));
    }
    let response = app
        .clone()
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let code = response.status();
    let data = to_bytes(response.into_body(), 1_000_000).await.unwrap();
    (code, String::from_utf8(data.to_vec()).unwrap())
}

fn team(id: &str) -> Value {
    json!({"id":id,"name":id,"webcam":[{"href":UNREGISTERED}],"desktop":[{"href":UNREGISTERED}]})
}

#[tokio::test]
#[ignore = "requires an isolated development PostgreSQL server via CDS_TEST_DATABASE_URL"]
async fn native_team_file_references_are_scoped_in_rest_and_feed() {
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .connect(&std::env::var("CDS_TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let schema = format!("native_media_{}", Uuid::now_v7().simple());
    sqlx::raw_sql(&format!(
        "CREATE SCHEMA {schema}; SET search_path TO {schema};"
    ))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::raw_sql(include_str!("../../../migrations/0005_cds.sql"))
        .execute(&pool)
        .await
        .unwrap();
    for contest in ["main", "elsewhere"] {
        for surface in ["public", "restricted"] {
            sqlx::query("INSERT INTO cds_positions(contest_id,surface,version) VALUES($1,$2,2)")
                .bind(contest)
                .bind(surface)
                .execute(&pool)
                .await
                .unwrap();
            for (i, id) in ["A", "B"].iter().enumerate() {
                let body = team(id);
                sqlx::query("INSERT INTO cds_entities(contest_id,surface,kind,external_id,body) VALUES($1,$2,'teams',$3,$4)")
                    .bind(contest).bind(surface).bind(id).bind(&body).execute(&pool).await.unwrap();
                sqlx::query("INSERT INTO cds_events(id,contest_id,surface,position,payload) VALUES($1,$2,$3,$4,$5)")
                    .bind(Uuid::now_v7()).bind(contest).bind(surface).bind((i+1) as i64)
                    .bind(json!({"type":"teams","id":id,"data":body})).execute(&pool).await.unwrap();
            }
        }
    }
    for (contest, id, kind, href, public) in [
        ("main", "A", "camera_stream", REGISTERED_PUBLIC, true),
        ("main", "A", "desktop_stream", OWN_PRIVATE, false),
        ("main", "B", "desktop_stream", OTHER_PRIVATE, false),
        ("elsewhere", "A", "desktop_stream", CROSS_CONTEST, false),
    ] {
        sqlx::query("INSERT INTO media_assets(id,contest_id,kind,owner_ref,name,url,public) VALUES($1,$2,$3,$4,'Fixture',$5,$6)")
            .bind(Uuid::now_v7()).bind(contest).bind(kind).bind(id).bind(href).bind(public).execute(&pool).await.unwrap();
    }
    let app = cds::router(
        cds::Cds::new(pool.clone(), ADMIN, WEBHOOK)
            .unwrap()
            .with_analyst(ANALYST)
            .with_presentation(PRESENTATION)
            .with_coach("main".into(), "A".into(), COACH),
    );

    let (code, public) = get(&app, "/api/contests/main/teams", None).await;
    assert_eq!(code, StatusCode::OK, "{public}");
    let rows: Vec<Value> = serde_json::from_str(&public).unwrap();
    let a = rows.iter().find(|r| r["id"] == "A").unwrap();
    assert_eq!(a["webcam"][0]["href"], REGISTERED_PUBLIC);
    assert_eq!(a["webcam"][0]["mime"], "application/vnd.apple.mpegurl");
    for forbidden in [UNREGISTERED, OWN_PRIVATE, OTHER_PRIVATE, CROSS_CONTEST] {
        assert!(!public.contains(forbidden), "{public}");
    }

    let (code, coach) = get(&app, "/api/contests/main/teams/A", Some(COACH)).await;
    assert_eq!(code, StatusCode::OK, "{coach}");
    let row: Value = serde_json::from_str(&coach).unwrap();
    assert_eq!(row["desktop"][0]["href"], OWN_PRIVATE);
    assert_eq!(row["desktop"][0]["mime"], "video/mp2t");
    let (_, elsewhere) = get(&app, "/api/contests/elsewhere/teams/A", Some(COACH)).await;
    assert!(!elsewhere.contains(CROSS_CONTEST));
    let (_, other) = get(&app, "/api/contests/main/teams/B", Some(COACH)).await;
    assert!(!other.contains(OTHER_PRIVATE));

    let (_, display) = get(&app, "/api/contests/main/teams/A", Some(PRESENTATION)).await;
    assert!(!display.contains(OWN_PRIVATE));
    let (code, staff) = get(&app, "/api/contests/main/teams", Some(ANALYST)).await;
    assert_eq!(code, StatusCode::OK, "{staff}");
    assert!(staff.contains(OWN_PRIVATE) && staff.contains(OTHER_PRIVATE));
    assert!(!staff.contains(UNREGISTERED));
    let (_, feed) = get(
        &app,
        "/api/contests/main/event-feed?once=true&types=teams",
        Some(COACH),
    )
    .await;
    let events = feed
        .lines()
        .filter(|l| !l.is_empty())
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .collect::<Vec<_>>();
    assert!(
        events
            .iter()
            .any(|e| e["id"] == "A" && e["data"]["desktop"][0]["href"] == OWN_PRIVATE),
        "{feed}"
    );
    assert!(!feed.contains(OTHER_PRIVATE) && !feed.contains(UNREGISTERED));
    let (_, anonymous_feed) = get(
        &app,
        "/api/contests/main/event-feed?once=true&types=teams",
        None,
    )
    .await;
    assert!(anonymous_feed.contains(REGISTERED_PUBLIC));
    assert!(!anonymous_feed.contains(OWN_PRIVATE) && !anonymous_feed.contains(UNREGISTERED));

    let latest_public_cursor = events.last().unwrap()["token"].as_str().unwrap();
    let resume = format!(
        "/api/contests/main/event-feed?once=true&types=teams&since_token={latest_public_cursor}"
    );
    let reg = app.clone().oneshot(Request::post("/api/cds/contests/main/media")
        .header("Authorization", format!("Bearer {ADMIN}"))
        .header("Content-Type", "application/json")
        .body(Body::from(json!({
            "kind":"camera_stream","owner_ref":"A","name":"New","url":NEW_PRIVATE,"public":false,
        }).to_string())).unwrap()).await.unwrap();
    assert_eq!(reg.status(), StatusCode::CREATED);
    let new_events: Vec<Value> = sqlx::query_scalar(
        "SELECT payload FROM cds_events WHERE contest_id='main' AND position=3 ORDER BY surface",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(new_events.len(), 2);
    for event in new_events {
        assert_eq!(event["_cds_private_team_media"], "A");
        assert!(!event.to_string().contains(NEW_PRIVATE));
        assert!(!event.to_string().contains(UNREGISTERED));
    }

    let (code, coach_live) = get(&app, &resume, Some(COACH)).await;
    assert_eq!(code, StatusCode::OK, "{coach_live}");
    let frame: Value = serde_json::from_str(coach_live.trim()).unwrap();
    assert_eq!(frame["id"], "A");
    assert!(frame["data"]["webcam"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["href"] == NEW_PRIVATE));
    assert!(!coach_live.contains("_cds_private_team_media"));
    let (code, public_live) = get(&app, &resume, None).await;
    assert_eq!(code, StatusCode::OK);
    assert!(public_live.trim().is_empty(), "{public_live}");

    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&pool)
        .await
        .unwrap();
}
