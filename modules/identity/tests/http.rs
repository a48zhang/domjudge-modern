use axum::{
    body::{to_bytes, Body},
    extract::ConnectInfo,
    http::{header, Request, StatusCode},
    Router,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use identity::{authenticate, Identity};
use serde_json::{json, Value};
use sqlx::{postgres::PgPoolOptions, Executor};
use std::net::SocketAddr;
use tower::ServiceExt;

fn app(identity: Identity) -> Router {
    identity
        .router()
        .layer(axum::middleware::from_fn_with_state(identity, authenticate))
}

async fn request(
    app: &Router,
    method: &str,
    path: &str,
    authorization: Option<&str>,
    body: Value,
) -> (StatusCode, Value) {
    request_at(app, method, path, authorization, body, "10.0.0.2:34567").await
}

async fn request_at(
    app: &Router,
    method: &str,
    path: &str,
    authorization: Option<&str>,
    body: Value,
    peer: &str,
) -> (StatusCode, Value) {
    let reply = raw_request_at(app, method, path, authorization, body, peer).await;
    let status = reply.status();
    let raw = to_bytes(reply.into_body(), 1024 * 1024).await.unwrap();
    let value = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw).unwrap()
    };
    (status, value)
}

async fn raw_request_at(
    app: &Router,
    method: &str,
    path: &str,
    authorization: Option<&str>,
    body: Value,
    peer: &str,
) -> axum::response::Response {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(authorization) = authorization {
        request = request.header(header::AUTHORIZATION, authorization);
    }
    let mut request = request.body(Body::from(body.to_string())).unwrap();
    request
        .extensions_mut()
        .insert(ConnectInfo(peer.parse::<SocketAddr>().unwrap()));
    app.clone().oneshot(request).await.unwrap()
}

#[tokio::test]
async fn public_context_and_malformed_auth_do_not_read_database() {
    let pool = PgPoolOptions::new()
        .connect_lazy("postgresql://localhost/identity_never_connect")
        .unwrap();
    let app = app(Identity::new(pool, [4; 32]).unwrap());
    let (status, body) = request(&app, "GET", "/api/identity/me", None, Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({"user_id": null, "roles":["public"]}));
    let (status, _) = request(
        &app,
        "GET",
        "/api/identity/me",
        Some("Basic !!!"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
#[ignore = "requires an empty isolated PostgreSQL database via IDENTITY_TEST_DATABASE_URL"]
async fn settings_batch_jwt_basic_and_api_tokens_use_current_account_state() {
    let url = std::env::var("IDENTITY_TEST_DATABASE_URL")
        .expect("point to an empty isolated test database");
    let pool = PgPoolOptions::new().connect(&url).await.unwrap();
    pool.execute(sqlx::raw_sql(include_str!(
        "../../../migrations/0001_identity.sql"
    )))
    .await
    .unwrap();
    pool.execute(sqlx::raw_sql(include_str!(
        "../../../migrations/0003_contest.sql"
    )))
    .await
    .unwrap();
    pool.execute(sqlx::raw_sql(include_str!(
        "../../../migrations/0012_identity_ip_auto_bind.sql"
    )))
    .await
    .unwrap();
    let identity = Identity::new(pool.clone(), [4; 32]).unwrap();
    assert!(identity
        .bootstrap_admin("admin".into(), "unique-admin-pass".into())
        .await
        .unwrap()
        .is_some());
    assert!(identity
        .bootstrap_admin("other".into(), "another-admin-pass".into())
        .await
        .unwrap()
        .is_none());
    let app = app(identity);
    let login = |username: &str, password: &str| json!({"username":username, "password":password});
    let p = "/api/identity";
    let (status, _) = request(
        &app,
        "POST",
        &format!("{p}/register"),
        None,
        login("team", "team-password"),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, body) = request(
        &app,
        "POST",
        &format!("{p}/login"),
        None,
        login("admin", "unique-admin-pass"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let admin = format!("Bearer {}", body["access_token"].as_str().unwrap());
    let (status, _) = request(
        &app,
        "PUT",
        &format!("{p}/settings"),
        Some(&admin),
        json!({
            "self_registration":true,"self_password_change":true,"ip_binding":true
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = request(
        &app,
        "POST",
        &format!("{p}/register"),
        None,
        login("signup", "signup-password"),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let signup_login = login("signup", "signup-password");
    let password_login = format!("{p}/login");
    let ip_login = format!("{p}/ip-login");
    let station = "10.0.0.3:34567";
    let other_station = "10.0.0.4:34567";
    let (status, signup) = request_at(
        &app,
        "POST",
        &password_login,
        None,
        signup_login.clone(),
        station,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = request_at(&app, "POST", &ip_login, None, Value::Null, station).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, settings) = request(
        &app, "PUT", &format!("{p}/settings"), Some(&admin),
        json!({"self_registration":true,"self_password_change":true,"ip_binding":true,"ip_auto_bind":true}),
    ).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(settings["ip_auto_bind"], true);
    let (status, _) = request_at(
        &app,
        "POST",
        &password_login,
        None,
        login("signup", "bad-password"),
        station,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = request_at(&app, "POST", &ip_login, None, Value::Null, station).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = request_at(
        &app,
        "POST",
        &password_login,
        None,
        signup_login.clone(),
        station,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, automatic) = request_at(&app, "POST", &ip_login, None, Value::Null, station).await;
    assert_eq!(status, StatusCode::OK);
    for token in [signup, automatic] {
        let auth = format!("Bearer {}", token["access_token"].as_str().unwrap());
        let (status, me) = request_at(
            &app,
            "GET",
            &format!("{p}/me"),
            Some(&auth),
            Value::Null,
            station,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let user: uuid::Uuid = sqlx::query_scalar("SELECT id FROM users WHERE username='signup'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(me["user_id"], user.to_string());
    }
    let (status, _) = request_at(
        &app,
        "POST",
        &password_login,
        None,
        signup_login,
        other_station,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = request_at(&app, "POST", &ip_login, None, Value::Null, other_station).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let audited: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs WHERE action='account.ip_auto_bind' AND payload->>'address'='10.0.0.3'",
    ).fetch_one(&pool).await.unwrap();
    assert_eq!(audited, 1);
    let (status, body) = request(
        &app,
        "POST",
        &format!("{p}/users/batch"),
        Some(&admin),
        json!({"accounts":[{"username":"team","roles":["team"],"ip_allowlist":["10.0.0.2"]}]}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let password = body[0]["generated_password"].as_str().unwrap();
    let team_id = body[0]["user"]["id"].as_str().unwrap();
    let basic = format!("Basic {}", STANDARD.encode(format!("team:{password}")));
    let (status, body) = request(&app, "GET", &format!("{p}/me"), Some(&basic), Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["roles"], json!(["team"]));
    pool.execute(sqlx::raw_sql(
        "INSERT INTO contests (id, external_id, name) VALUES ('00000000-0000-0000-0000-000000000100', 'export', 'Export fixture');
         INSERT INTO teams (id, contest_id, user_id, external_id, name)
         SELECT '00000000-0000-0000-0000-000000000200', '00000000-0000-0000-0000-000000000100', id, 'team', 'Export Team'
         FROM users WHERE username = 'admin';
         UPDATE users SET roles = ARRAY['api_reader'] WHERE username = 'signup';",
    ))
    .await
    .unwrap();
    let legacy = "/api/v4/users";
    let reader = format!("Basic {}", STANDARD.encode("signup:signup-password"));
    for auth in [&admin, &reader] {
        let (status, body) = request(&app, "GET", legacy, Some(auth), Value::Null).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body,
            json!([
                {"username":"admin","team":"Export Team"},
                {"username":"signup","team":null},
                {"username":"team","team":null}
            ])
        );
    }
    let (status, _) = request(&app, "GET", legacy, Some(&basic), Value::Null).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = request(&app, "GET", legacy, None, Value::Null).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    pool.execute(sqlx::raw_sql(
        "INSERT INTO users (id,username,password_hash,roles)
         VALUES ('00000000-0000-0000-0000-000000000300', 'judge-fixture', 'no-secret', ARRAY['jury']);
         INSERT INTO teams (id, contest_id, user_id, external_id, name)
         SELECT '00000000-0000-0000-0000-000000000201', '00000000-0000-0000-0000-000000000100', id, 'team-linked', 'Team Fixture'
         FROM users WHERE username='team';",
    ))
    .await
    .unwrap();
    let export = "/api/contests/00000000-0000-0000-0000-000000000100/accounts.tsv";
    let reply = raw_request_at(
        &app,
        "GET",
        export,
        Some(&admin),
        Value::Null,
        "10.0.0.2:34567",
    )
    .await;
    assert_eq!(reply.status(), StatusCode::OK);
    assert_eq!(
        reply.headers()[header::CONTENT_TYPE],
        "text/tab-separated-values; charset=utf-8"
    );
    assert_eq!(
        reply.headers()[header::CONTENT_DISPOSITION],
        "attachment; filename=accounts.tsv"
    );
    let bytes = to_bytes(reply.into_body(), 1024 * 1024).await.unwrap();
    assert_eq!(&bytes[..], b"accounts\t1\nadmin\tadmin\tadmin\t\njudge\tjudge-fixture\tjudge-fixture\t\nteam\tTeam Fixture\tteam\t\t10.0.0.2\n");
    let (status, _) = request(&app, "GET", export, Some(&basic), Value::Null).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, body) = request(&app, "POST", &format!("{p}/ip-login"), None, Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    let team_jwt = format!("Bearer {}", body["access_token"].as_str().unwrap());
    let (status, body) = request(
        &app,
        "POST",
        &format!("{p}/tokens"),
        Some(&team_jwt),
        json!({"scopes":["team"]}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let team_api = format!("Bearer {}", body["token"].as_str().unwrap());
    let (status, _) = request(
        &app,
        "GET",
        &format!("{p}/me"),
        Some(&team_api),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = request(
        &app,
        "PUT",
        &format!("{p}/users/{team_id}"),
        Some(&admin),
        json!({"username":"team","roles":["team","api_reader"],"ip_allowlist":["10.0.0.2"]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, account) = request(
        &app,
        "GET",
        &format!("{p}/me"),
        Some(&team_jwt),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(account["roles"], json!(["team", "api_reader"]));
    let (status, account) = request(
        &app,
        "GET",
        &format!("{p}/me"),
        Some(&team_api),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(account["roles"], json!(["team"]));
    let changed_password = "rotated-password";
    let (status, _) = request(
        &app,
        "PUT",
        &format!("{p}/password"),
        Some(&team_jwt),
        json!({"current_password":password,"new_password":changed_password}),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let basic = format!(
        "Basic {}",
        STANDARD.encode(format!("team:{changed_password}"))
    );
    let (status, _) = request(&app, "GET", &format!("{p}/me"), Some(&basic), Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    let (status, audit) = request(
        &app,
        "GET",
        &format!("{p}/audit"),
        Some(&admin),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(audit
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["action"] == "account.password"));
    assert!(!audit.to_string().contains(changed_password));
    let (status, _) = request(
        &app,
        "PUT",
        &format!("{p}/settings"),
        Some(&admin),
        json!({"self_registration":true,"self_password_change":false,"ip_binding":true}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    for (current, next) in [
        ("incorrect-password", "otherwise-valid"),
        (changed_password, "short"),
    ] {
        let (status, body) = request(
            &app,
            "PUT",
            &format!("{p}/password"),
            Some(&team_jwt),
            json!({"current_password":current,"new_password":next}),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(body, json!({"error":"self_password_change_disabled"}));
    }
    assert_eq!(
        request(&app, "GET", &format!("{p}/me"), Some(&basic), Value::Null)
            .await
            .0,
        StatusCode::OK
    );

    let admin_reset = "reset-while-self-change-disabled";
    let (status, _) = request(
        &app,
        "PUT",
        &format!("{p}/users/{team_id}/password"),
        Some(&admin),
        json!({"new_password":admin_reset}),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let basic = format!("Basic {}", STANDARD.encode(format!("team:{admin_reset}")));
    assert_eq!(
        request(&app, "GET", &format!("{p}/me"), Some(&basic), Value::Null)
            .await
            .0,
        StatusCode::OK
    );

    let (status, _) = request(
        &app,
        "PATCH",
        &format!("{p}/users/{team_id}/enabled"),
        Some(&admin),
        json!({"enabled":false}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    for credential in [&basic, &team_jwt, &team_api] {
        let (status, _) = request(
            &app,
            "GET",
            &format!("{p}/me"),
            Some(credential),
            Value::Null,
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
}
