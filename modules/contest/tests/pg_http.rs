use axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
    Extension, Router,
};
use identity::{AuthContext, Role};
use serde_json::{json, Value};
use sqlx::PgPool;
use std::io::{Cursor, Read, Write};
use tower::ServiceExt;
use uuid::Uuid;

async fn request(
    app: Router,
    method: &str,
    uri: &str,
    content_type: &str,
    body: impl Into<Body>,
) -> (StatusCode, Vec<u8>) {
    let response = app
        .oneshot(
            Request::builder()
                .method(method)
                .uri(uri)
                .header("content-type", content_type)
                .body(body.into())
                .unwrap(),
        )
        .await
        .unwrap();
    (
        response.status(),
        to_bytes(response.into_body(), 256 * 1024)
            .await
            .unwrap()
            .to_vec(),
    )
}

#[tokio::test]
#[ignore = "requires a scratch PostgreSQL URL with workspace migrations applied"]
async fn contest_roster_visibility_and_print_queue() {
    let db = PgPool::connect(&std::env::var("DJ_CONTEST_TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let identity = identity::Identity::new(db.clone(), [42; 32]).unwrap();
    let user = identity
        .bootstrap_admin(
            "contest-test-admin".into(),
            "strong-test-admin-password-2026".into(),
        )
        .await
        .unwrap()
        .unwrap()
        .id;
    let app = contest::router(db.clone()).layer(Extension(identity));
    let as_role = |role| {
        app.clone().layer(Extension(AuthContext {
            user_id: Some(user),
            roles: vec![role],
        }))
    };
    let jury = as_role(Role::Jury);
    let admin = as_role(Role::Admin);
    let printer = as_role(Role::Print);
    let anonymous = app.clone().layer(Extension(AuthContext::anonymous()));
    let external_id = Uuid::now_v7();
    let now = chrono::Utc::now();
    let config = json!({"external_id":external_id,"name":"Test contest","public":true,"start_time":now-chrono::Duration::hours(1),"end_time":now+chrono::Duration::hours(1),"start_time_enabled":true});
    let (status, body) = request(
        jury.clone(),
        "POST",
        "/api/contests",
        "application/json",
        config.to_string(),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "{}",
        String::from_utf8_lossy(&body)
    );
    let c: Value = serde_json::from_slice(&body).unwrap();
    let path = format!("/api/contests/{}", c["id"].as_str().unwrap());

    // A published draft isn't discoverable until Activate.
    let (status, _) = request(anonymous.clone(), "GET", &path, "application/json", "").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = request(
        jury.clone(),
        "POST",
        &format!("{path}/lifecycle"),
        "application/json",
        json!({"action":"activate"}).to_string(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _) = request(
        jury.clone(),
        "POST",
        &format!("{path}/groups.tsv"),
        "text/plain",
        "File_Version\t1\n1\tOfficial\n",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let roster = "File_Version\t2\nalpha\t42\t1\tAlpha\tUniversity\tUNI\tCHN\tU\n";
    let (status, body) = request(
        jury.clone(),
        "POST",
        &format!("{path}/teams.tsv"),
        "text/plain",
        roster,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    let (status, body) = request(
        jury.clone(),
        "GET",
        &format!("{path}/teams.tsv"),
        "text/plain",
        "",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, roster.as_bytes());
    let (status, body) = request(
        admin,
        "POST",
        &format!("{path}/accounts.tsv"),
        "text/plain",
        "accounts\t1\nteam\tAlpha\talpha\tcontest-team-password\n",
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "{}",
        String::from_utf8_lossy(&body)
    );
    let records: Value = serde_json::from_slice(&body).unwrap();
    let account = Uuid::parse_str(records[0]["user"]["id"].as_str().unwrap()).unwrap();
    let team = app.clone().layer(Extension(AuthContext {
        user_id: Some(account),
        roles: vec![Role::Team],
    }));
    let contest = Uuid::parse_str(c["id"].as_str().unwrap()).unwrap();
    let team_id: Uuid =
        sqlx::query_scalar("SELECT id FROM teams WHERE contest_id=$1 AND user_id=$2")
            .bind(contest)
            .bind(account)
            .fetch_one(&db)
            .await
            .unwrap();
    let mut roster_read = std::collections::BTreeMap::new();
    for kind in ["affiliations", "categories", "teams"] {
        let (status, body) = request(jury.clone(), "GET", &format!("{path}/{kind}"), "", "").await;
        assert_eq!(status, StatusCode::OK);
        let rows: Vec<Value> = serde_json::from_slice(&body).unwrap();
        roster_read.insert(kind, rows);
    }
    let displayed = &roster_read["teams"][0];
    assert_eq!(displayed["user_id"], account.to_string());
    assert_eq!(displayed["source_id"], "42");
    assert_eq!(displayed["category_id"], roster_read["categories"][0]["id"]);
    assert_eq!(
        displayed["affiliation_id"],
        roster_read["affiliations"][0]["id"]
    );
    assert_eq!(roster_read["affiliations"][0]["country"], "CHN");
    let problem = Uuid::now_v7();
    let version = Uuid::now_v7();
    let language = Uuid::now_v7();
    let submission = Uuid::now_v7();
    let judging = Uuid::now_v7();
    sqlx::query("INSERT INTO problems(id,external_id,name) VALUES($1,$2,'Problem A')")
        .bind(problem)
        .bind(problem.to_string())
        .execute(&db)
        .await
        .unwrap();
    sqlx::query("INSERT INTO problem_versions(id,problem_id,manifest_hash,limits,validation_mode,testcases) VALUES($1,$2,'manifest','{}','default','[]')").bind(version).bind(problem).execute(&db).await.unwrap();
    sqlx::query("INSERT INTO languages(id,name,extensions,compile_exec_hash) VALUES($1,$2,array['cpp'],'compiler')").bind(language).bind(language.to_string()).execute(&db).await.unwrap();
    sqlx::query("INSERT INTO contest_problems(contest_id,problem_id,short_name) VALUES($1,$2,'A')")
        .bind(contest)
        .bind(problem)
        .execute(&db)
        .await
        .unwrap();
    sqlx::query("INSERT INTO submissions(id,contest_id,problem_id,problem_version_id,team_id,user_id,language_id,files_manifest) VALUES($1,$2,$3,$4,$5,$6,$7,'[]')").bind(submission).bind(contest).bind(problem).bind(version).bind(team_id).bind(account).bind(language).execute(&db).await.unwrap();
    sqlx::query("INSERT INTO judgings(id,submission_id,verdict,status,finished_at) VALUES($1,$2,'AC','done',now())").bind(judging).bind(submission).execute(&db).await.unwrap();
    sqlx::query("UPDATE submissions SET active_judging_id=$2 WHERE id=$1")
        .bind(submission)
        .bind(judging)
        .execute(&db)
        .await
        .unwrap();
    let source_reader = contest::ArchiveSources::new(move |id, ids, _| async move {
        assert_eq!(id, contest);
        assert_eq!(ids, [submission]);
        Ok(vec![(
            submission,
            vec![
                ("main.cc".into(), b"int main() {}".to_vec()),
                ("data.h".into(), vec![0, 255, 42]),
            ],
        )])
    });
    let source_url = format!("{path}/archive?include_sources=true");
    let (status, _) = request(as_role(Role::Team), "GET", &source_url, "", "").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = request(jury.clone(), "GET", &source_url, "", "").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    let (status, bytes) = request(
        jury.clone().layer(Extension(source_reader)),
        "GET",
        &source_url,
        "",
        "",
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&bytes)
    );
    let mut bundle = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let attachment_path = format!("submissions/{submission}/submission.zip");
    let expected_ref = json!([{"href":format!("https://archive.invalid/{attachment_path}"),"filename":"submission.zip","mime":"application/zip"}]);
    let submissions: Value =
        serde_json::from_reader(bundle.by_name("submissions.json").unwrap()).unwrap();
    assert_eq!(submissions[0]["files"], expected_ref);
    let mut feed = String::new();
    bundle
        .by_name("event-feed.ndjson")
        .unwrap()
        .read_to_string(&mut feed)
        .unwrap();
    let submission_event = feed
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|frame| frame["type"] == "submissions")
        .unwrap();
    assert_eq!(submission_event["data"]["files"], expected_ref);
    let mut inner_zip = Vec::new();
    bundle
        .by_name(&attachment_path)
        .unwrap()
        .read_to_end(&mut inner_zip)
        .unwrap();
    let mut inner = zip::ZipArchive::new(Cursor::new(inner_zip)).unwrap();
    let mut second_source = Vec::new();
    assert_eq!(inner.by_index(0).unwrap().name(), "main.cc");
    let mut data = inner.by_index(1).unwrap();
    assert_eq!(data.name(), "data.h");
    data.read_to_end(&mut second_source).unwrap();
    assert_eq!(second_source, [0, 255, 42]);
    let remote =
        r#"{"type":"judgements","id":"j","data":{"submission_id":"src","judgement_type_id":"WA"}}"#;
    let payload = json!({"event_feed":remote,"submission_ids":{"src":submission},"team_ids":{"team-src":team_id},"external_board":[{"team_id":"team-src","rank":1,"num_solved":0,"total_time":0}]});
    let (status, body) = request(
        jury.clone(),
        "POST",
        &format!("{path}/shadow-differences"),
        "application/json",
        payload.to_string(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    let diff: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(diff["verdicts"][0]["local_verdict"], "AC");
    assert_eq!(diff["verdicts"][0]["external_verdict"], "WA");
    assert_eq!(diff["scores"][0]["local_solved"], 1);
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, text) in [
        ("api.json", json!({"version":"2022-07"}).to_string()),
        ("contest.json", json!({"id":"source-contest","name":"Existing remote contest","start_time":"2026-11-01T09:00:00Z","duration":"5:00:00.000","scoreboard_freeze_duration":"1:00:00.000","penalty_time":20}).to_string()),
        ("event-feed.ndjson", [
            json!({"token":"1","type":"contest","id":null,"data":{"id":"source-contest"}}),
            json!({"token":"2","type":"judgements","id":"j","data":{"id":"j","submission_id":"src","judgement_type_id":"AC","start_time":"2026-11-01T09:01:01Z","end_time":"2026-11-01T09:01:02Z"}}),
            json!({"token":"3","type":"judgements","id":"j","data":{"id":"j","submission_id":"src","judgement_type_id":"WA","start_time":"2026-11-01T09:01:01Z","end_time":"2026-11-01T09:01:03Z"}}),
        ].into_iter().map(|frame| format!("{frame}\n")).collect::<String>()),
        ("scoreboard.json", json!({"rows":[{"team_id":"team-src","rank":1,"score":{"num_solved":0,"total_time":0}}]}).to_string()),
    ] {
        zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    let archive = zip.finish().unwrap().into_inner();
    let boundary = format!("archive-{}", Uuid::now_v7());
    let mut form = Vec::new();
    write!(&mut form, "--{boundary}\r\nContent-Disposition: form-data; name=\"mapping\"\r\n\r\n{}\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"archive\"; filename=\"contest.zip\"\r\nContent-Type: application/zip\r\n\r\n", json!({"submission_ids":{"src":submission},"team_ids":{"team-src":team_id}})).unwrap();
    form.extend_from_slice(&archive);
    write!(&mut form, "\r\n--{boundary}--\r\n").unwrap();
    let (status, body) = request(
        jury.clone(),
        "POST",
        &format!("{path}/shadow-differences/archive"),
        &format!("multipart/form-data; boundary={boundary}"),
        form,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    assert_eq!(serde_json::from_slice::<Value>(&body).unwrap(), diff);
    let active: Uuid = sqlx::query_scalar("SELECT active_judging_id FROM submissions WHERE id=$1")
        .bind(submission)
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(active, judging);
    let mock=axum::Router::new()
        .route("/upstream/contests/p/event-feed",axum::routing::get(||async{
            ([("content-type","application/x-ndjson")], r#"{"type":"judgements","id":"j","data":{"submission_id":"src","judgement_type_id":"WA"}}"#.to_owned()+"\n")
        }))
        .route("/upstream/contests/p/scoreboard",axum::routing::get(||async{
            axum::Json(json!({"rows":[{"team_id":"team-src","rank":1,"score":{"num_solved":0,"total_time":0}}]}))
        }));
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/upstream/", socket.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(socket, mock).await.unwrap() });
    let shadow = contest::ShadowUpstream::new(&base, None).unwrap();
    let follow = app
        .clone()
        .layer(Extension(shadow))
        .layer(Extension(AuthContext {
            user_id: Some(user),
            roles: vec![Role::Jury],
        }));
    let payload = json!({"external_contest":"p","submission_ids":{"src":submission},"team_ids":{"team-src":team_id}});
    let (status, body) = request(
        follow,
        "POST",
        &format!("{path}/shadow-live"),
        "application/json",
        payload.to_string(),
    )
    .await;
    let body = String::from_utf8(body).unwrap();
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body.contains("event: diff")
            && body.contains("\"external_verdict\":\"WA\"")
            && body.contains("\"local_solved\":1")
            && body.contains("event: complete"),
        "{body}"
    );
    server.abort();
    let standard = format!("/api/ccs/contests/{external_id}");
    for relative in [
        "",
        "/state",
        "/organizations",
        "/groups",
        "/teams",
        "/problems",
        "/languages",
        "/submissions",
        "/judgements",
        "/judgement-types",
        "/scoreboard",
        "/judgement-types/AC",
    ] {
        let (status, body) = request(
            anonymous.clone(),
            "GET",
            &format!("{standard}{relative}"),
            "application/json",
            "",
        )
        .await;
        assert_eq!(
            status,
            StatusCode::OK,
            "{relative}: {}",
            String::from_utf8_lossy(&body)
        );
        assert!(serde_json::from_slice::<Value>(&body).is_ok());
    }
    let response = jury
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("{standard}/event-feed"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    use axum::body::HttpBody;
    let mut body = response.into_body();
    let first = std::future::poll_fn(|cx| std::pin::Pin::new(&mut body).poll_frame(cx))
        .await
        .unwrap()
        .unwrap()
        .into_data()
        .unwrap();
    let first: Value = serde_json::from_slice(&first).unwrap();
    assert_eq!(first["type"], "contest");
    assert_eq!(first["id"], Value::Null);
    assert_eq!(first["data"]["id"], external_id.to_string());
    assert!(first.get("time").is_none()); // synthetic snapshot has no persisted event time
    drop(body);
    let token: Uuid =
        sqlx::query_scalar("SELECT id FROM events WHERE contest_id=$1 ORDER BY id DESC LIMIT 1")
            .bind(contest)
            .fetch_one(&db)
            .await
            .unwrap();
    let event = Uuid::now_v7();
    let event_time: chrono::DateTime<chrono::Utc> = sqlx::query_scalar(
        "INSERT INTO events(id,contest_id,entity_type,entity_id,op,payload) VALUES($1,$2,'judgings',$3,'update',$4) RETURNING created_at",
    )
    .bind(event)
    .bind(contest)
    .bind(judging)
    .bind(json!({"id":judging,"submission_id":submission,"verdict":"AC"}))
    .fetch_one(&db)
    .await
    .unwrap();
    let problem_event = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO events(id,contest_id,entity_type,entity_id,op,payload) VALUES($1,$2,'problems',$3,'update','{}')",
    )
    .bind(problem_event)
    .bind(contest)
    .bind(problem)
    .execute(&db)
    .await
    .unwrap();
    for (query, strict) in [("", false), ("&strict=0", false), ("&strict=1", true)] {
        let response = jury
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("{standard}/event-feed?since_token={token}{query}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let mut body = response.into_body();
        let frame = std::future::poll_fn(|cx| std::pin::Pin::new(&mut body).poll_frame(cx))
            .await
            .unwrap()
            .unwrap()
            .into_data()
            .unwrap();
        let resumed: Value = serde_json::from_slice(&frame).unwrap();
        assert_eq!(resumed["type"], "judgements");
        assert_eq!(resumed["token"], event.to_string());
        assert_eq!(resumed["data"]["judgement_type_id"], "AC");
        if strict {
            assert!(resumed.get("time").is_none());
            assert!(resumed["data"].get("valid").is_none());
        } else {
            assert_eq!(resumed["time"], json!(event_time));
            assert_eq!(resumed["data"]["valid"], true);
        }
        let frame = std::future::poll_fn(|cx| std::pin::Pin::new(&mut body).poll_frame(cx))
            .await
            .unwrap()
            .unwrap()
            .into_data()
            .unwrap();
        let problem: Value = serde_json::from_slice(&frame).unwrap();
        assert_eq!(problem["type"], "problems");
        assert_eq!(problem["token"], problem_event.to_string());
        assert!(problem["data"]["test_data_count"].is_number());
        assert_eq!(problem["data"].get("externalid").is_none(), strict);
    }
    for _ in 0..2 {
        let (status, body) = request(
            jury.clone(),
            "GET",
            &format!("{path}/balloons"),
            "application/json",
            "",
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
        let records: Vec<Value> = serde_json::from_slice(&body).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0]["problem_id"], problem.to_string());
        assert_eq!(records[0]["first_to_solve"], true);
    }
    // If the jury moves the freeze ahead of a previously queued solve, the
    // retained balloon must not disclose the public first-solve marker.
    sqlx::query("UPDATE contests SET freeze_time=start_time WHERE id=$1")
        .bind(contest)
        .execute(&db)
        .await
        .unwrap();
    let (status, body) = request(
        jury.clone(),
        "GET",
        &format!("{path}/balloons"),
        "application/json",
        "",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let records: Vec<Value> = serde_json::from_slice(&body).unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["first_to_solve"], false);
    sqlx::query("UPDATE contests SET freeze_time=NULL WHERE id=$1")
        .bind(contest)
        .execute(&db)
        .await
        .unwrap();
    let (status, _) = request(
        anonymous.clone(),
        "GET",
        &format!("{path}/scoreboard/jury"),
        "application/json",
        "",
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, body) = request(
        anonymous,
        "GET",
        &format!("{path}/scoreboard"),
        "application/json",
        "",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));

    let response: Value = serde_json::from_slice(&body).unwrap();
    assert!(response.get("own_team_id").is_none());
    let (status, body) = request(
        team.clone(),
        "GET",
        &format!("{path}/scoreboard/team"),
        "application/json",
        "",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    let response: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(response["own_team_id"], team_id.to_string());
    let (status, body) =
        request(team.clone(), "GET", "/api/contests", "application/json", "").await;
    assert_eq!(status, StatusCode::OK);
    let catalogs: Vec<Value> = serde_json::from_slice(&body).unwrap();
    let chosen = catalogs
        .iter()
        .find(|c| c["id"] == contest.to_string())
        .unwrap();
    assert_eq!(chosen["shortname"], external_id.to_string());
    assert_eq!(chosen["lifecycle"], "active");
    assert_eq!(chosen["allow_submit"], true);
    for (part, item) in [("problems", problem), ("languages", language)] {
        let (status, body) = request(
            team.clone(),
            "GET",
            &format!("/api/contests/{external_id}/{part}"),
            "application/json",
            "",
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
        let rows: Vec<Value> = serde_json::from_slice(&body).unwrap();
        assert!(rows.iter().any(|r| r["id"] == item.to_string()));
    }
    let route = format!("{path}/print-jobs");
    let (status, body) = request(
        team.clone(),
        "POST",
        "/api/printing/team",
        "application/x-www-form-urlencoded",
        "original_name=code.cpp&file_contents=cHJpbnQgbWU%3D",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    let row: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(row["success"], true);
    let id = row["job_id"].as_str().unwrap();
    let (status, _) = request(
        team,
        "POST",
        &route,
        "application/json",
        r#"{"body":"too soon"}"#,
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    let (status, body) = request(
        printer.clone(),
        "POST",
        &format!("{route}/claim"),
        "text/plain",
        "",
    )
    .await;
    assert_eq!(
        (status, body.as_slice()),
        (StatusCode::OK, b"print me".as_slice())
    );
    let (status, _) = request(
        printer,
        "POST",
        &format!("{route}/{id}/finish"),
        "application/json",
        r#"{"printed":true}"#,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    // End leaves the published competition visible; Deactivate removes it
    // from public/team entry points, and Finalize must not republish it.
    let anonymous = app.clone().layer(Extension(AuthContext::anonymous()));
    let team_view = app.clone().layer(Extension(AuthContext {
        user_id: Some(account),
        roles: vec![Role::Team],
    }));
    let (status, body) = request(
        jury.clone(),
        "POST",
        &format!("{path}/lifecycle"),
        "application/json",
        json!({"action":"end"}).to_string(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let ended: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(ended["lifecycle"], "ended");
    assert_eq!(ended["started_at"], chosen["start_time"]);
    let (status, _) = request(
        anonymous.clone(),
        "GET",
        &format!("{path}/scoreboard"),
        "application/json",
        "",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    for action in ["deactivate", "finalize"] {
        let (status, body) = request(
            jury.clone(),
            "POST",
            &format!("{path}/lifecycle"),
            "application/json",
            json!({"action":action}).to_string(),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
        for uri in [&path, &format!("{path}/scoreboard"), &standard] {
            let (status, _) = request(anonymous.clone(), "GET", uri, "application/json", "").await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
        }
        let (status, _) = request(
            team_view.clone(),
            "GET",
            &format!("{path}/scoreboard/team"),
            "application/json",
            "",
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _) = request(jury.clone(), "GET", &path, "application/json", "").await;
        assert_eq!(status, StatusCode::OK);
    }
}
