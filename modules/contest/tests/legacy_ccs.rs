use axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
    Extension, Router,
};
use identity::{AuthContext, Role};
use serde_json::Value;
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

async fn request(app: &Router, request: Request<Body>) -> (StatusCode, Value) {
    let response = app.clone().oneshot(request).await.unwrap();
    let (head, body) = response.into_parts();
    let content = to_bytes(body, 32 * 1024).await.unwrap();
    (head.status, serde_json::from_slice(&content).unwrap())
}

#[tokio::test]
#[ignore = "requires an empty migrated scratch PostgreSQL database"]
async fn legacy_ccs_projects_effective_judgements_and_imports_yaml() {
    let db = PgPool::connect(&std::env::var("DJ_CONTEST_TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    sqlx::raw_sql(include_str!("../../../conformance/icpc-fixture.sql"))
        .execute(&db)
        .await
        .unwrap();
    sqlx::query("INSERT INTO judgings(id,submission_id,status,verdict) SELECT $1,id,'done','WA' FROM submissions WHERE contest_id IS NOT NULL")
        .bind(Uuid::now_v7()).execute(&db).await.unwrap();
    let app = contest::router(db.clone()).layer(Extension(AuthContext {
        user_id: Some(Uuid::now_v7()),
        roles: vec![Role::Admin],
    }));
    let get = |uri: &str| Request::builder().uri(uri).body(Body::empty()).unwrap();

    let (_, legacy) = request(&app, get("/api/v4/contests/icpc-fixture/judgements")).await;
    assert_eq!(legacy.as_array().unwrap().len(), 1);
    assert_eq!(legacy[0]["judgement_type_id"], "AC");
    assert_eq!(legacy[0]["valid"], true);
    let (_, canonical) = request(&app, get("/api/ccs/contests/icpc-fixture/judgements")).await;
    assert!(canonical[0].get("valid").is_none());
    let (_, legacy) = request(&app, get("/api/v4/contests/icpc-fixture/problems")).await;
    assert_eq!(legacy[0]["short_name"], "A");
    assert_eq!(legacy[0]["externalid"], "hello");

    sqlx::query("UPDATE team_categories SET hidden=true")
        .execute(&db)
        .await
        .unwrap();
    let (_, staff) = request(&app, get("/api/v4/contests/icpc-fixture/teams")).await;
    let (_, public) = request(&app, get("/api/v4/contests/icpc-fixture/teams?public=1")).await;
    assert_eq!(staff.as_array().unwrap().len(), 1);
    assert!(public.as_array().unwrap().is_empty());

    let body = concat!(
        "--dj\r\nContent-Disposition: form-data; name=\"yaml\"; filename=\"contest.yaml\"\r\n\r\n",
        "id: bapc-new\nname: BAPC contest\nstart_time: 2026-01-02T12:00:00Z\n",
        "duration: '04:00:00'\nscoreboard_freeze_duration: '01:00:00'\npublic: false\r\n--dj--\r\n"
    );
    let (status, imported) = request(
        &app,
        Request::post("/api/v4/contests")
            .header("content-type", "multipart/form-data; boundary=dj")
            .body(Body::from(body))
            .unwrap(),
    )
    .await;
    assert_eq!(
        (status, imported),
        (StatusCode::OK, Value::from("bapc-new"))
    );
    let (status, contest) = request(&app, get("/api/v4/contests/bapc-new/")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(contest["scoreboard_freeze_duration"], "01:00:00.000");
}
