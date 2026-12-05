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
use std::io::{Cursor, Read};
use tower::ServiceExt;
use uuid::Uuid;

async fn call(app: &Router, method: &str, path: &str, body: Body) -> Response {
    app.clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header("content-type", "application/json")
                .body(body)
                .unwrap(),
        )
        .await
        .unwrap()
}

async fn document(response: Response, expected: StatusCode) -> Value {
    let status = response.status();
    let data = to_bytes(response.into_body(), 128 * 1024).await.unwrap();
    assert_eq!(status, expected, "{}", String::from_utf8_lossy(&data));
    serde_json::from_slice(&data).unwrap()
}

async fn get(app: &Router, path: &str) -> Value {
    document(call(app, "GET", path, Body::empty()).await, StatusCode::OK).await
}

async fn send(app: &Router, path: &str, body: Value) -> String {
    let record = document(
        call(app, "POST", path, Body::from(body.to_string())).await,
        StatusCode::CREATED,
    )
    .await;
    assert!(record.get("from_team").is_none());
    record["id"].as_str().unwrap().to_owned()
}

async fn page(response: Response) -> Vec<Value> {
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "application/x-ndjson");
    let mut stream = response.into_body().into_data_stream();
    let mut frames = Vec::new();
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.unwrap();
            if chunk.as_ref() == b"\n" {
                return frames;
            }
            frames.push(serde_json::from_slice(&chunk).unwrap());
        }
        panic!("missing CCS heartbeat")
    })
    .await
    .unwrap()
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL URL with workspace migrations applied"]
async fn canonical_clarifications_scope_and_project_owner_records() {
    let db = PgPool::connect(&std::env::var("DJ_CONTEST_TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let [contest, staff, user_a, user_b, next_owner, team_a, team_b, legacy] =
        std::array::from_fn::<_, 8, _>(|_| Uuid::now_v7());
    sqlx::query(
        "INSERT INTO contests (id,external_id,name,lifecycle,public,start_time,start_time_enabled)
         VALUES ($1,$1::text,'Clars fixture','started',true,now()+interval '1 minute',true)",
    )
    .bind(contest)
    .execute(&db)
    .await
    .unwrap();
    sqlx::query("INSERT INTO users(id,username,password_hash,roles) SELECT u,u::text,'fixture','{}' FROM unnest($1::uuid[]) u")
        .bind(vec![staff,user_a,user_b,next_owner]).execute(&db).await.unwrap();
    for (id, user) in [(team_a, user_a), (team_b, user_b)] {
        sqlx::query("INSERT INTO teams(id,contest_id,user_id,external_id,name) VALUES($1,$2,$3,$1::text,'Team')")
            .bind(id).bind(contest).bind(user).execute(&db).await.unwrap();
    }
    sqlx::query("INSERT INTO clarifications (id,contest_id,team_id,author_id,body) VALUES ($1,$2,$3,$4,'Historical private question with unknown direction')")
        .bind(legacy).bind(contest).bind(team_a).bind(user_a).execute(&db).await.unwrap();

    let app = contest::router(db.clone());
    let role = |user, role| {
        app.clone().layer(Extension(AuthContext {
            user_id: Some(user),
            roles: vec![role],
        }))
    };
    let jury = role(staff, Role::Jury);
    let api_reader = role(staff, Role::ApiReader);
    let first = role(user_a, Role::Team);
    let other = role(user_b, Role::Team);
    let next = role(next_owner, Role::Team);
    let public = app.clone().layer(Extension(AuthContext::anonymous()));
    let core = format!("/api/contests/{contest}");
    let source = format!("{core}/clarifications");
    let canonical = format!("/api/ccs/contests/{contest}");
    let collection = format!("{canonical}/clarifications");
    let item = |id: &str| format!("{collection}/{id}");
    let question = send(
        &first,
        &source,
        json!({"body":"Question from A","published":true}),
    )
    .await;
    let other_question = send(&other, &source, json!({"body":"Question from B"})).await;
    let staff_note = send(&jury, &source, json!({"body":"Unpublished note"})).await;
    let broadcast = send(
        &jury,
        &source,
        json!({"body":"Published notice","published":true,"reply_to_id":question}),
    )
    .await;
    let watermark: Uuid =
        sqlx::query_scalar("SELECT id FROM events WHERE contest_id=$1 ORDER BY id DESC LIMIT 1")
            .bind(contest)
            .fetch_one(&db)
            .await
            .unwrap();
    let reply = send(
        &jury,
        &source,
        json!({"body":"Private answer to A","reply_to_id":question}),
    )
    .await;
    assert_eq!(
        call(
            &jury,
            "POST",
            &format!("{source}/{question}/claim"),
            Body::empty()
        )
        .await
        .status(),
        StatusCode::NO_CONTENT
    );
    let question_record = get(&api_reader, &item(&question)).await;
    assert_eq!(question_record["text"], "Question from A");
    assert_eq!(question_record["from_team_id"], team_a.to_string());
    assert!(question_record["contest_time"]
        .as_str()
        .unwrap()
        .starts_with('-'));
    assert!(question_record.get("author_id").is_none());
    assert!(question_record.get("claim_user_id").is_none());
    let reply_record = get(&first, &item(&reply)).await;
    assert_eq!(reply_record["to_team_id"], team_a.to_string());
    assert_eq!(reply_record["reply_to_id"], question);
    assert_eq!(get(&other, &collection).await.as_array().unwrap().len(), 2);
    assert_eq!(
        get(&api_reader, &collection)
            .await
            .as_array()
            .unwrap()
            .len(),
        6
    );
    let general = get(&public, &collection).await;
    assert_eq!(general.as_array().unwrap().len(), 1);
    assert_eq!(general[0]["id"], broadcast);
    assert!(general[0].get("reply_to_id").is_none());
    for id in [
        &question,
        &other_question,
        &staff_note,
        &reply,
        &legacy.to_string(),
    ] {
        assert_eq!(
            call(&public, "GET", &item(id), Body::empty())
                .await
                .status(),
            StatusCode::NOT_FOUND
        );
    }
    assert_eq!(
        call(&other, "GET", &item(&question), Body::empty())
            .await
            .status(),
        StatusCode::NOT_FOUND
    );

    let same = get(
        &first,
        &format!("{collection}?ids%5B%5D={question}&ids%5B%5D={question}"),
    )
    .await;
    assert_eq!(same, json!([question_record]));
    assert_eq!(
        get(
            &first,
            &format!("{collection}?from_team_id={team_a}&to_team_id=")
        )
        .await,
        same
    );
    assert_eq!(
        call(
            &public,
            "GET",
            &format!("{collection}?ids%5B%5D={broadcast}&ids%5B%5D={reply}"),
            Body::empty()
        )
        .await
        .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        get(&public, &format!("{collection}?from_team_id={team_a}")).await,
        json!([])
    );

    let strict = format!("{canonical}/event-feed?strict=true&since_token={watermark}");
    let updates = page(call(&api_reader, "GET", &strict, Body::empty()).await).await;
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0]["type"], "clarifications");
    assert_eq!(updates[0]["data"], reply_record);
    assert!(updates[0].get("time").is_none());
    let full = page(
        call(
            &api_reader,
            "GET",
            &format!("{canonical}/event-feed?strict=true"),
            Body::empty(),
        )
        .await,
    )
    .await;
    assert!(full
        .iter()
        .any(|note| note["type"] == "clarifications" && note["data"] == question_record));
    for reader in [&public, &other] {
        let status = call(reader, "GET", &strict, Body::empty()).await.status();
        assert!(matches!(
            status,
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
        ));
    }
    let raw = page(call(&jury, "GET", &format!("{core}/event-feed"), Body::empty()).await).await;
    assert!(raw.iter().all(|note| note["type"] != "clarifications"));

    let public_legacy_reply = send(
        &jury,
        &source,
        json!({"body":"Public legacy response","published":true,"reply_to_id":legacy}),
    ).await;
    let archive_url = format!("{core}/archive");
    for reader in [&public, &first, &api_reader] {
        let status = call(reader, "GET", &archive_url, Body::empty()).await.status();
        assert!(matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN));
    }
    let canonical_question = "native-question-A";
    sqlx::query("UPDATE clarifications SET external_id=$2 WHERE id=$1")
        .bind(Uuid::parse_str(&question).unwrap())
        .bind(canonical_question)
        .execute(&db)
        .await
        .unwrap();
    let exported_question = get(&api_reader, &item(canonical_question)).await;
    let exported_reply = get(&api_reader, &item(&reply)).await;
    let exported_notice = get(&api_reader, &item(&broadcast)).await;
    assert_eq!(exported_reply["reply_to_id"], canonical_question);
    assert_eq!(exported_notice["reply_to_id"], canonical_question);
    let archive = call(&jury, "GET", &archive_url, Body::empty()).await;
    assert_eq!(archive.status(), StatusCode::OK);
    let archive = to_bytes(archive.into_body(), 128 * 1024).await.unwrap();
    let mut zip = zip::ZipArchive::new(Cursor::new(archive)).unwrap();
    let records: Vec<Value> =
        serde_json::from_reader(zip.by_name("clarifications.json").unwrap()).unwrap();
    assert_eq!(records.len(), 5);
    for record in [&exported_question, &exported_reply, &exported_notice] {
        assert!(records.contains(record));
    }
    assert!(records.iter().any(|record| record["id"] == other_question));
    assert!(records.iter().any(|record| record["id"] == public_legacy_reply
        && record.get("reply_to_id").is_none()));
    let mut exported = String::new();
    zip.by_name("event-feed.ndjson")
        .unwrap()
        .read_to_string(&mut exported)
        .unwrap();
    let clar_frames = exported
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|frame| frame["type"] == "clarifications")
        .collect::<Vec<_>>();
    assert_eq!(clar_frames.len(), records.len());
    for (frame, record) in clar_frames.iter().zip(&records) {
        assert_eq!(frame["id"], record["id"]);
        assert_eq!(&frame["data"], record);
    }
    assert!(!exported.contains("Unpublished note"));
    assert!(!exported.contains("Historical private question with unknown direction"));

    sqlx::query("UPDATE teams SET user_id=$2 WHERE id=$1")
        .bind(team_a)
        .bind(next_owner)
        .execute(&db)
        .await
        .unwrap();
    assert_eq!(
        call(&first, "GET", &item(canonical_question), Body::empty())
            .await
            .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(get(&next, &item(canonical_question)).await, exported_question);
    let historic = get(&next, &item(&legacy.to_string())).await;
    assert!(historic.get("from_team_id").is_none());
    assert!(historic.get("to_team_id").is_none());
    // The pinned writer API is distinct from both the web jury and API reader.
    let writer = role(staff, Role::ApiWriter);
    let admin = role(staff, Role::Admin);
    assert_eq!(
        get(&next, &format!("{canonical}/access")).await["capabilities"],
        json!(["team_clar"])
    );
    assert_eq!(
        get(&admin, &format!("{canonical}/access")).await["capabilities"],
        json!(["admin_clar"])
    );
    for read_only in [&jury, &api_reader] {
        assert_eq!(
            call(
                read_only,
                "POST",
                &collection,
                Body::from(r#"{"text":"denied"}"#)
            )
            .await
            .status(),
            StatusCode::FORBIDDEN
        );
    }

    let native_boundary = "native-clars-fixture";
    let native_form = format!(
        "--{native_boundary}\r\nContent-Disposition: form-data; name=\"text\"\r\n\r\nNative question\r\n--{native_boundary}\r\nContent-Disposition: form-data; name=\"fromTeamId\"\r\n\r\n{team_a}\r\n--{native_boundary}--\r\n"
    );
    let response = next
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(&collection)
                .header(
                    "content-type",
                    format!("multipart/form-data; boundary={native_boundary}"),
                )
                .body(Body::from(native_form))
                .unwrap(),
        )
        .await
        .unwrap();
    let location = response.headers()["location"].to_str().unwrap().to_owned();
    let native = document(response, StatusCode::OK).await;
    assert_eq!(native["from_team_id"], team_a.to_string());
    assert_eq!(location, item(native["id"].as_str().unwrap()));
    assert_eq!(get(&next, &location).await, native);
    assert_eq!(
        call(&public, "GET", &location, Body::empty())
            .await
            .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(
            &other,
            "POST",
            &collection,
            Body::from(
                json!({"text":"private parent attempt","reply_to_id":native["id"]}).to_string()
            )
        )
        .await
        .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(
            &other,
            "POST",
            &collection,
            Body::from(json!({"text":"impersonation","from_team_id":team_a}).to_string())
        )
        .await
        .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        call(
            &next,
            "PUT",
            &item("cannot-create"),
            Body::from(r#"{"id":"cannot-create","text":"denied"}"#)
        )
        .await
        .status(),
        StatusCode::FORBIDDEN
    );

    let issued = "portable.answer:1";
    let writer_time = "2026-08-12T03:04:05.123Z";
    let opaque_path = item(issued);
    let watermark: Uuid =
        sqlx::query_scalar("SELECT id FROM events WHERE contest_id=$1 ORDER BY id DESC LIMIT 1")
            .bind(contest)
            .fetch_one(&db)
            .await
            .unwrap();
    let data = json!({"id":issued,"text":"Imported private reply","to_team_id":team_a,
        "time":writer_time,"reply_to_id":native["id"]});
    let response = call(&writer, "PUT", &opaque_path, Body::from(data.to_string())).await;
    assert_eq!(response.headers()["location"], opaque_path);
    let saved = document(response, StatusCode::CREATED).await;
    assert_eq!(saved["id"], issued);
    assert_eq!(saved["time"], writer_time);
    assert_eq!(saved["reply_to_id"], native["id"]);
    assert_eq!(saved["to_team_id"], team_a.to_string());
    assert_eq!(get(&next, &opaque_path).await, saved);
    let duplicate = call(&writer, "PUT", &opaque_path, Body::from(data.to_string())).await;
    assert_eq!(duplicate.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        call(&writer, "PUT", &item("wrong"), Body::from(data.to_string()))
            .await
            .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        call(&other, "GET", &opaque_path, Body::empty())
            .await
            .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        get(
            &next,
            &format!("{collection}?ids%5B%5D=portable.answer%3A1")
        )
        .await,
        json!([saved])
    );

    let after = page(
        call(
            &api_reader,
            "GET",
            &format!("{canonical}/event-feed?strict=true&since_token={watermark}"),
            Body::empty(),
        )
        .await,
    )
    .await;
    assert_eq!(after.len(), 1);
    assert_eq!(after[0]["id"], issued);
    assert_eq!(after[0]["data"], saved);
    let follow_up = document(
        call(
            &next,
            "POST",
            &collection,
            Body::from(
                json!({
                    "text":"Replying to the opaque external ID","reply_to_id":issued
                })
                .to_string(),
            ),
        )
        .await,
        StatusCode::CREATED,
    )
    .await;
    assert_eq!(follow_up["reply_to_id"], issued);

    let portable = "native.put-opaque";
    let native_fields = [
        ("text", "Native writer reply"),
        ("id", portable),
        ("toTeamId", &team_a.to_string()),
        ("replyToId", issued),
        ("problemId", ""),
    ];
    let mut form = native_fields.into_iter().map(|(key,value)|
        format!("--{native_boundary}\r\nContent-Disposition: form-data; name=\"{key}\"\r\n\r\n{value}\r\n")
    ).collect::<String>();
    form.push_str(&format!("--{native_boundary}--\r\n"));
    let response = writer
        .clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri(item(portable))
                .header(
                    "content-type",
                    format!("multipart/form-data; boundary={native_boundary}"),
                )
                .body(Body::from(form))
                .unwrap(),
        )
        .await
        .unwrap();
    let created = document(response, StatusCode::OK).await;
    assert_eq!(created["id"], portable);
    assert_eq!(created["to_team_id"], team_a.to_string());
    assert_eq!(created["reply_to_id"], issued);
    assert_eq!(
        call(&public, "GET", &item(portable), Body::empty())
            .await
            .status(),
        StatusCode::NOT_FOUND
    );
}
