use axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
    response::Response,
    Extension, Router,
};
use futures_util::StreamExt;
use identity::{AuthContext, Role};
use serde_json::{json, Value};
use sqlx::PgPool;
use std::io::Cursor;
use tower::ServiceExt;
use uuid::Uuid;

async fn call(router: &Router, method: &str, endpoint: &str, body: &str) -> Response {
    router
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(endpoint)
                .header("content-type", "application/json")
                .body(Body::from(body.to_owned()))
                .unwrap(),
        )
        .await
        .unwrap()
}

async fn get(router: &Router, endpoint: &str) -> Value {
    let result = call(router, "GET", endpoint, "").await;
    let status = result.status();
    let bytes = to_bytes(result.into_body(), 128 * 1024).await.unwrap();
    assert_eq!(
        status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&bytes)
    );
    serde_json::from_slice(&bytes).unwrap()
}

async fn first_page(router: &Router, endpoint: &str) -> Vec<Value> {
    let response = call(router, "GET", endpoint, "").await;
    assert_eq!(response.status(), StatusCode::OK);
    let mut stream = response.into_body().into_data_stream();
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        let mut page = Vec::new();
        while let Some(chunk) = stream.next().await {
            let bytes = chunk.unwrap();
            if bytes.as_ref() == b"\n" {
                return page;
            }
            page.push(serde_json::from_slice(&bytes).unwrap());
        }
        panic!("missing feed heartbeat")
    })
    .await
    .unwrap()
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database with workspace migrations"]
async fn archived_clarifications_are_roster_scoped_readonly_and_keep_original_ids() {
    let db = PgPool::connect(&std::env::var("DJ_CONTEST_TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let [contest, staff, user_a, user_b, team_a, team_b, problem] =
        std::array::from_fn::<_, 7, _>(|_| Uuid::now_v7());
    let source = "source-round";
    sqlx::query("INSERT INTO contests(id,external_id,name,public,lifecycle,start_time,start_time_enabled,history_source_contest_id)
                 VALUES($1,$1::text,'Archived fixture',true,'finalized',now()-interval '1 minute',true,$2)")
        .bind(contest).bind(source).execute(&db).await.unwrap();
    sqlx::query("INSERT INTO users(id,username,password_hash,roles) SELECT u,u::text,'fixture','{}' FROM unnest($1::uuid[]) u")
        .bind(vec![staff,user_a,user_b]).execute(&db).await.unwrap();
    for (team, user) in [(team_a, user_a), (team_b, user_b)] {
        sqlx::query("INSERT INTO teams(id,contest_id,user_id,external_id,name) VALUES($1,$2,$3,$1::text,'Mapped team')")
            .bind(team).bind(contest).bind(user).execute(&db).await.unwrap();
    }
    sqlx::query("INSERT INTO problems(id,external_id,name) VALUES($1,$1::text,'Mapped problem')")
        .bind(problem)
        .execute(&db)
        .await
        .unwrap();
    sqlx::query("INSERT INTO contest_problems(contest_id,problem_id,short_name) VALUES($1,$2,'A')")
        .bind(contest)
        .bind(problem)
        .execute(&db)
        .await
        .unwrap();

    for (file, id, from, to, parent, text) in [
        (source, "Q:1", Some(team_a), None, None, "Private question"),
        (
            source,
            "A:1",
            None,
            Some(team_a),
            Some("Q:1"),
            "Private answer",
        ),
        (source, "G:1", None, None, Some("Q:1"), "Broadcast"),
        (
            "different-source",
            "other",
            None,
            None,
            None,
            "Do not merge another archive",
        ),
    ] {
        sqlx::query("INSERT INTO contest_archive_clarifications
           (contest_id,source_contest_id,external_id,from_team_id,to_team_id,reply_external_id,problem_id,text,occurred_at,contest_time,frame)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,now(),'0:00:11.005',$9)")
            .bind(contest).bind(file).bind(id).bind(from).bind(to).bind(parent)
            .bind(problem).bind(text).bind(json!({"id":id,"text":text,"native":"unprojected"}))
            .execute(&db).await.unwrap();
    }
    let app = contest::router(db.clone());
    let as_role = |role, user_id| {
        app.clone().layer(Extension(AuthContext {
            roles: vec![role],
            user_id,
        }))
    };
    let public = as_role(Role::Public, None);
    let first = as_role(Role::Team, Some(user_a));
    let second = as_role(Role::Team, Some(user_b));
    let reader = as_role(Role::ApiReader, Some(staff));
    let admin = as_role(Role::Admin, Some(staff));
    let canonical = format!("/api/ccs/contests/{contest}");
    let collection = format!("{canonical}/clarifications");
    let raw = format!("/api/contests/{contest}/event-feed");
    let notice = get(&public, &collection).await;
    assert_eq!(notice.as_array().unwrap().len(), 1);
    assert_eq!(notice[0]["id"], "G:1");
    assert!(notice[0].get("reply_to_id").is_none());
    assert_eq!(get(&second, &collection).await, notice);
    let own = get(&first, &collection).await;
    assert_eq!(own.as_array().unwrap().len(), 3);
    let question = get(&first, &format!("{collection}/Q%3A1")).await;
    assert_eq!(question["from_team_id"], team_a.to_string());
    assert_eq!(question["problem_id"], problem.to_string());
    assert_eq!(question["contest_time"], "0:00:11.005");
    assert!(question.get("native").is_none());
    let answer = get(&first, &format!("{collection}/A%3A1")).await;
    assert_eq!(answer["to_team_id"], team_a.to_string());
    assert_eq!(answer["reply_to_id"], "Q:1");
    for router in [&public, &second] {
        assert_eq!(
            call(router, "GET", &format!("{collection}/Q%3A1"), "")
                .await
                .status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            call(
                router,
                "GET",
                &format!("{collection}?ids%5B%5D=Q%3A1&ids%5B%5D=G%3A1"),
                ""
            )
            .await
            .status(),
            StatusCode::NOT_FOUND
        );
    }
    assert_eq!(
        get(
            &first,
            &format!("{collection}?ids%5B%5D=Q%3A1&ids%5B%5D=G%3A1")
        )
        .await
        .as_array()
        .unwrap()
        .len(),
        2
    );
    let frames = first_page(&reader, &format!("{canonical}/event-feed?strict=true")).await;
    let clarifications = frames
        .iter()
        .filter(|frame| frame["type"] == "clarifications")
        .collect::<Vec<_>>();
    assert_eq!(clarifications.len(), 3);
    assert!(clarifications
        .iter()
        .any(|frame| frame["id"] == "Q:1" && frame["data"] == question));
    assert!(first_page(&reader, &raw)
        .await
        .iter()
        .all(|item| item["type"] != "clarifications"));
    assert_eq!(
        get(&admin, &format!("{canonical}/access")).await["capabilities"],
        json!([])
    );
    assert_eq!(
        get(&first, &format!("{canonical}/access")).await["capabilities"],
        json!([])
    );
    assert_eq!(
        call(&first, "POST", &collection, r#"{"text":"ghost"}"#)
            .await
            .status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        call(
            &admin,
            "POST",
            &format!("/api/contests/{contest}/clarifications"),
            r#"{"body":"ghost"}"#
        )
        .await
        .status(),
        StatusCode::CONFLICT
    );
    let export = call(
        &admin,
        "GET",
        &format!("/api/contests/{contest}/archive"),
        "",
    )
    .await;
    assert_eq!(export.status(), StatusCode::OK);
    let bytes = to_bytes(export.into_body(), 128 * 1024).await.unwrap();
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let exported: Value =
        serde_json::from_reader(zip.by_name("clarifications.json").unwrap()).unwrap();
    assert_eq!(exported, get(&reader, &collection).await);

    let live: i64 = sqlx::query_scalar("SELECT count(*) FROM clarifications WHERE contest_id=$1")
        .bind(contest)
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(live, 0);
}
