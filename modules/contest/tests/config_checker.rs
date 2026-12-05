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

async fn read(app: Router, contest: Uuid) -> (StatusCode, Value) {
    let r = app
        .oneshot(
            Request::builder()
                .uri(format!("/api/contests/{contest}/config-check"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let (parts, body) = r.into_parts();
    (
        parts.status,
        serde_json::from_slice(&to_bytes(body, 4096).await.unwrap()).unwrap(),
    )
}

#[tokio::test]
#[ignore = "requires a scratch PostgreSQL URL with workspace migrations applied"]
async fn fixture_transitions_from_incomplete_to_ready() {
    let db = PgPool::connect(&std::env::var("DJ_CONTEST_TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let contest = Uuid::now_v7();
    let admin = Uuid::now_v7();
    let team = Uuid::now_v7();
    let problem = Uuid::now_v7();
    let version = Uuid::now_v7();
    let language = Uuid::now_v7();
    sqlx::query("INSERT INTO contests(id,external_id,name,public) VALUES($1,$2,'Readiness',true)")
        .bind(contest)
        .bind(contest.to_string())
        .execute(&db)
        .await
        .unwrap();
    let app = contest::router(db.clone());
    let checked = app.clone().layer(Extension(AuthContext {
        user_id: Some(admin),
        roles: vec![Role::Jury],
    }));
    let unauth = app.layer(Extension(AuthContext::anonymous()));
    assert_eq!(read(unauth, contest).await.0, StatusCode::UNAUTHORIZED);
    let (status, before) = read(checked.clone(), contest).await;
    assert_eq!(status, StatusCode::OK, "{before}");
    assert_eq!(before["ready"], false);
    let checks = before["checks"].as_array().unwrap();
    assert!(checks
        .iter()
        .any(|c| c["code"] == "team_accounts" && c["ok"] == false));
    sqlx::query("UPDATE contests SET start_time_enabled=true,start_time=now()+interval '1 hour',end_time=now()+interval '5 hours' WHERE id=$1").bind(contest).execute(&db).await.unwrap();
    sqlx::query(
        "INSERT INTO users(id,username,password_hash,roles) VALUES($1,$2,'not-used',array['team'])",
    )
    .bind(admin)
    .bind(admin.to_string())
    .execute(&db)
    .await
    .unwrap();
    sqlx::query("INSERT INTO teams(id,contest_id,user_id,external_id,name) VALUES($1,$2,$3,'test','Test Team')").bind(team).bind(contest).bind(admin).execute(&db).await.unwrap();
    sqlx::query("INSERT INTO problems(id,external_id,name) VALUES($1,$2,'Test Problem')")
        .bind(problem)
        .bind(problem.to_string())
        .execute(&db)
        .await
        .unwrap();
    sqlx::query("INSERT INTO problem_versions(id,problem_id,manifest_hash,limits,validation_mode,testcases) VALUES($1,$2,'manifest','{}','default','[{}]')").bind(version).bind(problem).execute(&db).await.unwrap();
    sqlx::query("UPDATE problems SET active_version_id=$2 WHERE id=$1")
        .bind(problem)
        .bind(version)
        .execute(&db)
        .await
        .unwrap();
    sqlx::query("INSERT INTO contest_problems(contest_id,problem_id,short_name) VALUES($1,$2,'A')")
        .bind(contest)
        .bind(problem)
        .execute(&db)
        .await
        .unwrap();
    sqlx::query("INSERT INTO languages(id,name,extensions,compile_exec_hash) VALUES($1,$2,array['cpp'],'compiler')").bind(language).bind(language.to_string()).execute(&db).await.unwrap();
    let (status, after) = read(checked, contest).await;
    assert_eq!(status, StatusCode::OK, "{after}");
    assert_eq!(after["ready"], true, "{after}");
}
