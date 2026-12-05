use std::{future::poll_fn, pin::Pin, time::Duration};

use axum::{
    body::{Body, HttpBody},
    http::{Request, StatusCode},
    response::Response,
    Extension, Router,
};
use identity::{AuthContext, Role};
use serde_json::{json, Value};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

async fn get(app: &Router, auth: AuthContext, url: String, cursor: Option<Uuid>) -> Response {
    let mut request = Request::builder().uri(url);
    if let Some(cursor) = cursor {
        request = request.header("last-event-id", cursor.to_string());
    }
    app.clone()
        .layer(Extension(auth))
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap()
}

async fn frame(body: &mut Body) -> String {
    let bytes = tokio::time::timeout(
        Duration::from_secs(3),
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

async fn append(db: &PgPool, contest: Option<Uuid>, kind: &str, entity: Uuid) -> Uuid {
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO events(id,contest_id,entity_type,entity_id,op,payload) VALUES($1,$2,$3,$4,'create',$5)")
        .bind(id).bind(contest).bind(kind).bind(entity).bind(json!({"private":"must never appear in the UI feed"}))
        .execute(db).await.unwrap();
    id
}

async fn heartbeat(db: &PgPool, host: Uuid, time: &str) -> Uuid {
    let event = Uuid::now_v7();
    sqlx::query("INSERT INTO events(id,entity_type,entity_id,op,payload) VALUES($1,'judgehosts',$2,'heartbeat',$3)")
        .bind(event)
        .bind(host)
        .bind(json!({"id":host,"last_heartbeat":time,"private":"not part of a patch"}))
        .execute(db)
        .await
        .unwrap();
    event
}

fn identity(user: Uuid, role: Role) -> AuthContext {
    AuthContext {
        user_id: Some(user),
        roles: vec![role],
    }
}

async fn open(app: &Router, auth: AuthContext, uri: String, cursor: Option<Uuid>) -> Body {
    let response = get(app, auth, uri, cursor).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "text/event-stream");
    assert_eq!(response.headers()["cache-control"], "private, no-store");
    response.into_body()
}

fn data(frame: &str) -> Value {
    serde_json::from_str(
        frame
            .lines()
            .find_map(|line| line.strip_prefix("data:"))
            .unwrap()
            .trim(),
    )
    .unwrap()
}

#[tokio::test]
#[ignore = "requires a scratch PostgreSQL URL with workspace migrations applied"]
async fn ui_sse_resumes_and_never_emits_private_payloads() {
    let db = PgPool::connect(&std::env::var("DJ_CONTEST_TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let [contest, private, a, b, alice, bob, outsider, prob, version, language, sub, judgment, clarification, sheet] =
        std::array::from_fn(|_| Uuid::now_v7());
    let tag = contest.to_string();
    sqlx::query("INSERT INTO contests (id,external_id,name,public,lifecycle,start_time,freeze_time,end_time) VALUES
        ($1,$3,'SSE test',true,'frozen',now()-interval '2 hours',now()-interval '1 hour',now()+interval '1 hour'),
        ($2,$4,'Private',false,'active',NULL,NULL,NULL)")
        .bind(contest).bind(private).bind(&tag).bind(private.to_string()).execute(&db).await.unwrap();
    sqlx::query("INSERT INTO users(id,username,password_hash,roles) VALUES($1,$3,'unused',ARRAY['team']),($2,$4,'unused',ARRAY['team'])")
        .bind(alice).bind(bob).bind(alice.to_string()).bind(bob.to_string()).execute(&db).await.unwrap();
    sqlx::query("INSERT INTO teams(id,contest_id,user_id,external_id,name) VALUES ($1,$3,$4,'a','A'),($2,$3,$5,'b','B')")
        .bind(a).bind(b).bind(contest).bind(alice).bind(bob).execute(&db).await.unwrap();
    sqlx::query("INSERT INTO problems(id,external_id,name) VALUES ($1,$2,'P')")
        .bind(prob)
        .bind(prob.to_string())
        .execute(&db)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO problem_versions(id,problem_id,manifest_hash,limits,validation_mode,testcases)
       VALUES($1,$2,'fixture','{}','default','[]')",
    )
    .bind(version)
    .bind(prob)
    .execute(&db)
    .await
    .unwrap();
    sqlx::query("INSERT INTO languages(id,name,extensions,compile_exec_hash) VALUES($1,$2,ARRAY['cpp'],'fixture')")
        .bind(language).bind(language.to_string()).execute(&db).await.unwrap();
    sqlx::query("INSERT INTO submissions(id,contest_id,problem_id,problem_version_id,team_id,user_id,language_id,files_manifest)
       VALUES($1,$2,$3,$4,$5,$6,$7,'[]')").bind(sub).bind(contest).bind(prob).bind(version).bind(b)
        .bind(bob).bind(language).execute(&db).await.unwrap();
    sqlx::query("INSERT INTO judgings(id,submission_id,status,verdict) VALUES($1,$2,'done','AC')")
        .bind(judgment)
        .bind(sub)
        .execute(&db)
        .await
        .unwrap();
    sqlx::query("UPDATE submissions SET active_judging_id=$2 WHERE id=$1")
        .bind(sub)
        .bind(judgment)
        .execute(&db)
        .await
        .unwrap();
    sqlx::query("INSERT INTO clarifications(id,contest_id,team_id,author_id,body) VALUES($1,$2,$3,$4,'secret')")
        .bind(clarification).bind(contest).bind(b).bind(bob).execute(&db).await.unwrap();
    sqlx::query(
        "INSERT INTO print_jobs(id,contest_id,team_id,mime_type,contents,page_count)
      VALUES($1,$2,$3,'text/plain',decode('ff','hex'),1)",
    )
    .bind(sheet)
    .bind(contest)
    .bind(b)
    .execute(&db)
    .await
    .unwrap();

    let app = contest::router(db.clone());
    let base = format!("/api/contests/{contest}/updates");
    let unknown = get(
        &app,
        identity(outsider, Role::Team),
        format!("{base}?view=team"),
        None,
    )
    .await;
    assert_eq!(unknown.status(), StatusCode::FORBIDDEN);
    let guest = AuthContext::anonymous();
    assert_eq!(
        get(
            &app,
            guest.clone(),
            format!("/api/contests/{private}/updates"),
            None
        )
        .await
        .status(),
        StatusCode::NOT_FOUND
    );
    let mut initial = open(&app, guest.clone(), base.clone(), None).await;
    assert_eq!(
        data(&frame(&mut initial).await)["sections"],
        json!(["contest", "scoreboard", "problems"])
    );
    drop(initial);
    let seed = append(&db, Some(contest), "contests", contest).await;
    let visible = append(&db, Some(contest), "submissions", sub).await;
    append(&db, Some(contest), "judgings", judgment).await;
    append(&db, Some(contest), "clarifications", clarification).await;
    let own_print = append(&db, Some(contest), "print_jobs", sheet).await;
    let jury_kind = append(&db, None, "judgehosts", Uuid::now_v7()).await;
    append(&db, Some(private), "contests", private).await;

    for (ctx, query) in [
        (guest, String::new()),
        (identity(alice, Role::Team), "?view=team".to_owned()),
    ] {
        let mut body = open(&app, ctx, format!("{base}{query}"), Some(seed)).await;
        assert!(frame(&mut body).await.contains("resumed"));
        let next = data(&frame(&mut body).await);
        assert_eq!(next["sections"], json!(["scoreboard"]));
        assert_eq!(next["token"], visible.to_string());
    }
    let mut bob_view = open(
        &app,
        identity(bob, Role::Team),
        format!("{base}?view=team&since_token={seed}"),
        None,
    )
    .await;
    assert!(frame(&mut bob_view).await.contains("resumed"));
    let next = frame(&mut bob_view).await;
    assert!(!next.contains("private") && !next.contains("AC"));
    let next = data(&next);
    assert_eq!(next["token"], own_print.to_string());
    for section in ["scoreboard", "submissions", "clarifications", "prints"] {
        assert!(next["sections"]
            .as_array()
            .unwrap()
            .contains(&json!(section)));
    }
    let mut jury = open(
        &app,
        identity(outsider, Role::Jury),
        format!("{base}?view=jury"),
        Some(seed),
    )
    .await;
    assert!(frame(&mut jury).await.contains("resumed"));
    let change = data(&frame(&mut jury).await);
    assert_eq!(change["token"], jury_kind.to_string());
    assert!(change.get("heartbeats").is_none());
    assert!(change["sections"]
        .as_array()
        .unwrap()
        .contains(&json!("judgehosts")));
    let mut printer = open(
        &app,
        identity(outsider, Role::Print),
        format!("{base}?view=ops"),
        Some(seed),
    )
    .await;
    assert!(frame(&mut printer).await.contains("resumed"));
    assert_eq!(
        data(&frame(&mut printer).await),
        json!({"sections":["prints"],"token":own_print})
    );

    let first_host = Uuid::now_v7();
    let second_host = Uuid::now_v7();
    let old_time = "2026-12-01T01:02:03Z";
    let latest_time = "2026-12-01T01:02:04Z";
    heartbeat(&db, first_host, old_time).await;
    heartbeat(&db, second_host, old_time).await;
    let last_batch_event = heartbeat(&db, first_host, latest_time).await;
    let mut delta = open(
        &app,
        identity(outsider, Role::Jury),
        format!("{base}?view=jury"),
        Some(jury_kind),
    )
    .await;
    assert!(frame(&mut delta).await.contains("resumed"));
    let update = frame(&mut delta).await;
    assert!(update.lines().any(|line| line
        .strip_prefix("id:")
        .is_some_and(|token| token.trim() == last_batch_event.to_string())));
    assert_eq!(
        data(&update),
        json!({"sections":[],"token":last_batch_event,"heartbeats":[
            {"id":first_host,"last_heartbeat":latest_time},
            {"id":second_host,"last_heartbeat":old_time}
        ]})
    );

    let resumed_event = heartbeat(&db, second_host, latest_time).await;
    let mut resumed = open(
        &app,
        identity(outsider, Role::Admin),
        format!("{base}?view=ops&since_token={last_batch_event}"),
        None,
    )
    .await;
    assert!(frame(&mut resumed).await.contains("resumed"));
    assert_eq!(
        data(&frame(&mut resumed).await),
        json!({"sections":[],"token":resumed_event,"heartbeats":[
            {"id":second_host,"last_heartbeat":latest_time}
        ]})
    );

    // A later visible event gives both non-staff streams a bounded read after the heartbeat.
    let public_change = append(&db, Some(contest), "contests", contest).await;
    for (ctx, query) in [
        (AuthContext::anonymous(), ""),
        (identity(alice, Role::Team), "?view=team"),
    ] {
        let mut body = open(&app, ctx, format!("{base}{query}"), Some(jury_kind)).await;
        assert!(frame(&mut body).await.contains("resumed"));
        assert_eq!(
            data(&frame(&mut body).await),
            json!({"sections":["contest","scoreboard"],"token":public_change})
        );
    }
    // Two replayed effective updates resolve to one current submission summary.
    let replacement = Uuid::now_v7();
    sqlx::query("UPDATE judgings SET verdict='WA' WHERE id=$1")
        .bind(judgment)
        .execute(&db)
        .await
        .unwrap();
    let previous = Uuid::now_v7();
    sqlx::query("INSERT INTO events(id,contest_id,entity_type,entity_id,op,payload) VALUES($1,$2,'judgings',$3,'update',$4)")
        .bind(previous).bind(contest).bind(judgment)
        .bind(json!({"submission_id":sub,"verdict":"WA","private":"not part of the patch"}))
        .execute(&db).await.unwrap();
    sqlx::query(
        "INSERT INTO judgings(id,submission_id,status,verdict,score) VALUES($1,$2,'done','AC',8.5)",
    )
    .bind(replacement)
    .bind(sub)
    .execute(&db)
    .await
    .unwrap();
    sqlx::query("UPDATE submissions SET active_judging_id=$2,valid=false WHERE id=$1")
        .bind(sub)
        .bind(replacement)
        .execute(&db)
        .await
        .unwrap();
    let effective = Uuid::now_v7();
    sqlx::query("INSERT INTO events(id,contest_id,entity_type,entity_id,op,payload) VALUES($1,$2,'submissions',$3,'update',$4)")
        .bind(effective).bind(contest).bind(sub).bind(json!({"id":sub,"valid":false}))
        .execute(&db).await.unwrap();
    let mut judge_updates = open(
        &app,
        identity(outsider, Role::Jury),
        format!("{base}?view=jury"),
        Some(public_change),
    )
    .await;
    assert!(frame(&mut judge_updates).await.contains("resumed"));
    assert_eq!(
        data(&frame(&mut judge_updates).await),
        json!({"sections":["scoreboard"],"token":effective,"balloon_first_solves":[{"problem_id":prob,"team_id":null}],"submission_changes":[{
            "id":sub,"active_judging_id":replacement,"valid":false,"status":"done","verdict":"AC","score":8.5
        }]})
    );
    let mut team_updates = open(
        &app,
        identity(bob, Role::Team),
        format!("{base}?view=team"),
        Some(public_change),
    )
    .await;
    assert!(frame(&mut team_updates).await.contains("resumed"));
    assert_eq!(
        data(&frame(&mut team_updates).await),
        json!({"sections":["submissions","scoreboard"],"token":effective})
    );

    // Exercise the real first-compile claim producer on a submission already in the list.
    let queued = Uuid::now_v7();
    let worker = Uuid::now_v7();
    sqlx::query("INSERT INTO judgings(id,submission_id,status) VALUES($1,$2,'pending')")
        .bind(queued)
        .bind(sub)
        .execute(&db)
        .await
        .unwrap();
    sqlx::query("UPDATE submissions SET active_judging_id=$2,valid=true WHERE id=$1")
        .bind(sub)
        .bind(queued)
        .execute(&db)
        .await
        .unwrap();
    sqlx::query("INSERT INTO judge_tasks(id,judging_id,kind,status,payload) VALUES($1,$2,'compile','pending','{}')")
        .bind(Uuid::now_v7()).bind(queued).execute(&db).await.unwrap();
    sqlx::query("INSERT INTO judgehosts(id,user_id,hostname,restrictions) VALUES($1,$2,$3,$4)")
        .bind(worker)
        .bind(bob)
        .bind(worker.to_string())
        .bind(json!({"contest_ids":[contest]}))
        .execute(&db)
        .await
        .unwrap();
    let claim_event = Uuid::now_v7();
    let claimed: Uuid =
        sqlx::query_scalar("SELECT judging_id FROM claim_judge_task_with_start($1,$2,$3)")
            .bind(worker)
            .bind(bob)
            .bind(claim_event)
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(claimed, queued);
    let mut running = open(
        &app,
        identity(outsider, Role::Jury),
        format!("{base}?view=jury"),
        Some(effective),
    )
    .await;
    assert!(frame(&mut running).await.contains("resumed"));
    let update = data(&frame(&mut running).await);
    assert_eq!(update["token"], claim_event.to_string());
    assert!(!update["sections"]
        .as_array()
        .unwrap()
        .contains(&json!("submissions")));
    assert_eq!(
        update["submission_changes"],
        json!([{
            "id":sub,"active_judging_id":queued,"valid":true,"status":"running","verdict":null,"score":null
        }])
    );

    let admission = append(&db, Some(contest), "submissions", sub).await;
    let mut admitted = open(
        &app,
        identity(outsider, Role::Jury),
        format!("{base}?view=jury"),
        Some(claim_event),
    )
    .await;
    assert!(frame(&mut admitted).await.contains("resumed"));
    let update = data(&frame(&mut admitted).await);
    assert_eq!(update["token"], admission.to_string());
    assert!(update["sections"]
        .as_array()
        .unwrap()
        .contains(&json!("submissions")));
    assert!(update.get("submission_changes").is_none());
}

#[tokio::test]
#[ignore = "requires a scratch PostgreSQL URL with workspace migrations applied"]
async fn ui_sse_balloon_delivery_is_a_scoped_row_patch() {
    let db = PgPool::connect(&std::env::var("DJ_CONTEST_TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let [contest, team, operator, problem, another_problem, first, second, created] =
        std::array::from_fn(|_| Uuid::now_v7());
    sqlx::query("INSERT INTO contests(id,external_id,name,public,lifecycle) VALUES($1,$2,'Balloon SSE',true,'started')")
        .bind(contest).bind(contest.to_string()).execute(&db).await.unwrap();
    sqlx::query(
        "INSERT INTO teams(id,contest_id,external_id,name) VALUES($1,$2,'balloons','Balloon team')",
    )
    .bind(team)
    .bind(contest)
    .execute(&db)
    .await
    .unwrap();
    for (balloon, problem) in [(first, problem), (second, another_problem)] {
        sqlx::query("INSERT INTO balloons(id,contest_id,team_id,problem_id) VALUES($1,$2,$3,$4)")
            .bind(balloon)
            .bind(contest)
            .bind(team)
            .bind(problem)
            .execute(&db)
            .await
            .unwrap();
    }
    let app = contest::router(db.clone());
    let seed = append(&db, Some(contest), "contests", contest).await;
    let base = format!("/api/contests/{contest}/updates");
    let actor = identity(operator, Role::Balloon);
    let mut updates = open(&app, actor.clone(), format!("{base}?view=ops"), Some(seed)).await;
    assert!(frame(&mut updates).await.contains("resumed"));
    async fn deliver(app: &Router, actor: AuthContext, contest: Uuid, balloon: Uuid) {
        let response = app
            .clone()
            .layer(Extension(actor))
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!(
                        "/api/contests/{contest}/balloons/{balloon}/deliver"
                    ))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
    }
    sqlx::query("UPDATE contests SET freeze_time=now()-interval '1 second' WHERE id=$1")
        .bind(contest).execute(&db).await.unwrap();
    deliver(&app, actor.clone(), contest, first).await;
    let (first_event, first_time):(Uuid,chrono::DateTime<chrono::Utc>) =
        sqlx::query_as("SELECT e.id,b.delivered_at FROM events e JOIN balloons b ON b.id=e.entity_id WHERE e.contest_id=$1 AND e.entity_type='balloons' AND e.op='update' AND b.id=$2")
            .bind(contest).bind(first).fetch_one(&db).await.unwrap();
    let delivered = frame(&mut updates).await;
    assert!(delivered.lines().any(|line| line
        .strip_prefix("id:")
        .is_some_and(|token| token.trim() == first_event.to_string())));
    assert_eq!(
        data(&delivered),
        json!({"sections":[],"token":first_event,"balloon_deliveries":[{"id":first,"delivered_at":first_time}]})
    );

    drop(updates);
    deliver(&app, actor, contest, second).await;
    let second_time: chrono::DateTime<chrono::Utc> =
        sqlx::query_scalar("SELECT delivered_at FROM balloons WHERE id=$1")
            .bind(second)
            .fetch_one(&db)
            .await
            .unwrap();
    let create_event = append(&db, Some(contest), "balloons", created).await;
    let mut resumed = open(
        &app,
        identity(operator, Role::Balloon),
        format!("{base}?view=ops&since_token={first_event}"),
        None,
    )
    .await;
    assert!(frame(&mut resumed).await.contains("resumed"));
    assert_eq!(
        data(&frame(&mut resumed).await),
        json!({"sections":["balloons"],"token":create_event,"balloon_deliveries":[{"id":second,"delivered_at":second_time}]})
    );

    let visible = append(&db, Some(contest), "contests", contest).await;
    let mut public = open(&app, AuthContext::anonymous(), base, Some(seed)).await;
    assert!(frame(&mut public).await.contains("resumed"));
    assert_eq!(
        data(&frame(&mut public).await),
        json!({"sections":["contest","scoreboard"],"token":visible})
    );
}

#[tokio::test]
#[ignore = "requires a scratch PostgreSQL URL with workspace migrations applied"]
async fn balloon_stream_projects_late_earlier_solve_without_snapshot() {
    let db = PgPool::connect(&std::env::var("DJ_CONTEST_TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let [contest, early, late, user, problem, version, language, sub_a, sub_b, judge_a, judge_b] =
        std::array::from_fn(|_| Uuid::now_v7());
    sqlx::query("INSERT INTO contests(id,external_id,name,lifecycle,start_time,end_time) VALUES($1,$2,'Live balloons','active',now()-interval '1 hour',now()+interval '1 hour')")
        .bind(contest).bind(contest.to_string()).execute(&db).await.unwrap();
    sqlx::query("INSERT INTO teams(id,contest_id,external_id,name,location) VALUES($1,$3,'a','Early','A-1'),($2,$3,'b','Late','B-1')")
        .bind(early).bind(late).bind(contest).execute(&db).await.unwrap();
    sqlx::query(
        "INSERT INTO users(id,username,password_hash,roles) VALUES($1,$2,'unused',ARRAY['jury'])",
    )
    .bind(user)
    .bind(user.to_string())
    .execute(&db)
    .await
    .unwrap();
    sqlx::query("INSERT INTO problems(id,external_id,name) VALUES($1,$2,'Problem')")
        .bind(problem)
        .bind(problem.to_string())
        .execute(&db)
        .await
        .unwrap();
    sqlx::query("INSERT INTO problem_versions(id,problem_id,manifest_hash,limits,validation_mode,testcases) VALUES($1,$2,'fixture','{}','default','[]')")
        .bind(version).bind(problem).execute(&db).await.unwrap();
    sqlx::query("INSERT INTO languages(id,name,extensions,compile_exec_hash) VALUES($1,$2,ARRAY['cpp'],'fixture')")
        .bind(language).bind(language.to_string()).execute(&db).await.unwrap();
    sqlx::query("INSERT INTO contest_problems(contest_id,problem_id,short_name,color) VALUES($1,$2,'A','#ffaabb')")
        .bind(contest).bind(problem).execute(&db).await.unwrap();
    sqlx::query("INSERT INTO submissions(id,contest_id,problem_id,problem_version_id,team_id,user_id,language_id,files_manifest,created_at) VALUES
        ($1,$5,$6,$7,$3,$8,$9,'[]',now()-interval '20 min'),
        ($2,$5,$6,$7,$4,$8,$9,'[]',now()-interval '10 min')")
        .bind(sub_a).bind(sub_b).bind(early).bind(late).bind(contest).bind(problem)
        .bind(version).bind(user).bind(language).execute(&db).await.unwrap();
    sqlx::query(
        "INSERT INTO judgings(id,submission_id,status) VALUES($1,$3,'running'),($2,$4,'running')",
    )
    .bind(judge_a)
    .bind(judge_b)
    .bind(sub_a)
    .bind(sub_b)
    .execute(&db)
    .await
    .unwrap();
    sqlx::query("UPDATE submissions SET active_judging_id=CASE WHEN id=$1 THEN $3 ELSE $4 END WHERE id IN ($1,$2)")
        .bind(sub_a).bind(sub_b).bind(judge_a).bind(judge_b).execute(&db).await.unwrap();

    let app = contest::router(db.clone());
    let mut updates = open(
        &app,
        identity(user, Role::Balloon),
        format!("/api/contests/{contest}/updates?view=ops"),
        None,
    )
    .await;
    assert_eq!(
        data(&frame(&mut updates).await)["sections"],
        json!(["contest", "balloons"])
    );
    for (judge, team, name, location) in [
        (judge_b, late, "Late", "B-1"),
        (judge_a, early, "Early", "A-1"),
    ] {
        sqlx::query("WITH solved AS (UPDATE judgings SET status='done',verdict='AC' WHERE id=$2 RETURNING id)
            INSERT INTO events(id,contest_id,entity_type,entity_id,op,payload)
            SELECT $3,$1,'judgings',id,'update','{\"verdict\":\"AC\"}' FROM solved")
            .bind(contest).bind(judge).bind(Uuid::now_v7()).execute(&db).await.unwrap();
        let created = data(&frame(&mut updates).await);
        assert_eq!(created["sections"], json!([]));
        assert_eq!(
            created["balloon_first_solves"],
            json!([{"problem_id":problem,"team_id":team}])
        );
        let row = &created["balloon_upserts"][0];
        assert_eq!(
            row,
            &json!({
                "id":row["id"],"contest_id":contest,"team_id":team,"problem_id":problem,
                "delivered_at":null,"team_name":name,"location":location,"problem_label":"A",
                "color":"#ffaabb","first_to_solve":true
            })
        );
        assert!(row["id"].is_string());
    }
    let stored: i64 = sqlx::query_scalar("SELECT count(*) FROM balloons WHERE contest_id=$1")
        .bind(contest)
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(stored, 2);
}
