use axum::{body::Body, http::Request, Extension};
use futures_util::StreamExt;
use identity::{AuthContext, Role};
use serde_json::{json, Value};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

#[tokio::test]
#[ignore = "requires a scratch PostgreSQL URL with workspace migrations applied"]
async fn full_event_page_keeps_order_repeated_keys_tombstones_and_resume() {
    let db = PgPool::connect(&std::env::var("DJ_CONTEST_TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let contest = Uuid::now_v7();
    let first = Uuid::now_v7();
    let second = Uuid::now_v7();
    let deleted = Uuid::now_v7();
    let parent = Uuid::now_v7();
    let reply = Uuid::now_v7();
    let author = Uuid::now_v7();
    sqlx::query("INSERT INTO contests(id,external_id,name) VALUES ($1,$2,'Page fixture')")
        .bind(contest)
        .bind(contest.to_string())
        .execute(&db)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO affiliations(id,contest_id,external_id,name)
                 VALUES ($1,$3,'first','First'),($2,$3,'second','Second')",
    )
    .bind(first)
    .bind(second)
    .bind(contest)
    .execute(&db)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO clarifications(id,contest_id,author_id,external_id,reply_to_id,body,published)
                 VALUES ($1,$3,$4,'question',NULL,'Question',true),
                        ($2,$3,$4,'answer',$1,'Answer',true)",
    )
    .bind(parent)
    .bind(reply)
    .bind(contest)
    .bind(author)
    .execute(&db)
    .await
    .unwrap();

    let mut tokens = (0..=503).map(|_| Uuid::now_v7()).collect::<Vec<_>>();
    tokens.sort_unstable();
    let events = (0..tokens.len())
        .map(|index| match index {
            0 | 503 => ("contests", contest, "update"),
            1 | 501 => ("clarifications", parent, "create"),
            2 => ("clarifications", reply, "create"),
            500 => ("organizations", deleted, "delete"),
            3 | 502 => ("organizations", second, "update"),
            _ => ("organizations", first, "update"),
        })
        .collect::<Vec<_>>();
    let mut insert = sqlx::QueryBuilder::new(
        "INSERT INTO events(id,contest_id,entity_type,entity_id,op,payload) ",
    );
    insert.push_values(
        tokens.iter().zip(events),
        |mut row, (token, (kind, key, op))| {
            row.push_bind(*token)
                .push_bind(contest)
                .push_bind(kind)
                .push_bind(key)
                .push_bind(op)
                .push_bind(json!({}));
        },
    );
    insert.build().execute(&db).await.unwrap();

    let app = contest::router(db.clone()).layer(Extension(AuthContext {
        user_id: Some(author),
        roles: vec![Role::Jury],
    }));
    let fetch = |since: Uuid, strict: bool| {
        let app = app.clone();
        async move {
            let response = app
                .oneshot(
                    Request::get(format!(
                    "/api/ccs/contests/{contest}/event-feed?since_token={since}&strict={strict}"
                ))
                    .body(Body::empty())
                    .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), 200);
            let mut stream = response.into_body().into_data_stream();
            tokio::time::timeout(std::time::Duration::from_secs(15), async {
                let mut frames = Vec::new();
                while let Some(chunk) = stream.next().await {
                    let chunk = chunk.unwrap();
                    if chunk.as_ref() == b"\n" {
                        return frames;
                    }
                    frames.push(serde_json::from_slice::<Value>(&chunk).unwrap());
                }
                panic!("feed closed without heartbeat");
            })
            .await
            .unwrap()
        }
    };
    let all = fetch(tokens[0], false).await;
    assert_eq!(all.len(), 503);
    for (frame, token) in all.iter().zip(&tokens[1..]) {
        assert_eq!(frame["token"], token.to_string());
        assert!(frame["time"].is_string());
    }
    assert_eq!(all[0]["id"], "question");
    assert_eq!(all[1]["id"], "answer");
    assert_eq!(all[1]["data"]["reply_to_id"], "question");
    assert_eq!(all[2]["data"]["name"], "Second");
    assert_eq!(all[3]["data"]["name"], "First");
    assert_eq!(all[497]["data"], all[3]["data"]);
    assert_eq!(all[499]["id"], deleted.to_string());
    assert!(all[499]["data"].is_null());

    let resumed = fetch(tokens[500], true).await;
    assert_eq!(resumed.len(), 3);
    for (mut extended, strict) in all[500..].iter().cloned().zip(resumed) {
        extended.as_object_mut().unwrap().remove("time");
        assert_eq!(extended, strict);
    }

    for statement in [
        "DELETE FROM events WHERE contest_id=$1",
        "DELETE FROM clarifications WHERE contest_id=$1",
        "DELETE FROM affiliations WHERE contest_id=$1",
        "DELETE FROM contests WHERE id=$1",
    ] {
        sqlx::query(statement)
            .bind(contest)
            .execute(&db)
            .await
            .unwrap();
    }
}
