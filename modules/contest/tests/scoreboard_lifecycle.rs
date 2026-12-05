use std::{future::poll_fn, pin::Pin, time::Duration};

use axum::{
    body::{to_bytes, Body, HttpBody},
    http::{header, HeaderValue, Method, Request, StatusCode},
    response::Response,
    Extension, Router,
};
use chrono::{DateTime, Utc};
use identity::{AuthContext, Role};
use serde_json::{json, Value};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

async fn request(
    app: &Router,
    method: Method,
    uri: &str,
    payload: Option<Value>,
    etag: Option<&HeaderValue>,
) -> Response {
    let mut request = Request::builder().method(method).uri(uri);
    if let Some(etag) = etag {
        request = request.header(header::IF_NONE_MATCH, etag);
    }
    let body = if let Some(payload) = payload {
        request = request.header(header::CONTENT_TYPE, "application/json");
        Body::from(payload.to_string())
    } else {
        Body::empty()
    };
    app.clone()
        .oneshot(request.body(body).unwrap())
        .await
        .unwrap()
}

async fn document(response: Response, expected: StatusCode) -> Value {
    let status = response.status();
    let body = to_bytes(response.into_body(), 32 * 1024).await.unwrap();
    assert_eq!(status, expected, "{}", String::from_utf8_lossy(&body));
    serde_json::from_slice(&body).unwrap()
}

async fn action(jury: &Router, contest: &str, action: &str, state: &str) -> Value {
    let response = request(
        jury,
        Method::POST,
        &format!("{contest}/lifecycle"),
        Some(json!({"action":action})),
        None,
    )
    .await;
    let body = document(response, StatusCode::OK).await;
    assert_eq!(body["lifecycle"], state);
    body
}

async fn next_frame(body: &mut Body) -> String {
    let bytes = tokio::time::timeout(
        Duration::from_secs(4),
        poll_fn(|cx| Pin::new(&mut *body).poll_frame(cx)),
    )
    .await
    .unwrap()
    .unwrap()
    .unwrap()
    .into_data()
    .unwrap();
    String::from_utf8(bytes.to_vec()).unwrap()
}

#[tokio::test]
#[ignore = "requires a scratch PostgreSQL URL with workspace migrations applied"]
async fn jury_end_then_unfreeze_republishes_the_real_scoreboard() {
    let db = PgPool::connect(&std::env::var("DJ_CONTEST_TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let [external, user, team, problem, version, language, wrong, accepted] =
        std::array::from_fn::<_, 8, _>(|_| Uuid::now_v7());
    let [selected, guest_group, guest] = std::array::from_fn::<_, 3, _>(|_| Uuid::now_v7());
    let app = contest::router(db.clone());
    let public = app.clone().layer(Extension(AuthContext::anonymous()));
    let jury = app.layer(Extension(AuthContext {
        user_id: Some(user),
        roles: vec![Role::Jury],
    }));
    let start = Utc::now() - chrono::Duration::minutes(42);
    let result = document(
        request(
            &jury,
            Method::POST,
            "/api/contests",
            Some(
                json!({"external_id":external,"name":"Frozen scoreboard fixture",
                "public":true,"start_time_enabled":true,"start_time":start,
                "end_time":start+chrono::Duration::hours(5),"penalty_time":20}),
            ),
            None,
        )
        .await,
        StatusCode::CREATED,
    )
    .await;
    let contest_id = Uuid::parse_str(result["id"].as_str().unwrap()).unwrap();
    let contest = format!("/api/contests/{contest_id}");
    action(&jury, &contest, "activate", "active").await;
    action(&jury, &contest, "start", "started").await;
    let frozen = action(&jury, &contest, "freeze", "frozen").await;
    let freeze: DateTime<Utc> = frozen["freeze_time"].as_str().unwrap().parse().unwrap();
    let start: DateTime<Utc> = frozen["start_time"].as_str().unwrap().parse().unwrap();
    let solve_time = freeze + chrono::Duration::microseconds(1);
    let solve_minutes = (solve_time - start).num_minutes();

    // Seed an already judged attempt on each side of the recorded freeze boundary.
    let mut tx = db.begin().await.unwrap();
    for (sql, ids) in [
        ("INSERT INTO users(id,username,password_hash,roles) VALUES(($1::uuid[])[1],($1::uuid[])[1]::text,'unused',ARRAY['jury'])", vec![user]),
        ("INSERT INTO team_categories(id,contest_id,external_id,name,unofficial) VALUES(($1::uuid[])[1],($1::uuid[])[3],'selected','Selected',false),(($1::uuid[])[2],($1::uuid[])[3],'guest','Guest',true)", vec![selected,guest_group,contest_id]),
        ("INSERT INTO teams(id,contest_id,external_id,name,category_id) VALUES(($1::uuid[])[1],($1::uuid[])[3],'team','Team',($1::uuid[])[4]),(($1::uuid[])[2],($1::uuid[])[3],'guest','Z Guest',($1::uuid[])[5])", vec![team,guest,contest_id,selected,guest_group]),
        ("INSERT INTO problems(id,external_id,name) VALUES(($1::uuid[])[1],($1::uuid[])[1]::text,'Problem A')", vec![problem]),
        ("INSERT INTO problem_versions(id,problem_id,manifest_hash,limits,validation_mode,testcases) VALUES(($1::uuid[])[1],($1::uuid[])[2],'manifest','{}','default','[]')",vec![version,problem]),
        ("INSERT INTO languages(id,name,extensions,compile_exec_hash) VALUES(($1::uuid[])[1],($1::uuid[])[1]::text,ARRAY['cpp'],'compiler')",vec![language]),
        ("INSERT INTO contest_problems(contest_id,problem_id,short_name) VALUES(($1::uuid[])[1],($1::uuid[])[2],'A')",vec![contest_id,problem]),
    ] {
        sqlx::query(sql).bind(ids).execute(&mut *tx).await.unwrap();
    }
    for (submission, at, verdict) in [
        (wrong, start + chrono::Duration::minutes(10), "WA"),
        (accepted, solve_time, "AC"),
    ] {
        sqlx::query("INSERT INTO submissions(id,contest_id,problem_id,problem_version_id,team_id,user_id,language_id,files_manifest,active_judging_id,created_at)
                     VALUES($1,$2,$3,$4,$5,$6,$7,'[]',$1,$8)")
            .bind(submission).bind(contest_id).bind(problem).bind(version)
            .bind(team).bind(user).bind(language).bind(at)
            .execute(&mut *tx).await.unwrap();
        sqlx::query(
            "INSERT INTO judgings(id,submission_id,verdict,status) VALUES($1,$1,$2,'done')",
        )
        .bind(submission)
        .bind(verdict)
        .execute(&mut *tx)
        .await
        .unwrap();
    }
    tx.commit().await.unwrap();

    let board = format!("{contest}/scoreboard");
    let frozen_board = request(&public, Method::GET, &board, None, None).await;
    let frozen_etag = frozen_board.headers()[header::ETAG].clone();
    let frozen_json = document(frozen_board, StatusCode::OK).await;
    assert_eq!(frozen_json["rows"][0]["cells"][0]["pending"], 1);
    assert_eq!(frozen_json["rows"][0]["cells"][0]["attempts"], 1);
    assert_eq!(frozen_json["rows"][0]["solved_count"], 0);

    let jury_json = document(
        request(&jury, Method::GET, &format!("{board}/jury"), None, None).await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(jury_json["rows"][0]["solved_count"], 1);
    assert_eq!(jury_json["rows"][0]["cells"][0]["time"], solve_minutes);
    assert_eq!(jury_json["rows"][0]["penalty"], solve_minutes + 20);

    action(&jury, &contest, "end", "ended").await;
    assert_eq!(
        request(&public, Method::GET, &board, None, Some(&frozen_etag))
            .await
            .status(),
        StatusCode::NOT_MODIFIED,
    );
    let cursor: Uuid =
        sqlx::query_scalar("SELECT id FROM events WHERE contest_id=$1 ORDER BY id DESC LIMIT 1")
            .bind(contest_id)
            .fetch_one(&db)
            .await
            .unwrap();
    let response = request(
        &public,
        Method::GET,
        &format!("{contest}/updates?since_token={cursor}"),
        None,
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let mut updates = response.into_body();
    assert!(next_frame(&mut updates).await.contains("resumed"));

    let response = request(
        &public,
        Method::GET,
        &format!("{contest}/updates?since_token={cursor}&scoreboard_version="),
        None,
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let mut deltas = response.into_body();
    async fn next_data(body: &mut Body) -> Value {
        let text = next_frame(body).await;
        serde_json::from_str(
            text.lines()
                .find_map(|line| line.strip_prefix("data:"))
                .unwrap()
                .trim(),
        )
        .unwrap()
    }
    assert_eq!(next_data(&mut deltas).await["scoreboard_incremental"], true);
    assert_eq!(
        next_data(&mut deltas).await["scoreboard_updates"],
        json!([{"kind":"reset","version":frozen_etag.to_str().unwrap()}]),
    );

    let category_board = format!("{board}?category={selected}");
    let frozen_group = request(&public, Method::GET, &category_board, None, None).await;
    let frozen_group_tag = frozen_group.headers()[header::ETAG].clone();
    assert_ne!(frozen_group_tag, frozen_etag);
    assert_eq!(
        document(frozen_group, StatusCode::OK).await["rows"],
        json!([frozen_json["rows"][0]])
    );
    let response = request(
        &public, Method::GET,
        &format!("{contest}/updates?since_token={cursor}&scoreboard_version=&scoreboard_category={selected}"),
        None, None,
    ).await;
    assert_eq!(response.status(), StatusCode::OK);
    let mut group = response.into_body();
    assert_eq!(next_data(&mut group).await["scoreboard_incremental"], true);
    assert_eq!(
        next_data(&mut group).await["scoreboard_updates"],
        json!([{"kind":"reset","version":frozen_group_tag.to_str().unwrap()}])
    );

    let thawed = action(&jury, &contest, "unfreeze", "unfrozen").await;
    assert!(thawed["thawed_at"].is_string());
    let notice = next_frame(&mut updates).await;
    let update: Value = serde_json::from_str(
        notice
            .lines()
            .find_map(|line| line.strip_prefix("data:"))
            .unwrap()
            .trim(),
    )
    .unwrap();
    assert_eq!(update["sections"], json!(["contest", "scoreboard"]));

    let resolved = request(&public, Method::GET, &board, None, Some(&frozen_etag)).await;
    let thawed_etag = resolved.headers()[header::ETAG].clone();
    assert_ne!(thawed_etag, frozen_etag);
    assert_eq!(document(resolved, StatusCode::OK).await, jury_json);
    // The opt-in subscriber receives the same result as a typed patch from its original ETag.
    let raw = next_data(&mut deltas).await;
    assert_eq!(raw["sections"], json!(["contest", "scoreboard"]));
    let delta = next_data(&mut deltas).await;
    assert_eq!(delta["scoreboard_updates"][0]["kind"], "patch");
    let patch = &delta["scoreboard_updates"][0]["patch"];
    assert_eq!(patch["base"], frozen_etag.to_str().unwrap());
    assert_eq!(patch["next"], thawed_etag.to_str().unwrap());
    assert_eq!(patch["upserts"], json!([jury_json["rows"][0]]));
    assert_eq!(patch["remove"], json!([]));
    assert!(patch.get("placement").is_none());

    assert_eq!(
        next_data(&mut group).await["sections"],
        json!(["contest", "scoreboard"])
    );
    let scoped_delta = next_data(&mut group).await;
    let group_patch = &scoped_delta["scoreboard_updates"][0]["patch"];
    assert_eq!(scoped_delta["scoreboard_updates"][0]["kind"], "patch");
    assert_eq!(group_patch["base"], frozen_group_tag.to_str().unwrap());
    let final_group = request(&public, Method::GET, &category_board, None, None).await;
    let final_group_tag = final_group.headers()[header::ETAG]
        .to_str()
        .unwrap()
        .to_owned();
    assert_eq!(group_patch["next"], final_group_tag);
    assert_ne!(group_patch["next"], patch["next"]);
    assert_eq!(
        group_patch["upserts"],
        document(final_group, StatusCode::OK).await["rows"]
    );
    let scoped_resume = request(
        &public,
        Method::GET,
        &format!(
            "{contest}/updates?since_token={}&scoreboard_version={}&scoreboard_category={selected}",
            raw["token"].as_str().unwrap(),
            frozen_group_tag.to_str().unwrap().replace('"', "%22")
        ),
        None,
        None,
    )
    .await;
    let mut resumed_group = scoped_resume.into_body();
    assert_eq!(
        next_data(&mut resumed_group).await["scoreboard_incremental"],
        true
    );
    assert_eq!(
        next_data(&mut resumed_group).await["scoreboard_updates"],
        scoped_delta["scoreboard_updates"]
    );

    let encoded_base = frozen_etag.to_str().unwrap().replace('"', "%22");
    let resume = request(
        &public,
        Method::GET,
        &format!(
            "{contest}/updates?since_token={}&scoreboard_version={encoded_base}",
            raw["token"].as_str().unwrap()
        ),
        None,
        None,
    )
    .await;
    assert_eq!(resume.status(), StatusCode::OK);
    let mut resumed = resume.into_body();
    assert_eq!(
        next_data(&mut resumed).await["scoreboard_incremental"],
        true
    );
    let replay = next_data(&mut resumed).await;
    assert_eq!(replay["scoreboard_updates"], delta["scoreboard_updates"]);
    assert_eq!(
        request(&public, Method::GET, &board, None, Some(&thawed_etag))
            .await
            .status(),
        StatusCode::NOT_MODIFIED,
    );

    // The private Team baseline keeps the opponent's post-freeze result hidden,
    // while the owning Team can see its own result without a full-page refresh.
    drop((updates, deltas, group, resumed_group, resumed));
    let guest_user = Uuid::now_v7();
    sqlx::query("INSERT INTO users(id,username,password_hash,roles) VALUES($1,$1::text,'unused',ARRAY['team'])")
        .bind(guest_user).execute(&db).await.unwrap();
    sqlx::query(
        "UPDATE teams SET user_id = CASE id WHEN $1 THEN $3 ELSE $4 END WHERE id IN ($1,$2)",
    )
    .bind(team)
    .bind(guest)
    .bind(user)
    .bind(guest_user)
    .execute(&db)
    .await
    .unwrap();
    sqlx::query("UPDATE contests SET public=false,freeze_time=$2,unfreeze_time=NULL WHERE id=$1")
        .bind(contest_id)
        .bind(freeze)
        .execute(&db)
        .await
        .unwrap();
    let team_app = contest::router(db.clone());
    let own = team_app.clone().layer(Extension(AuthContext {
        user_id: Some(user),
        roles: vec![Role::Team],
    }));
    let other = team_app.layer(Extension(AuthContext {
        user_id: Some(guest_user),
        roles: vec![Role::Team],
    }));
    let projection = format!("{board}/team/projection");
    assert_eq!(
        request(&public, Method::GET, &board, None, None)
            .await
            .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        request(&public, Method::GET, &projection, None, None)
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let own_snapshot = request(&own, Method::GET, &projection, None, None).await;
    assert_eq!(
        own_snapshot.headers()[header::CACHE_CONTROL],
        "private, no-store"
    );
    let before = document(own_snapshot, StatusCode::OK).await;
    let preview_url = format!("{board}/jury?public_preview=true");
    let preview = request(&jury, Method::GET, &preview_url, None, None).await;
    assert_eq!(
        preview.headers()[header::CACHE_CONTROL],
        "private, no-store"
    );
    assert_eq!(document(preview, StatusCode::OK).await, before["baseline"]);
    assert_eq!(
        request(&public, Method::GET, &preview_url, None, None)
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        request(&own, Method::GET, &preview_url, None, None)
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    let guest_initial = document(
        request(&other, Method::GET, &projection, None, None).await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(before["baseline"], guest_initial["baseline"]);
    assert_eq!(before["baseline"]["rows"][0]["solved_count"], 0);
    assert_eq!(before["overlay"]["own"]["solved_count"], 1);
    assert_eq!(
        guest_initial["overlay"]["own"]["team_id"],
        guest.to_string()
    );
    assert_eq!(guest_initial["overlay"]["own"]["solved_count"], 0);

    let endpoint = format!("{contest}/updates?view=team&scoreboard_version=&team_overlay_version=");
    let response = request(&own, Method::GET, &endpoint, None, None).await;
    assert_eq!(response.status(), StatusCode::OK);
    let mut initial_stream = response.into_body();
    assert_eq!(
        next_data(&mut initial_stream).await["scoreboard_incremental"],
        true
    );
    let reset = next_data(&mut initial_stream).await;
    assert_eq!(
        reset["team_scoreboard_update"],
        json!({
            "kind":"reset", "baseline_version":before["baseline_version"], "overlay_version":before["overlay_version"]
        })
    );
    drop(initial_stream);
    let encode = |v: &Value| v.as_str().unwrap().replace('"', "%22");
    let endpoint = format!(
        "{contest}/updates?view=team&scoreboard_version={}&team_overlay_version={}",
        encode(&before["baseline_version"]),
        encode(&before["overlay_version"])
    );
    let response = request(&own, Method::GET, &endpoint, None, None).await;
    assert_eq!(response.status(), StatusCode::OK);
    let mut rebuilt = response.into_body();
    assert_eq!(
        next_data(&mut rebuilt).await["scoreboard_incremental"],
        true
    );
    let mut tx = db.begin().await.unwrap();
    sqlx::query("UPDATE judgings SET verdict='WA' WHERE id=$1")
        .bind(accepted)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO events (id,contest_id,entity_type,entity_id,op,payload)
                 VALUES ($1,$2,'judgings',$3,'update',$4)",
    )
    .bind(Uuid::now_v7())
    .bind(contest_id)
    .bind(accepted)
    .bind(json!({"verdict":"WA"}))
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let raw = next_data(&mut rebuilt).await;
    assert!(raw["sections"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s == "scoreboard"));
    let paired = next_data(&mut rebuilt).await["team_scoreboard_update"].clone();
    assert_eq!(paired["kind"], "pair");
    assert_eq!(paired["baseline_from"], before["baseline_version"]);
    assert_eq!(paired["baseline_version"], before["baseline_version"]);
    assert_eq!(paired["baseline_patches"], json!([]));
    assert_ne!(paired["overlay_version"], before["overlay_version"]);
    let after = document(
        request(&own, Method::GET, &projection, None, None).await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(paired["overlay_version"], after["overlay_version"]);
    assert_eq!(paired["overlay"], after["overlay"]);
    assert_eq!(after["overlay"]["own"]["solved_count"], 0);
    let teammate_board = document(
        request(&own, Method::GET, &format!("{board}/team"), None, None).await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(teammate_board["rows"][0], after["overlay"]["own"]);

    // A valid team may view another category without acquiring that category's
    // private own-row overlay. Its scoped stream still advances the exact baseline.
    drop(rebuilt);
    let selected_projection = format!("{projection}?category={selected}");
    let out = document(
        request(&other, Method::GET, &selected_projection, None, None).await,
        StatusCode::OK,
    )
    .await;
    let scoped_own = document(
        request(&own, Method::GET, &selected_projection, None, None).await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(out["baseline"], scoped_own["baseline"]);
    assert_eq!(out["baseline"]["rows"].as_array().unwrap().len(), 1);
    assert_eq!(out["baseline"]["rows"][0]["team_id"], team.to_string());
    assert_eq!(out["baseline"]["rows"][0]["rank"], 1);
    assert_eq!(out["overlay"], Value::Null);
    assert_ne!(out["overlay_version"], guest_initial["overlay_version"]);

    let event_cursor: Uuid =
        sqlx::query_scalar("SELECT id FROM events WHERE contest_id=$1 ORDER BY id DESC LIMIT 1")
            .bind(contest_id)
            .fetch_one(&db)
            .await
            .unwrap();
    let scoped_endpoint = |projection: &Value| {
        format!(
            "{contest}/updates?view=team&scoreboard_category={selected}&scoreboard_version={}&team_overlay_version={}",
            encode(&projection["baseline_version"]), encode(&projection["overlay_version"])
        )
    };
    let own_endpoint = scoped_endpoint(&scoped_own);
    let mut own_stream = request(&own, Method::GET, &own_endpoint, None, None)
        .await
        .into_body();
    assert_eq!(
        next_data(&mut own_stream).await["scoreboard_incremental"],
        true
    );
    let out_endpoint = format!("{}&since_token={event_cursor}", scoped_endpoint(&out));
    let mut out_stream = request(&other, Method::GET, &out_endpoint, None, None)
        .await
        .into_body();
    assert_eq!(
        next_data(&mut out_stream).await["scoreboard_incremental"],
        true
    );
    // Restore the selected team's AC during freeze; only that team may see
    // its verdict until the clock opens the baseline for both viewers.
    let mut tx = db.begin().await.unwrap();
    sqlx::query("UPDATE judgings SET verdict='AC' WHERE id=$1")
        .bind(accepted)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO events (id,contest_id,entity_type,entity_id,op,payload)
                 VALUES ($1,$2,'judgings',$3,'update',$4)",
    )
    .bind(Uuid::now_v7())
    .bind(contest_id)
    .bind(accepted)
    .bind(json!({"verdict":"AC"}))
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let next_pair = |event: Value| event["team_scoreboard_update"].clone();
    let _ = next_data(&mut own_stream).await; // Original event cursor and sections.
    let owner_delta = next_pair(next_data(&mut own_stream).await);
    assert_eq!(owner_delta["kind"], "pair");
    assert_eq!(
        owner_delta["overlay"]["own"]["cells"][0]["first_to_solve"],
        true
    );
    assert_eq!(owner_delta["baseline_patches"], json!([]));
    let still_frozen = document(
        request(&other, Method::GET, &selected_projection, None, None).await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(still_frozen, out);

    let mut tx = db.begin().await.unwrap();
    sqlx::query("UPDATE contests SET unfreeze_time = clock_timestamp() WHERE id=$1")
        .bind(contest_id)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO events (id,contest_id,entity_type,entity_id,op,payload)
                 VALUES ($1,$2,'contests',$2,'update','{}')",
    )
    .bind(Uuid::now_v7())
    .bind(contest_id)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let delta = loop {
        let candidate = next_pair(next_data(&mut out_stream).await);
        if !candidate.is_null() {
            break candidate;
        }
    };
    assert_eq!(delta["kind"], "pair");
    assert_eq!(delta["overlay"], Value::Null);
    assert_eq!(delta["baseline_from"], out["baseline_version"]);
    assert_eq!(
        delta["baseline_patches"][0]["upserts"][0]["cells"][0]["first_to_solve"],
        true
    );
    let fresh = document(
        request(&other, Method::GET, &selected_projection, None, None).await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(delta["baseline_version"], fresh["baseline_version"]);
    assert_eq!(delta["overlay_version"], fresh["overlay_version"]);
    drop(out_stream);
    let mut resumed = request(&other, Method::GET, &out_endpoint, None, None)
        .await
        .into_body();
    assert_eq!(
        next_data(&mut resumed).await["scoreboard_incremental"],
        true
    );
    let mut resumed_frame = next_data(&mut resumed).await;
    if resumed_frame["team_scoreboard_update"].is_null() {
        resumed_frame = next_data(&mut resumed).await;
    }
    assert_eq!(next_pair(resumed_frame), delta);
}
