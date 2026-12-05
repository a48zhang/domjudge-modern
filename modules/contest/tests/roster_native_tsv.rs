use axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
    Extension, Router,
};
use identity::{AuthContext, Identity, Role};
use serde_json::{json, Value};
use sqlx::PgPool;
use tower::ServiceExt;

async fn call(
    app: &Router,
    method: &str,
    path: &str,
    content_type: &str,
    content: impl Into<Body>,
    status: StatusCode,
) -> String {
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header("content-type", content_type)
                .body(content.into())
                .unwrap(),
        )
        .await
        .unwrap();
    let actual = res.status();
    let raw = to_bytes(res.into_body(), 128 * 1024).await.unwrap();
    let body = String::from_utf8(raw.to_vec()).unwrap();
    assert_eq!(actual, status, "{body}");
    body
}

#[tokio::test]
#[ignore = "requires an empty migrated scratch PostgreSQL database"]
async fn native_tsv_retains_escaped_fields_and_maps_team_accounts() {
    let db = PgPool::connect(&std::env::var("DJ_CONTEST_TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let identity = Identity::new(db.clone(), [42; 32]).unwrap();
    let admin = identity
        .bootstrap_admin("roster-test-admin".into(), "tsv-test-admin-password".into())
        .await
        .unwrap()
        .unwrap();
    let app = contest::router(db.clone())
        .merge(identity.router())
        .layer(Extension(identity.clone()))
        .layer(Extension(AuthContext {
            user_id: Some(admin.id),
            roles: vec![Role::Admin, Role::Jury],
        }));
    let contest: Value = serde_json::from_str(
        &call(
            &app,
            "POST",
            "/api/contests",
            "application/json",
            json!({"external_id":"native-roster", "name":"TSV contest"}).to_string(),
            StatusCode::CREATED,
        )
        .await,
    )
    .unwrap();
    let cid = contest["id"].as_str().unwrap();
    let base = format!("/api/contests/{cid}");
    let groups = "File_Version\t1\n1\tGroup\\tOne\\r\\n\\\\Next\n";
    call(
        &app,
        "POST",
        &format!("{base}/groups.tsv"),
        "text/plain",
        groups,
        StatusCode::OK,
    )
    .await;
    assert_eq!(
        call(
            &app,
            "GET",
            &format!("{base}/groups.tsv"),
            "text/plain",
            "",
            StatusCode::OK,
        )
        .await,
        groups
    );
    let teams = concat!(
        "File_Version\t2\n",
        "null\t007\t1\tActual\\tTeam\\nName\\\\\tUniversity\tUNI\tCHN\tINST-U-12\n",
        "8\t8\t1\tNumeric competitor\t\t\t\t\n",
        "team-008\t9\t1\tExact competitor\t\t\t\t\n",
        "named\t10\t1\tFallback\\rName\t\t\t\t\n",
    );
    call(
        &app,
        "POST",
        &format!("{base}/teams.tsv"),
        "text/plain",
        teams,
        StatusCode::OK,
    )
    .await;
    let exported = call(
        &app,
        "GET",
        &format!("{base}/teams.tsv"),
        "text/plain",
        "",
        StatusCode::OK,
    )
    .await;
    assert!(exported.contains("7\t007\t1\tActual\\tTeam\\nName\\\\\tUniversity\tUNI\tCHN\t12\n"));
    assert!(exported.contains("Fallback\\rName"));
    let accounts = concat!(
        "FiLe_VeRsIoN\t1\r\n",
        "team\tDifferent display name\tteam-007\tprovided\\tpassword\\\\end\r\n",
        "team\tNumeric competitor\tteam-008\tother-password\r\n",
        "team\tFallback\\rName\tguest\t\r\n",
    );
    let accounts_path = format!("{base}/accounts.tsv");
    let receipt: Vec<Value> = serde_json::from_str(
        &call(
            &app,
            "POST",
            &accounts_path,
            "text/plain",
            accounts,
            StatusCode::CREATED,
        )
        .await,
    )
    .unwrap();
    assert_eq!(receipt.len(), 3);
    let find = |username: &str| {
        &receipt
            .iter()
            .find(|row| row["user"]["username"] == username)
            .unwrap()["generated_password"]
    };
    assert!(find("team-007").is_null());
    let generated = find("guest").as_str().unwrap();
    call(
        &app,
        "POST",
        "/api/identity/login",
        "application/json",
        json!({"username":"team-007","password":"provided\tpassword\\end"}).to_string(),
        StatusCode::OK,
    )
    .await;
    let attached: Vec<(String, String)> = sqlx::query_as(
        "SELECT u.username,t.external_id FROM teams t JOIN users u ON u.id=t.user_id WHERE t.contest_id=$1::text::uuid ORDER BY u.username",
    )
    .bind(cid)
    .fetch_all(&db)
    .await
    .unwrap();
    assert_eq!(
        attached,
        [
            ("guest".into(), "named".into()),
            ("team-007".into(), "7".into()),
            ("team-008".into(), "team-008".into()),
        ]
    );
    let export = call(
        &app,
        "GET",
        &accounts_path,
        "text/plain",
        "",
        StatusCode::OK,
    )
    .await;
    assert!(export.contains("team\tActual\\tTeam\\nName\\\\\tteam-007\t\n"));
    assert!(!export.contains("provided"));
    assert!(!export.contains(generated));

    call(
        &app,
        "POST",
        &format!("{base}/teams.tsv"),
        "text/plain",
        concat!(
            "File_Version\t2\n",
            "race-contested\t11\t1\tContested\t\t\t\t\n",
            "race-free\t12\t1\tAvailable\t\t\t\t\n",
        ),
        StatusCode::OK,
    )
    .await;
    let mut blocker = db.begin().await.unwrap();
    // Pause the importer on its account INSERT, after it resolved both teams.
    sqlx::query("LOCK TABLE users IN SHARE MODE")
        .execute(&mut *blocker)
        .await
        .unwrap();
    let blocker_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *blocker)
        .await
        .unwrap();
    let importing = tokio::spawn(async move {
        call(
            &app,
            "POST",
            &accounts_path,
            "text/plain",
            concat!(
                "File_Version\t1\n",
                "team\tContested\trace-contested\t\n",
                "team\tAvailable\trace-free\t\n",
            ),
            StatusCode::CONFLICT,
        )
        .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(15), async {
        loop {
            let inserting: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM pg_stat_activity a
                 WHERE $1=ANY(pg_blocking_pids(a.pid)) AND a.query LIKE '%INSERT INTO users%')",
            )
            .bind(blocker_pid)
            .fetch_one(&db)
            .await
            .unwrap();
            if inserting {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the roster import did not reach its account write");
    let occupied: uuid::Uuid = sqlx::query_scalar("SELECT id FROM users WHERE username='team-007'")
        .fetch_one(&mut *blocker)
        .await
        .unwrap();
    sqlx::query("UPDATE teams SET user_id=$2 WHERE contest_id=$1::text::uuid AND external_id='race-contested'")
        .bind(cid)
        .bind(occupied)
        .execute(&mut *blocker)
        .await
        .unwrap();
    blocker.commit().await.unwrap();
    assert!(importing
        .await
        .unwrap()
        .contains("account_team_mapping_changed"));

    let team_assignments: Vec<(String, Option<uuid::Uuid>)> = sqlx::query_as(
        "SELECT external_id,user_id FROM teams WHERE contest_id=$1::text::uuid
         AND external_id IN ('race-contested','race-free') ORDER BY external_id",
    )
    .bind(cid)
    .fetch_all(&db)
    .await
    .unwrap();
    assert_eq!(
        team_assignments,
        [
            ("race-contested".into(), Some(occupied)),
            ("race-free".into(), None)
        ]
    );
    let persisted: (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM users WHERE username IN ('race-contested','race-free')),
                (SELECT count(*) FROM audit_logs WHERE action='account.create'
                 AND payload->>'username' IN ('race-contested','race-free'))",
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(persisted, (0, 0));
}
