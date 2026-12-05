use axum::{
    body::{to_bytes, Body, BodyDataStream},
    http::{Request, StatusCode},
    Extension, Router,
};
use chrono::{DateTime, TimeDelta, Timelike, Utc};
use futures_util::StreamExt;
use identity::{AuthContext, Role};
use serde_json::{json, Value};
use sqlx::PgPool;
use std::time::Duration;
use tower::ServiceExt;
use uuid::Uuid;

async fn get(app: &Router, path: &str) -> axum::response::Response {
    let reply = app
        .clone()
        .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(reply.status(), StatusCode::OK, "{path}");
    reply
}

async fn json(app: &Router, path: &str) -> Value {
    let data = to_bytes(get(app, path).await.into_body(), 64 * 1024)
        .await
        .unwrap();
    serde_json::from_slice(&data).unwrap()
}

struct Feed {
    body: BodyDataStream,
    pending: String,
}

impl Feed {
    async fn open(app: &Router, path: &str) -> Self {
        let response = get(app, path).await;
        assert_eq!(response.headers()["content-type"], "application/x-ndjson");
        Self {
            body: response.into_body().into_data_stream(),
            pending: String::new(),
        }
    }

    async fn page(&mut self) -> Vec<Value> {
        let mut frames = Vec::new();
        loop {
            if let Some(end) = self.pending.find('\n') {
                let line: String = self.pending.drain(..=end).collect();
                if line == "\n" {
                    return frames;
                }
                frames.push(serde_json::from_str(&line).unwrap());
            } else {
                let chunk = self.body.next().await.expect("feed closed").unwrap();
                self.pending.push_str(std::str::from_utf8(&chunk).unwrap());
            }
        }
    }

    async fn through_end(&mut self) -> Vec<Value> {
        let mut states = Vec::new();
        loop {
            states.extend(
                self.page()
                    .await
                    .into_iter()
                    .filter(|frame| frame["type"] == "state"),
            );
            if states.iter().any(|frame| !frame["data"]["ended"].is_null()) {
                return states;
            }
        }
    }
}

#[tokio::test]
#[ignore = "requires a scratch PostgreSQL URL with workspace migrations applied"]
async fn scheduled_state_is_durable_for_joined_and_resuming_feeds() {
    let db = PgPool::connect(&std::env::var("DJ_CONTEST_TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let contest = Uuid::now_v7();
    let seed = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO contests
            (id,external_id,name,lifecycle,public,start_time_enabled,start_time)
         VALUES($1,$2,'Scheduled CCS fixture','active',true,false,now()-interval '1 day')",
    )
    .bind(contest)
    .bind(contest.to_string())
    .execute(&db)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO events(id,contest_id,entity_type,entity_id,op,payload)
         VALUES($1,$2,'contests',$2,'create','{}')",
    )
    .bind(seed)
    .bind(contest)
    .execute(&db)
    .await
    .unwrap();

    let app = contest::router(db.clone()).layer(Extension(AuthContext {
        user_id: Some(Uuid::now_v7()),
        roles: vec![Role::Jury],
    }));
    let base = format!("/api/ccs/contests/{contest}");
    let state_path = format!("{base}/state");
    let feed_path = |cursor: Uuid| format!("{base}/event-feed?strict=true&since_token={cursor}");
    let empty = json(&app, &state_path).await;
    for field in ["started", "frozen", "ended", "thawed", "finalized"] {
        assert!(empty.get(field).unwrap().is_null());
    }

    tokio::time::timeout(Duration::from_secs(20), async {
        let initial_path = feed_path(seed);
        let (mut left, mut right) = tokio::join!(
            Feed::open(&app, &initial_path),
            Feed::open(&app, &initial_path),
        );
        let (left_before, right_before) = tokio::join!(left.page(), right.page());
        assert!(left_before.is_empty());
        assert!(right_before.is_empty());

        // The original date is a disabled/pending start. Activate a replacement
        // schedule through the actual contest config endpoint while both feeds are open.
        let start = Utc::now().with_nanosecond(0).unwrap() + TimeDelta::seconds(4);
        let freeze = start + TimeDelta::seconds(2);
        let end = start + TimeDelta::seconds(4);
        let reply = app
            .clone()
            .oneshot(
                Request::put(format!("/api/contests/{contest}"))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({
                            "external_id": contest, "name": "Scheduled CCS fixture",
                            "public": true, "start_time_enabled": true,
                            "start_time": start, "freeze_time": freeze, "end_time": end
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(reply.status(), StatusCode::OK);
        assert_eq!(json(&app, &state_path).await, empty);
        let (from_left, from_right) = tokio::join!(left.through_end(), right.through_end());
        assert_eq!(from_left, from_right);
        assert_eq!(from_left.len(), 3, "{from_left:#?}");

        let mut expected = empty;
        let mut cursor = seed;
        let mut tokens = Vec::new();
        for (frame, (field, at)) in
            from_left
                .iter()
                .zip([("started", start), ("frozen", freeze), ("ended", end)])
        {
            assert_eq!(frame.get("id"), Some(&Value::Null));
            assert!(frame.get("time").is_none());
            let token = Uuid::parse_str(frame["token"].as_str().unwrap()).unwrap();
            assert_eq!(token.get_version_num(), 7);
            assert!(token > cursor);
            cursor = token;
            tokens.push(token);
            let timestamp: DateTime<Utc> =
                serde_json::from_value(frame["data"][field].clone()).unwrap();
            assert_eq!(timestamp, at);
            expected[field] = frame["data"][field].clone();
            assert_eq!(frame["data"], expected);
        }
        assert_eq!(json(&app, &state_path).await, expected);
        assert_eq!(
            json(&app, &format!("{base}/scoreboard")).await["state"],
            expected
        );

        // Reconnecting after the start must replay the original payloads and cursors, once.
        let mut resumed = Feed::open(&app, &feed_path(tokens[0])).await;
        assert_eq!(resumed.page().await, from_left[1..]);
        let mut at_tail = Feed::open(&app, &feed_path(tokens[2])).await;
        assert!(at_tail.page().await.is_empty());
        let mut fresh = Feed::open(&app, &format!("{base}/event-feed?strict=true")).await;
        let snapshot = fresh.page().await;
        let states: Vec<_> = snapshot
            .iter()
            .filter(|value| value["type"] == "state")
            .collect();
        assert_eq!(states.len(), 1);
        assert_eq!(states[0]["data"], expected);
    })
    .await
    .expect("scheduled CCS state stream did not reach the end");

    sqlx::query("DELETE FROM events WHERE contest_id=$1")
        .bind(contest)
        .execute(&db)
        .await
        .unwrap();
    sqlx::query("DELETE FROM contests WHERE id=$1")
        .bind(contest)
        .execute(&db)
        .await
        .unwrap();
}
