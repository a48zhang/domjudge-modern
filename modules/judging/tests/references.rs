use axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
    Router,
};
use identity::{AuthContext, Role};
use object_store::{memory::InMemory, path::Path, ObjectStore};
use serde_json::{json, Value};
use sqlx::PgPool;
use std::sync::Arc;
use tower::ServiceExt;
use uuid::{uuid, Uuid};

const ACTOR: Uuid = uuid!("10000000-0000-7000-8000-000000000003");
const PROBLEM: Uuid = uuid!("30000000-0000-7000-8000-000000000001");
const VERSION: Uuid = uuid!("30000000-0000-7000-8000-000000000002");

async fn results(app: &Router, problem: Uuid, role: Role) -> (StatusCode, Value) {
    let response = app
        .clone()
        .oneshot(
            Request::get(format!(
                "/api/judging/problems/{problem}/versions/{VERSION}/references"
            ))
            .extension(AuthContext {
                user_id: Some(ACTOR),
                roles: vec![role],
            })
            .body(Body::empty())
            .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

#[tokio::test]
#[ignore = "requires a fresh migrated disposable PostgreSQL database via DJ_JUDGING_TEST_URL"]
async fn reference_manifest_lists_unscheduled_and_only_effective_results() {
    let db = PgPool::connect(&std::env::var("DJ_JUDGING_TEST_URL").unwrap())
        .await
        .unwrap();
    let seeded = include_str!("leases.sql")
        .split_once("BEGIN;")
        .unwrap()
        .1
        .split_once("INSERT INTO submissions")
        .unwrap()
        .0;
    sqlx::raw_sql(seeded).execute(&db).await.unwrap();
    sqlx::query(r#"UPDATE problem_versions SET testcases='[{"id":"data/secret/a","input":{"sha256":"input"},"answer":{"sha256":"answer"}},{"id":"data/secret/b","input":{"sha256":"input"},"answer":{"sha256":"answer"}}]'"#)
        .execute(&db).await.unwrap();
    let store = Arc::new(InMemory::new());
    let references = [
        ("submissions/mixed-verdicts/legacy-score.cpp", "CORRECT"),
        ("submissions/mixed-verdicts/numeric.cpp", "0.75"),
        ("submissions/time_limit_exceeded/mismatch.cpp", "TIMELIMIT"),
        ("submissions/wrong_answer/pending.cpp", "WRONG-ANSWER"),
        ("submissions/run_time_error/not-scheduled.zzz", "RUN-ERROR"),
    ];
    let scored = [
        ("submissions/score/zero.cpp", (0.0, 0.0), Some(0.0), "match"),
        (
            "submissions/score/closed.cpp",
            (0.5, 1.25),
            Some(1.25),
            "match",
        ),
        (
            "submissions/score/outside.cpp",
            (0.5, 1.25),
            Some(1.2500001),
            "mismatch",
        ),
        (
            "submissions/score/unscored.cpp",
            (0.0, 0.0),
            None,
            "unavailable",
        ),
    ];
    let case_refs = [
        (
            "submissions/cases/match.cpp",
            Some("MLE"),
            Some("AC"),
            false,
            "match",
        ),
        (
            "submissions/cases/forbidden.cpp",
            Some("OLE"),
            Some("AC"),
            false,
            "mismatch",
        ),
        (
            "submissions/cases/required.cpp",
            Some("AC"),
            Some("AC"),
            false,
            "mismatch",
        ),
        (
            "submissions/cases/skipped.cpp",
            Some("AC"),
            None,
            false,
            "unavailable",
        ),
        (
            "submissions/cases/unverified.cpp",
            Some("RTE"),
            Some("AC"),
            true,
            "unavailable",
        ),
    ];
    // Equal aggregate verdicts can mask scope violations; exercise the
    // modern predefined rules as effective runs, not legacy aggregate labels.
    let categories = [
        (
            "submissions/rejected/rejected.cpp",
            ["AC", "TLE"],
            "TLE",
            &["AC", "WA", "TLE", "RTE"][..],
            &["RTE", "TLE", "WA"][..],
            false,
            "match",
        ),
        (
            "submissions/wrong_answer/aggregate_wa.cpp",
            ["WA", "TLE"],
            "WA",
            &["AC", "WA"][..],
            &["WA"][..],
            false,
            "mismatch",
        ),
        (
            "submissions/wrong_answer/scoped.cpp",
            ["WA", "AC"],
            "WA",
            &["AC", "WA"][..],
            &["WA"][..],
            true,
            "mismatch",
        ),
        (
            "submissions/brute_force/allowed.cpp",
            ["RTE", "TLE"],
            "RTE",
            &["AC", "RTE", "TLE"][..],
            &["RTE", "TLE"][..],
            false,
            "match",
        ),
        (
            "submissions/brute_force/forbidden.cpp",
            ["WA", "RTE"],
            "RTE",
            &["AC", "RTE", "TLE"][..],
            &["RTE", "TLE"][..],
            false,
            "mismatch",
        ),
    ];
    let manifest = json!({"reference_submissions": references.iter().map(|(path, verdict)| json!({
        "path":path,"files":[{"path":path,"sha256":"a".repeat(64)}],"expected_verdicts":[verdict]
    })).chain(scored.iter().map(|(path,(min,max),_,_)| json!({
        "path":path,"files":[{"path":path,"sha256":"b".repeat(64)}],"expected_verdicts":[],
        "expected_score":{"min":min,"max":max}
    }))).chain(case_refs.iter().map(|(path,_,_,unverified,_)| json!({
        "path":path,"files":[{"path":path,"sha256":"c".repeat(64)}],"expected_verdicts":[],
        "testcase_expectations":[{
            "scope":"secret",
            "testcase_ids":["data/secret/a","data/secret/b"],
            "permitted":["AC","RTE"],
            "required":["RTE"]
        }],
        "unverified_expectations": if *unverified {
            json!([{"scope":"secret","kind":"group_score"}])
        } else { json!([]) },
    }))).chain(categories.iter().map(|(path, _, _, permitted, required, scoped, _)| {
        let mut rules = vec![json!({"scope":null,"testcase_ids":["data/secret/a","data/secret/b"],
                                  "permitted":permitted,"required":required})];
        if *scoped {
            rules.push(json!({"scope":"secret/a","testcase_ids":["data/secret/a"],"permitted":["AC"]}));
        }
        json!({"path":path,"files":[{"path":path,"sha256":"d".repeat(64)}],
               "expected_verdicts":[],"testcase_expectations":rules})
    })).collect::<Vec<_>>()});
    store
        .put(
            &Path::from("blobs/sha256/fixture"),
            manifest.to_string().into(),
        )
        .await
        .unwrap();
    assert_eq!(
        domjudge_judging::schedule_reference_submissions(
            &db,
            store.as_ref(),
            ACTOR,
            PROBLEM,
            VERSION,
            &manifest
        )
        .await
        .unwrap(),
        4 + scored.len() + case_refs.len() + categories.len()
    );
    sqlx::raw_sql(
        r#"
        UPDATE judgings j SET status='done', verdict='AC', score=0.75 FROM submissions s
        WHERE j.id=s.active_judging_id AND s.reference_path IN
          ('submissions/mixed-verdicts/legacy-score.cpp','submissions/mixed-verdicts/numeric.cpp','submissions/time_limit_exceeded/mismatch.cpp');
        INSERT INTO judgings(id,submission_id,status,verdict)
          SELECT '40000000-0000-7000-8000-000000000099', id,'done','WA' FROM submissions
          WHERE reference_path='submissions/mixed-verdicts/legacy-score.cpp';
    "#,
    )
    .execute(&db)
    .await
    .unwrap();
    for (path, _, actual, _) in &scored {
        sqlx::query("UPDATE judgings j SET status='done', verdict='AC', score=$2 FROM submissions s WHERE j.id=s.active_judging_id AND s.reference_path=$1")
            .bind(path).bind(actual).execute(&db).await.unwrap();
    }
    sqlx::query("INSERT INTO judgings(id,submission_id,status,verdict,score) SELECT $1,id,'done','AC',9 FROM submissions WHERE reference_path='submissions/score/zero.cpp'")
        .bind(Uuid::now_v7()).execute(&db).await.unwrap();
    for (path, left, right, _, _) in case_refs {
        let judging: Uuid = sqlx::query_scalar(
            "UPDATE judgings j SET status='done',verdict='AC' FROM submissions s WHERE s.active_judging_id=j.id AND s.reference_path=$1 RETURNING j.id")
            .bind(path).fetch_one(&db).await.unwrap();
        for (testcase, verdict) in [("data/secret/a", left), ("data/secret/b", right)] {
            if let Some(verdict) = verdict {
                sqlx::query(r#"
                    WITH finished AS (
                      UPDATE judge_tasks SET status='done',result=jsonb_build_object('verdict',$3::text)
                      WHERE judging_id=$1 AND testcase_id=$2 RETURNING id,judging_id,testcase_id
                    )
                    INSERT INTO runs(id,task_id,judging_id,testcase_id,verdict)
                    SELECT $4,id,judging_id,testcase_id,$3 FROM finished"#)
                    .bind(judging).bind(testcase).bind(verdict).bind(Uuid::now_v7())
                    .execute(&db).await.unwrap();
            } else {
                sqlx::query("UPDATE judge_tasks SET status='skipped' WHERE judging_id=$1 AND testcase_id=$2")
                    .bind(judging).bind(testcase).execute(&db).await.unwrap();
            }
        }
        sqlx::query("UPDATE judge_tasks SET status='done' WHERE judging_id=$1 AND kind='compile'")
            .bind(judging)
            .execute(&db)
            .await
            .unwrap();
    }
    for (path, verdicts, aggregate, _, _, _, _) in categories {
        let judging: Uuid = sqlx::query_scalar(
            "UPDATE judgings j SET status='done',verdict=$2 FROM submissions s WHERE s.active_judging_id=j.id AND s.reference_path=$1 RETURNING j.id")
            .bind(path).bind(aggregate).fetch_one(&db).await.unwrap();
        for (testcase, verdict) in ["data/secret/a", "data/secret/b"].into_iter().zip(verdicts) {
            sqlx::query(
                r#"
                WITH finished AS (
                  UPDATE judge_tasks SET status='done',result=jsonb_build_object('verdict',$3::text)
                  WHERE judging_id=$1 AND testcase_id=$2 RETURNING id,judging_id,testcase_id
                )
                INSERT INTO runs(id,task_id,judging_id,testcase_id,verdict)
                SELECT $4,id,judging_id,testcase_id,$3 FROM finished"#,
            )
            .bind(judging)
            .bind(testcase)
            .bind(verdict)
            .bind(Uuid::now_v7())
            .execute(&db)
            .await
            .unwrap();
        }
        sqlx::query("UPDATE judge_tasks SET status='done' WHERE judging_id=$1 AND kind='compile'")
            .bind(judging)
            .execute(&db)
            .await
            .unwrap();
    }
    // A non-effective judgement carrying a disagreeing run must not take part.
    let alternate = Uuid::now_v7();
    let task = Uuid::now_v7();
    sqlx::query(r#"
        WITH staged AS (
          INSERT INTO judgings(id,submission_id,status,verdict)
          SELECT $1,id,'done','WA' FROM submissions WHERE reference_path='submissions/cases/match.cpp' RETURNING id
        ), child AS (
          INSERT INTO judge_tasks(id,judging_id,kind,testcase_id,status,payload)
          SELECT $2,id,'testcase','data/secret/a','done','{}' FROM staged RETURNING id,judging_id,testcase_id
        )
        INSERT INTO runs(id,task_id,judging_id,testcase_id,verdict)
        SELECT $3,id,judging_id,testcase_id,'WA' FROM child"#)
        .bind(alternate).bind(task).bind(Uuid::now_v7()).execute(&db).await.unwrap();
    let app = domjudge_judging::router_with_store(db, store);
    assert_eq!(
        results(&app, PROBLEM, Role::Team).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        results(&app, Uuid::nil(), Role::Admin).await.0,
        StatusCode::NOT_FOUND
    );
    let (status, body) = results(&app, PROBLEM, Role::Jury).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let rows = body.as_array().unwrap();
    assert_eq!(
        rows.len(),
        references.len() + scored.len() + case_refs.len() + categories.len()
    );
    for (row, ((path, expected), (actual, disposition))) in
        rows.iter().zip(references.into_iter().zip([
            (Some("AC"), "match"),
            (Some("AC"), "mismatch"),
            (Some("AC"), "mismatch"),
            (None, "pending"),
            (None, "unavailable"),
        ]))
    {
        assert_eq!(row["path"], path);
        assert_eq!(row["expected_verdicts"], json!([expected]));
        assert_eq!(row["actual_verdict"], json!(actual));
        assert_eq!(row["disposition"], disposition);
        assert_eq!(row["submission_id"].is_null(), disposition == "unavailable");
    }
    for (row, (path, (min, max), actual, disposition)) in
        rows.iter().skip(references.len()).zip(scored)
    {
        assert_eq!(row["path"], path);
        assert_eq!(row["expected_score"], json!({"min":min,"max":max}));
        assert_eq!(row["actual_score"], json!(actual));
        assert_eq!(row["disposition"], disposition);
        assert!(row["submission_id"].is_string());
    }
    for (row, (path, _, _, unverified, disposition)) in rows
        .iter()
        .skip(references.len() + scored.len())
        .zip(case_refs)
    {
        assert_eq!(row["path"], path);
        assert_eq!(row["disposition"], disposition);
        let check = &row["testcase_expectations"][0];
        assert_eq!(check["testcase_count"], 2);
        assert_eq!(check["scope"], "secret");
        assert_eq!(check["permitted"], json!(["AC", "RTE"]));
        assert_eq!(check["required"], json!(["RTE"]));
        if unverified {
            assert_eq!(check["disposition"], "match");
            assert_eq!(
                row["unverified_expectations"],
                json!([{"scope":"secret","kind":"group_score"}])
            );
        } else {
            assert_eq!(check["disposition"], disposition);
            assert_eq!(row["unverified_expectations"], json!([]));
        }
    }
    for (row, (path, _, aggregate, _, _, scoped, disposition)) in rows
        .iter()
        .skip(rows.len() - categories.len())
        .zip(categories)
    {
        assert_eq!(row["path"], path);
        assert_eq!(row["actual_verdict"], aggregate);
        assert_eq!(row["disposition"], disposition);
        assert_eq!(
            row["testcase_expectations"][0]["disposition"],
            if scoped { "match" } else { disposition }
        );
        if scoped {
            assert_eq!(row["testcase_expectations"][1]["disposition"], "mismatch");
        }
    }
}
