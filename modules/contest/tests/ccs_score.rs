use axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
    routing::get,
    Extension, Json, Router,
};
use futures_util::StreamExt;
use identity::{AuthContext, Role};
use serde_json::{json, Value};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

async fn call(app: &Router, method: &str, path: &str, body: Body) -> axum::response::Response {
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

async fn json_reply(response: axum::response::Response) -> Value {
    let status = response.status();
    let content = to_bytes(response.into_body(), 128 * 1024).await.unwrap();
    assert_eq!(
        status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&content)
    );
    serde_json::from_slice(&content).unwrap()
}

#[tokio::test]
#[ignore = "requires a scratch PostgreSQL URL with workspace migrations applied"]
async fn score_judgements_and_shadow_use_ioi_scores() {
    let db = PgPool::connect(&std::env::var("DJ_CONTEST_TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let [contest, score_team, user, problem, version, language, submission, judging, pending, staged] =
        std::array::from_fn::<_, 10, _>(|_| Uuid::now_v7());
    let external = contest.to_string();
    let mut setup = db.begin().await.unwrap();
    for (sql, ids) in [
        ("INSERT INTO contests(id,external_id,name,scoring_mode,lifecycle,public,start_time,start_time_enabled)
          VALUES(($1::uuid[])[1],($1::uuid[])[1]::text,'Score fixture','ioi','started',true,now()-interval '1 minute',true)", vec![contest]),
        ("INSERT INTO users(id,username,password_hash,roles) VALUES(($1::uuid[])[1],($1::uuid[])[1]::text,'unused',ARRAY['jury'])", vec![user]),
        ("INSERT INTO teams(id,contest_id,external_id,name) VALUES(($1::uuid[])[1],($1::uuid[])[2],'score-team','Score team')", vec![score_team,contest]),
        ("INSERT INTO problems(id,external_id,name) VALUES(($1::uuid[])[1],($1::uuid[])[1]::text,'Problem A')", vec![problem]),
        ("INSERT INTO problem_versions(id,problem_id,manifest_hash,limits,validation_mode,testcases)
          VALUES(($1::uuid[])[1],($1::uuid[])[2],'manifest','{}','default','[]')", vec![version,problem]),
        ("INSERT INTO languages(id,name,extensions,compile_exec_hash)
          VALUES(($1::uuid[])[1],($1::uuid[])[1]::text,ARRAY['cpp'],'compiler')", vec![language]),
        ("INSERT INTO contest_problems(contest_id,problem_id,short_name) VALUES(($1::uuid[])[1],($1::uuid[])[2],'A')", vec![contest,problem]),
        ("INSERT INTO submissions(id,contest_id,problem_id,problem_version_id,team_id,user_id,language_id,files_manifest,active_judging_id)
          VALUES(($1::uuid[])[1],($1::uuid[])[2],($1::uuid[])[3],($1::uuid[])[4],($1::uuid[])[5],($1::uuid[])[6],($1::uuid[])[7],'[]',($1::uuid[])[8])",
          vec![submission,contest,problem,version,score_team,user,language,judging]),
        ("INSERT INTO judgings(id,submission_id,verdict,status,score,finished_at)
          VALUES(($1::uuid[])[1],($1::uuid[])[2],'WA','done',40.25,now()),
                (($1::uuid[])[3],($1::uuid[])[2],'AC','done',100,now())", vec![judging,submission,staged]),
        ("INSERT INTO submissions(id,contest_id,problem_id,problem_version_id,team_id,user_id,language_id,files_manifest,active_judging_id)
          VALUES(($1::uuid[])[1],($1::uuid[])[2],($1::uuid[])[3],($1::uuid[])[4],($1::uuid[])[5],($1::uuid[])[6],($1::uuid[])[7],'[]',($1::uuid[])[8])",
          vec![pending,contest,problem,version,score_team,user,language,pending]),
        ("INSERT INTO judgings(id,submission_id) VALUES(($1::uuid[])[1],($1::uuid[])[1])", vec![pending]),
    ] {
        sqlx::query(sql).bind(ids).execute(&mut *setup).await.unwrap();
    }
    setup.commit().await.unwrap();

    let app = contest::router(db.clone()).layer(Extension(AuthContext {
        user_id: Some(user),
        roles: vec![Role::Jury],
    }));
    let standard = format!("/api/ccs/contests/{external}");
    let access =
        json_reply(call(&app, "GET", &format!("{standard}/access"), Body::empty()).await).await;
    let judgement_properties = access["endpoints"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["type"] == "judgements")
        .unwrap()["properties"]
        .as_array()
        .unwrap();
    assert!(judgement_properties.contains(&json!("score")));
    let judgements = json_reply(
        call(
            &app,
            "GET",
            &format!("{standard}/judgements"),
            Body::empty(),
        )
        .await,
    )
    .await;
    assert_eq!(judgements.as_array().unwrap().len(), 2);
    let find = |id: Uuid| {
        judgements
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == id.to_string())
            .unwrap()
    };
    assert_eq!(find(judging)["score"], 40.25);
    assert_eq!(find(pending)["score"], 0);
    let feed = call(
        &app,
        "GET",
        &format!("{standard}/event-feed?strict=true"),
        Body::empty(),
    )
    .await;
    assert_eq!(feed.status(), StatusCode::OK);
    assert_eq!(feed.headers()["content-type"], "application/x-ndjson");
    let mut stream = feed.into_body().into_data_stream();
    let mut collected = String::new();
    let item = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        while let Some(chunk) = stream.next().await {
            collected.push_str(std::str::from_utf8(&chunk.unwrap()).unwrap());
            if let Some(judgement) = collected.rsplit_once('\n').and_then(|(complete, _)| {
                complete
                    .lines()
                    .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                    .find(|frame| {
                        frame["type"] == "judgements" && frame["id"] == judging.to_string()
                    })
            }) {
                return judgement;
            }
        }
        panic!("judgement missing from strict feed")
    })
    .await
    .unwrap();
    assert_eq!(item["data"], *find(judging));

    let remote_event = json!({"type":"judgements","id":"remote-j","data":{
        "id":"remote-j","submission_id":"remote-s","judgement_type_id":"WA","score":40.25}});
    let mock_feed = format!("{remote_event}\n");
    let scoreboard = json_reply(
        call(
            &app,
            "GET",
            &format!("{standard}/scoreboard"),
            Body::empty(),
        )
        .await,
    )
    .await;
    assert_eq!(scoreboard["rows"][0]["score"]["score"], 40.25);
    let mock = Router::new()
        .route(
            "/contests/score/event-feed",
            get(move || async move { mock_feed }),
        )
        .route(
            "/contests/score/scoreboard",
            get(|| async {
                Json(json!({
                    "rows":[{"team_id":"remote-team","rank":1,"score":{"score":40.5}}]
                }))
            }),
        );
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream =
        contest::ShadowUpstream::new(&format!("http://{}", socket.local_addr().unwrap()), None)
            .unwrap();
    let server = tokio::spawn(async move { axum::serve(socket, mock).await.unwrap() });
    let response = call(
        &app.clone().layer(Extension(upstream)),
        "POST",
        &format!("/api/contests/{contest}/shadow-live"),
        Body::from(
            json!({"external_contest":"score","submission_ids":{"remote-s":submission},
            "team_ids":{"remote-team":score_team}})
            .to_string(),
        ),
    )
    .await;
    let status = response.status();
    let body = to_bytes(response.into_body(), 128 * 1024).await.unwrap();
    server.abort();
    assert_eq!(status, StatusCode::OK);
    let data = std::str::from_utf8(&body)
        .unwrap()
        .lines()
        .find_map(|line| {
            line.strip_prefix("data: ")
                .filter(|data| data.starts_with('{'))
        })
        .unwrap();
    let diff: Value = serde_json::from_str(data).unwrap();
    assert_eq!(diff["verdicts"], json!([]));
    assert_eq!(
        diff["scores"],
        json!([{
            "external_team_id":"remote-team","local_team_id":score_team,
            "external_rank":1,"local_rank":1,"external_score":40.5,"local_score":40.25
        }])
    );

    let flat = |rank, score| {
        json!({"event_feed":format!("{remote_event}\n"),
       "submission_ids":{"remote-s":submission},"team_ids":{"remote-team":score_team},
       "external_board":[{"team_id":"remote-team","rank":rank,"score":score}]})
    };
    let compare = format!("/api/contests/{contest}/shadow-differences");
    let exact = json_reply(
        call(
            &app,
            "POST",
            &compare,
            Body::from(flat(1, 40.25).to_string()),
        )
        .await,
    )
    .await;
    assert_eq!(exact, json!({"scores":[],"verdicts":[]}));
    let rank_diff = json_reply(
        call(
            &app,
            "POST",
            &compare,
            Body::from(flat(2, 40.25).to_string()),
        )
        .await,
    )
    .await;
    assert_eq!(rank_diff["scores"][0]["external_rank"], 2);
    sqlx::query("UPDATE contests SET scoring_mode='icpc' WHERE id=$1")
        .bind(contest)
        .execute(&db)
        .await
        .unwrap();
    let pass_fail = json_reply(
        call(
            &app,
            "GET",
            &format!("{standard}/judgements/{judging}"),
            Body::empty(),
        )
        .await,
    )
    .await;
    assert!(pass_fail.get("score").is_none());
    assert_eq!(
        call(
            &app,
            "POST",
            &compare,
            Body::from(flat(1, 40.25).to_string())
        )
        .await
        .status(),
        StatusCode::BAD_REQUEST
    );
}
