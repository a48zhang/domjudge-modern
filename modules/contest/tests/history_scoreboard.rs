use axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
    Extension, Router,
};
use identity::{AuthContext, Role};
use serde_json::Value;
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

async fn scoreboard(app: &Router, contest: Uuid, suffix: &str) -> Value {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/contests/{contest}/scoreboard{suffix}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 128 * 1024).await.unwrap();
    assert_eq!(
        status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&bytes)
    );
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database with the workspace migrations applied"]
async fn imported_scoreboard_reads_effective_outcomes_and_does_not_mix_live_submissions() {
    let db = PgPool::connect(&std::env::var("DJ_CONTEST_TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let [old, live, old_team, live_team, user, problem, version, lang, old_s, live_s, original_s] =
        std::array::from_fn::<_, 11, _>(|_| Uuid::now_v7());
    let mut tx = db.begin().await.unwrap();
    for (sql, ids) in [
        ("INSERT INTO contests(id,external_id,name,lifecycle,public,start_time,start_time_enabled,freeze_time,end_time,history_source_contest_id)
          VALUES (($1::uuid[])[1],($1::uuid[])[1]::text,'Archived','finalized',true,now()-interval '2 hours',true,now()-interval '1 hour',now()-interval '15 minutes','source:2026'),
                 (($1::uuid[])[2],($1::uuid[])[2]::text,'Live','started',true,now()-interval '2 hours',true,NULL,NULL,NULL)", vec![old,live]),
        ("INSERT INTO users(id,username,password_hash,roles) VALUES(($1::uuid[])[1],($1::uuid[])[1]::text,'unused',ARRAY['jury'])", vec![user]),
        ("INSERT INTO teams(id,contest_id,external_id,name)
          VALUES(($1::uuid[])[1],($1::uuid[])[2],'old-team','Archived team'),
                (($1::uuid[])[3],($1::uuid[])[4],'live-team','Live team')", vec![old_team,old,live_team,live]),
        ("INSERT INTO problems(id,external_id,name) VALUES(($1::uuid[])[1],($1::uuid[])[1]::text,'Problem A')", vec![problem]),
        ("INSERT INTO problem_versions(id,problem_id,manifest_hash,limits,validation_mode,testcases)
          VALUES(($1::uuid[])[1],($1::uuid[])[2],'manifest','{}','default','[]')", vec![version,problem]),
        ("INSERT INTO languages(id,name,extensions,compile_exec_hash) VALUES(($1::uuid[])[1],($1::uuid[])[1]::text,ARRAY['cpp'],'compiler')", vec![lang]),
        ("INSERT INTO contest_problems(contest_id,problem_id,short_name)
          VALUES(($1::uuid[])[1],($1::uuid[])[3],'A'),(($1::uuid[])[2],($1::uuid[])[3],'A')", vec![old,live,problem]),
        ("INSERT INTO submissions(id,contest_id,problem_id,problem_version_id,team_id,user_id,language_id,files_manifest,active_judging_id,created_at)
          VALUES(($1::uuid[])[1],($1::uuid[])[2],($1::uuid[])[3],($1::uuid[])[4],($1::uuid[])[5],($1::uuid[])[6],($1::uuid[])[7],'[]',($1::uuid[])[1],now()-interval '115 minutes'),
                (($1::uuid[])[8],($1::uuid[])[9],($1::uuid[])[3],($1::uuid[])[4],($1::uuid[])[10],($1::uuid[])[6],($1::uuid[])[7],'[]',($1::uuid[])[8],now()-interval '108 minutes')",
          vec![old_s,old,problem,version,old_team,user,lang,live_s,live,live_team]),
        ("INSERT INTO judgings(id,submission_id,verdict,status)
          VALUES(($1::uuid[])[1],($1::uuid[])[1],'AC','done'),(($1::uuid[])[2],($1::uuid[])[2],'AC','done')", vec![old_s,live_s]),
        ("INSERT INTO judging_history_submissions(contest_id,source_contest_id,external_id,team_id,problem_id,language_id,submitted_at,effective_judgement_id,frame)
          VALUES(($1::uuid[])[1],'source:2026','opaque/first',($1::uuid[])[2],($1::uuid[])[3],($1::uuid[])[4],now()-interval '78 minutes','j:effective-wa','{}'),
                (($1::uuid[])[1],'source:2026',($1::uuid[])[5]::text,($1::uuid[])[2],($1::uuid[])[3],($1::uuid[])[4],now()-interval '55 minutes','j:effective-ac','{}')",
          vec![old,old_team,problem,lang,original_s]),
        ("INSERT INTO judging_history_judgements(contest_id,source_contest_id,external_id,submission_id,verdict,score,frame)
          VALUES(($1::uuid[])[1],'source:2026','j:effective-wa','opaque/first','WA',40.25,'{}'),
                (($1::uuid[])[1],'source:2026','j:later-but-inactive','opaque/first','AC',100,'{}'),
                (($1::uuid[])[1],'source:2026','j:effective-ac',($1::uuid[])[2]::text,'AC',80.5,'{}')",vec![old,original_s]),
        ("UPDATE judging_history_judgements SET started_at=now() WHERE contest_id=($1::uuid[])[1] AND external_id='j:later-but-inactive'",vec![old]),
        ("INSERT INTO judging_history_runs(contest_id,source_contest_id,external_id,judgement_id,ordinal,verdict,run_time,frame)
          VALUES(($1::uuid[])[1],'source:2026','run:ac','j:effective-wa',1,'AC',0.01,'{}')",vec![old]),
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
    let frozen = scoreboard(&public, old, "").await;
    let row = &frozen["rows"][0];
    assert_eq!(row["team_id"], old_team.to_string());
    assert_eq!(row["solved_count"], 0);
    assert_eq!(row["cells"][0]["attempts"], 1);
    assert_eq!(row["cells"][0]["pending"], 1);
    assert_eq!(row["cells"][0]["first_to_solve"], false);

    let full = scoreboard(&jury, old, "/jury").await;
    let row = &full["rows"][0];
    assert_eq!(row["rank"], 1);
    assert_eq!(row["solved_count"], 1);
    assert_eq!(row["penalty"], 85); // 65 original contest minutes + 20 for effective WA.
    assert_eq!(row["cells"][0]["time"], 65);
    assert_eq!(row["cells"][0]["attempts"], 2);
    assert_eq!(row["cells"][0]["first_to_solve"], true);

    let ordinary = scoreboard(&public, live, "").await;
    assert_eq!(ordinary["rows"][0]["solved_count"], 1);
    assert_eq!(ordinary["rows"][0]["penalty"], 12);
    assert_eq!(ordinary["rows"][0]["cells"][0]["attempts"], 1);

    sqlx::query("UPDATE contests SET unfreeze_time=now()-interval '1 minute', scoring_mode='ioi' WHERE id=$1")
        .bind(old)
        .execute(&db)
        .await
        .unwrap();
    let thawed = scoreboard(&public, old, "").await;
    assert_eq!(thawed["rows"][0]["points"], 80.5);
    assert_eq!(thawed["rows"][0]["cells"][0]["pending"], 0);
}
