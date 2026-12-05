use axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
    Extension, Router,
};
use identity::{AuthContext, Role};
use serde_json::Value;
use sqlx::PgPool;
use std::io::Cursor;
use tower::ServiceExt;
use uuid::Uuid;

async fn get(app: &Router, url: &str) -> (StatusCode, axum::body::Bytes) {
    let reply = app
        .clone()
        .oneshot(Request::builder().uri(url).body(Body::empty()).unwrap())
        .await
        .unwrap();
    (
        reply.status(),
        to_bytes(reply.into_body(), 512 * 1024).await.unwrap(),
    )
}

async fn document(app: &Router, url: &str) -> Value {
    let (status, body) = get(app, url).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "{url}: {}",
        String::from_utf8_lossy(&body)
    );
    serde_json::from_slice(&body).unwrap()
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database with workspace migrations applied"]
async fn native_ccs_history_projects_source_ids_and_respects_existing_freeze() {
    let db = PgPool::connect(&std::env::var("DJ_CONTEST_TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let [contest, team, secret_team, group, problem, version, language, user, live, later] =
        std::array::from_fn::<_, 10, _>(|_| Uuid::now_v7());
    let mut tx = db.begin().await.unwrap();
    for (sql, ids) in [
        ("INSERT INTO contests(id,external_id,name,scoring_mode,lifecycle,start_time,start_time_enabled,freeze_time,end_time,public,history_source_contest_id)
          VALUES(($1::uuid[])[1],($1::uuid[])[1]::text,'History','ioi','finalized',now()-interval '2 hours',true,now()-interval '1 hour',now()-interval '10 minutes',true,'bound')", vec![contest]),
        ("INSERT INTO team_categories(id,contest_id,external_id,name,hidden)
          VALUES(($1::uuid[])[1],($1::uuid[])[2],'secret','Secret',true)",vec![group,contest]),
        ("INSERT INTO teams(id,contest_id,category_id,external_id,name)
          VALUES(($1::uuid[])[1],($1::uuid[])[3],NULL,'team','Public team'),
                (($1::uuid[])[2],($1::uuid[])[3],($1::uuid[])[4],'hidden','Hidden team')", vec![team,secret_team,contest,group]),
        ("INSERT INTO problems(id,external_id,name) VALUES(($1::uuid[])[1],($1::uuid[])[1]::text,'Task')", vec![problem]),
        ("INSERT INTO problem_versions(id,problem_id,manifest_hash,limits,validation_mode,testcases)
          VALUES(($1::uuid[])[1],($1::uuid[])[2],'manifest','{}','default','[]')",vec![version,problem]),
        ("INSERT INTO contest_problems(contest_id,problem_id,short_name) VALUES(($1::uuid[])[1],($1::uuid[])[2],'A')",vec![contest,problem]),
        ("INSERT INTO languages(id,name,extensions,compile_exec_hash) VALUES(($1::uuid[])[1],($1::uuid[])[1]::text,ARRAY['cpp'],'compiler')",vec![language]),
        ("INSERT INTO users(id,username,password_hash,roles) VALUES(($1::uuid[])[1],($1::uuid[])[1]::text,'unused',ARRAY['jury'])",vec![user]),
        ("INSERT INTO submissions(id,contest_id,problem_id,problem_version_id,team_id,user_id,language_id,files_manifest,active_judging_id)
          VALUES(($1::uuid[])[1],($1::uuid[])[2],($1::uuid[])[3],($1::uuid[])[4],($1::uuid[])[5],($1::uuid[])[6],($1::uuid[])[7],'[]',($1::uuid[])[1])",
          vec![live,contest,problem,version,team,user,language]),
        ("INSERT INTO judgings(id,submission_id,verdict,status) VALUES(($1::uuid[])[1],($1::uuid[])[1],'AC','done')",vec![live]),
        (r#"INSERT INTO judging_history_submissions(contest_id,source_contest_id,external_id,team_id,problem_id,language_id,submitted_at,effective_judgement_id,frame,entry_point)
          VALUES(($1::uuid[])[1],'bound','source:q',($1::uuid[])[2],($1::uuid[])[4],($1::uuid[])[5],now()-interval '90 minutes','judge:wa','{"team_id":"not-local","contest_time":"0:30:00.000","files":[{"href":"https://archive.invalid/private"}]}','Main'),
                (($1::uuid[])[1],'bound',($1::uuid[])[6]::text,($1::uuid[])[2],($1::uuid[])[4],($1::uuid[])[5],now()-interval '5 minutes','judge:late','{}',NULL),
                (($1::uuid[])[1],'bound','source:hidden',($1::uuid[])[3],($1::uuid[])[4],($1::uuid[])[5],now()-interval '95 minutes','judge:hidden','{}',NULL),
                (($1::uuid[])[1],'unbound','source:unbound',($1::uuid[])[2],($1::uuid[])[4],($1::uuid[])[5],now()-interval '90 minutes',NULL,'{}',NULL)"#,
          vec![contest,team,secret_team,problem,language,later]),
        ("INSERT INTO judging_history_judgements(contest_id,source_contest_id,external_id,submission_id,verdict,score,started_at,finished_at,frame)
          VALUES(($1::uuid[])[1],'bound','judge:wa','source:q','WA',42.5,now()-interval '89 minutes',now()-interval '88 minutes','{}'),
                (($1::uuid[])[1],'bound','judge:other','source:q','AC',100,now()-interval '85 minutes',now()-interval '84 minutes','{}'),
                (($1::uuid[])[1],'bound','judge:late',($1::uuid[])[2]::text,'AC',100,now()-interval '4 minutes',now()-interval '3 minutes','{}'),
                (($1::uuid[])[1],'bound','judge:hidden','source:hidden','AC',100,now()-interval '94 minutes',now()-interval '93 minutes','{}')",vec![contest,later]),
        (r#"INSERT INTO judging_history_runs(contest_id,source_contest_id,external_id,judgement_id,ordinal,verdict,run_time,finished_at,frame)
          VALUES(($1::uuid[])[1],'bound','run:ac','judge:wa',7,'AC',0.000042,now()-interval '88 minutes','{"contest_time":"0:32:00.123","run_time":0.000042}'),
                (($1::uuid[])[1],'bound','run:old','judge:other',1,'AC',0.1,now()-interval '84 minutes','{}'),
                (($1::uuid[])[1],'bound','run:late','judge:late',1,'AC',0.1,now()-interval '3 minutes','{}'),
                (($1::uuid[])[1],'bound','run:hidden','judge:hidden',1,'AC',0.1,now()-interval '93 minutes','{}')"#,vec![contest]),
    ] {
        sqlx::query(sql).bind(ids).execute(&mut *tx).await.unwrap();
    }
    tx.commit().await.unwrap();

    let app = contest::router(db.clone());
    let public = app.clone().layer(Extension(AuthContext::anonymous()));
    let jury = app.layer(Extension(AuthContext {
        user_id: Some(user),
        roles: vec![Role::Jury],
    }));
    let base = format!("/api/ccs/contests/{contest}");
    let submissions = document(&public, &format!("{base}/submissions")).await;
    assert_eq!(submissions.as_array().unwrap().len(), 2);
    assert!(submissions
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["id"] == later.to_string()));
    let src = document(&public, &format!("{base}/submissions/source:q")).await;
    assert_eq!(src["team_id"], team.to_string());
    assert_eq!(src["problem_id"], problem.to_string());
    assert_eq!(src["language_id"], language.to_string());
    assert_eq!(src["entry_point"], "Main");
    assert_eq!(src["contest_time"], "0:30:00.000");
    assert!(src.get("files").is_none());
    assert_eq!(
        get(&jury, &format!("{base}/submissions/{live}")).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        get(&jury, &format!("{base}/submissions/source:unbound"))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    let effective = document(&public, &format!("{base}/judgements/judge:wa")).await;
    assert_eq!(effective["submission_id"], "source:q");
    assert_eq!(effective["judgement_type_id"], "WA");
    assert_eq!(effective["score"], 42.5);
    assert_eq!(
        get(&jury, &format!("{base}/judgements/judge:other"))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    let run = document(&public, &format!("{base}/runs/run:ac")).await;
    assert_eq!(run["judgement_id"], "judge:wa");
    assert_eq!(run["judgement_type_id"], "AC");
    assert_eq!(run["ordinal"], 7);
    assert_eq!(run["run_time"], 0.000042);
    assert_eq!(run["contest_time"], "0:32:00.123");
    assert_eq!(
        get(&jury, &format!("{base}/runs/run:old")).await.0,
        StatusCode::NOT_FOUND
    );
    for path in [
        "judgements/judge:late",
        "runs/run:late",
        "submissions/source:hidden",
        "judgements/judge:hidden",
        "runs/run:hidden",
    ] {
        let url = format!("{base}/{path}");
        assert_eq!(get(&public, &url).await.0, StatusCode::NOT_FOUND);
        assert_eq!(get(&jury, &url).await.0, StatusCode::OK);
    }
    let admin = contest::router(db.clone()).layer(Extension(AuthContext {
        user_id: Some(user),
        roles: vec![Role::Admin],
    }));
    let host = contest::router(db.clone()).layer(Extension(AuthContext {
        user_id: Some(user),
        roles: vec![Role::Judgehost],
    }));
    let reader = contest::router(db.clone()).layer(Extension(AuthContext {
        user_id: Some(user),
        roles: vec![Role::ApiReader],
    }));
    for prefix in ["/api", "/api/v4"] {
        let path = format!("{prefix}/contests/{contest}/submissions");
        for ordinary in [&jury, &reader, &public] {
            let rows = document(ordinary, &path).await;
            assert!(!rows
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["id"] == later.to_string()));
            assert_eq!(
                document(ordinary, &format!("{path}/{later}")).await["id"],
                later.to_string()
            );
            let requested = document(
                ordinary,
                &format!("{path}?ids%5B%5D={later}&ids%5B%5D={later}"),
            )
            .await;
            assert_eq!(requested.as_array().unwrap().len(), 1);
            assert_eq!(requested[0]["id"], later.to_string());
        }
        for worker in [&admin, &host] {
            let rows = document(worker, &path).await;
            assert!(rows
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["id"] == later.to_string()));
        }
        assert_eq!(
            get(
                &public,
                &format!("{path}?ids%5B%5D={later}&ids%5B%5D=missing")
            )
            .await
            .0,
            StatusCode::NOT_FOUND
        );
    }
    sqlx::query("UPDATE contests SET public=false WHERE id=$1")
        .bind(contest)
        .execute(&db)
        .await
        .unwrap();
    sqlx::query("UPDATE teams SET user_id=$2 WHERE id=$1")
        .bind(team)
        .bind(user)
        .execute(&db)
        .await
        .unwrap();
    let member = contest::router(db.clone()).layer(Extension(AuthContext {
        user_id: Some(user),
        roles: vec![Role::Team],
    }));
    let native = format!("/api/contests/{contest}/submissions");
    assert_eq!(get(&public, &native).await.0, StatusCode::NOT_FOUND);
    assert_eq!(
        document(&member, &native).await.as_array().unwrap().len(),
        1
    );
    assert_eq!(
        document(&member, &format!("{native}/{later}")).await["id"],
        later.to_string()
    );
    assert_eq!(
        get(&member, &format!("{native}/source:hidden")).await.0,
        StatusCode::NOT_FOUND
    );
    let (status, body) = get(&jury, &format!("/api/contests/{contest}/archive")).await;
    assert_eq!(status, StatusCode::OK);
    let mut zip = zip::ZipArchive::new(Cursor::new(body)).unwrap();
    for (name, expected) in [("judgements.json", &effective), ("runs.json", &run)] {
        let records: Vec<Value> = serde_json::from_reader(zip.by_name(name).unwrap()).unwrap();
        assert_eq!(records.len(), 3);
        assert!(records.contains(expected));
    }
}
