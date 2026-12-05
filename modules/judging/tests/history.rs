use chrono::{TimeZone, Utc};
use domjudge_judging::{
    history::{
        import, read, read_all_sources, read_sources, stage_source, ImportBatch, ImportError,
        Judgement, Run, Scope, Submission,
    },
    ArchiveSourceError,
};
use object_store::memory::InMemory;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

async fn target() -> (PgPool, Scope, Submission) {
    let pool = PgPool::connect(&std::env::var("DJ_JUDGING_TEST_URL").expect("scratch database"))
        .await
        .unwrap();
    let [contest_id, team_id, problem_id, language_id] =
        std::array::from_fn::<_, 4, _>(|_| Uuid::now_v7());
    sqlx::query("INSERT INTO contests(id,external_id,name) VALUES($1,$1::text,'History')")
        .bind(contest_id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO teams(id,contest_id,external_id,name) VALUES($1,$2,'mapped','Team without a local user')")
        .bind(team_id).bind(contest_id).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO problems(id,external_id,name) VALUES($1,$1::text,'Mapped problem')")
        .bind(problem_id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO contest_problems(contest_id,problem_id,short_name) VALUES($1,$2,'A')")
        .bind(contest_id)
        .bind(problem_id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO languages(id,name,extensions,compile_exec_hash) VALUES($1,$1::text,ARRAY['cpp'],'fixture')")
        .bind(language_id).execute(&pool).await.unwrap();
    let scope = Scope {
        contest_id,
        source_contest_id: "source-round".into(),
    };
    let submission = Submission {
        external_id: "upstream-s1".into(),
        team_id,
        problem_id,
        language_id,
        entry_point: Some("main.cpp".into()),
        submitted_at: Utc.timestamp_opt(1_770_000_000, 0).unwrap(),
        files: None,
        effective_judgement_id: None,
        frame: json!({"type":"submissions","id":"upstream-s1","data":{
            "id":"upstream-s1","team_id":"old-team","language_id":"cpp","problem_id":"old-problem","extension":"retained"
        }}),
    };
    (pool, scope, submission)
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database with the workspace migrations"]
async fn imported_source_is_normal_cas_and_never_scheduled() {
    let (pool, scope, mut submission) = target().await;
    let storage = InMemory::new();
    let source = b"int main(){return 0;}\0";
    submission.files = Some(vec![
        stage_source(&storage, false, "main.cpp".into(), source.as_slice().into())
            .await
            .unwrap(),
        stage_source(
            &storage,
            false,
            "helper.h".into(),
            b"// second\n".as_slice().into(),
        )
        .await
        .unwrap(),
    ]);
    let second_bytes = b"// other submission\n";
    let second = Submission {
        external_id: "upstream-s2".into(),
        files: Some(vec![stage_source(
            &storage,
            false,
            "other.cpp".into(),
            second_bytes.as_slice().into(),
        )
        .await
        .unwrap()]),
        ..submission.clone()
    };
    let omitted = Submission {
        external_id: "upstream-s3".into(),
        files: None,
        ..submission.clone()
    };
    let batch = ImportBatch {
        submissions: vec![submission.clone(), second.clone(), omitted.clone()],
        ..Default::default()
    };
    let mut connection = pool.acquire().await.unwrap();
    import(&mut connection, &scope, &batch).await.unwrap();
    import(&mut connection, &scope, &batch).await.unwrap();
    assert_eq!(
        read(&pool, &scope).await.unwrap().submissions,
        [submission.clone(), second.clone(), omitted.clone()]
    );
    let files = read_sources(&pool, &storage, &scope, &submission.external_id, 100)
        .await
        .unwrap();
    assert_eq!(
        files,
        [
            ("main.cpp".into(), source.to_vec()),
            ("helper.h".into(), b"// second\n".to_vec())
        ]
    );
    assert_eq!(
        read_sources(&pool, &storage, &scope, &submission.external_id, 5).await,
        Err(ArchiveSourceError::TooLarge)
    );
    let wrong_scope = Scope {
        source_contest_id: "other-round".into(),
        ..scope.clone()
    };
    assert_eq!(
        read_sources(&pool, &storage, &wrong_scope, &submission.external_id, 100).await,
        Err(ArchiveSourceError::Missing)
    );
    let ids = [
        second.external_id.clone(),
        omitted.external_id.clone(),
        submission.external_id.clone(),
    ];
    let used = source.len() + b"// second\n".len() + second_bytes.len();
    assert_eq!(
        read_all_sources(&pool, &storage, &scope, &ids, used)
            .await
            .unwrap(),
        [
            (
                second.external_id,
                vec![("other.cpp".into(), second_bytes.to_vec())]
            ),
            (submission.external_id.clone(), files)
        ]
    );
    assert_eq!(
        read_all_sources(&pool, &storage, &scope, &ids, used - 1).await,
        Err(ArchiveSourceError::TooLarge)
    );
    assert_eq!(
        read_all_sources(&pool, &storage, &wrong_scope, &ids, used).await,
        Err(ArchiveSourceError::Missing)
    );
    assert_eq!(
        read_sources(&pool, &storage, &scope, &omitted.external_id, used).await,
        Err(ArchiveSourceError::Missing)
    );
    let effect:(i64,i64,i64,Option<Uuid>) = sqlx::query_as(
        "SELECT
           (SELECT count(*) FROM submissions WHERE contest_id=$1),
           (SELECT count(*) FROM judge_tasks q JOIN judgings j ON j.id=q.judging_id JOIN submissions s ON s.id=j.submission_id WHERE s.contest_id=$1),
           (SELECT count(*) FROM runs r JOIN judgings j ON j.id=r.judging_id JOIN submissions s ON s.id=j.submission_id WHERE s.contest_id=$1),
           (SELECT user_id FROM teams WHERE id=$2)"
    ).bind(scope.contest_id).bind(submission.team_id).fetch_one(&pool).await.unwrap();
    assert_eq!(effect, (0, 0, 0, None));
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database with the workspace migrations"]
async fn effective_judgement_is_the_source_selection_and_conflicts_rollback() {
    let (pool, scope, mut submission) = target().await;
    submission.effective_judgement_id = Some("j-old".into());
    let old = Judgement {
        external_id: "j-old".into(),
        submission_id: submission.external_id.clone(),
        verdict: Some("WA".into()),
        score: Some(40.25),
        started_at: None,
        finished_at: None,
        frame: json!({"type":"judgements","id":"j-old","data":{"score":40.25}}),
    };
    let newer = Judgement {
        external_id: "j-new".into(),
        verdict: Some("AC".into()),
        score: Some(100.0),
        finished_at: Some(submission.submitted_at + chrono::Duration::minutes(2)),
        frame: json!({"type":"judgements","id":"j-new","data":{"score":100.0}}),
        ..old.clone()
    };
    let run = Run {
        external_id: "up-run".into(),
        judgement_id: old.external_id.clone(),
        ordinal: 1,
        verdict: Some("AC".into()),
        run_time: Some(0.012),
        finished_at: None,
        frame: json!({"type":"runs","id":"up-run","data":{"judgement_id":"j-old","ordinal":1}}),
    };
    let batch = ImportBatch {
        submissions: vec![submission.clone()],
        judgements: vec![old.clone(), newer.clone()],
        runs: vec![run.clone()],
    };
    let mut connection = pool.acquire().await.unwrap();
    import(&mut connection, &scope, &batch).await.unwrap();
    let original = read(&pool, &scope).await.unwrap();
    assert_eq!(original.effective, [old]);
    assert_eq!(original.judgements.len(), 2);
    assert_eq!(original.runs, [run]);
    let new = Submission {
        external_id: "other-sub".into(),
        effective_judgement_id: Some(newer.external_id.clone()),
        ..submission.clone()
    };
    let cross = ImportBatch {
        submissions: vec![new.clone()],
        ..Default::default()
    };
    assert!(matches!(
        import(&mut connection, &scope, &cross).await,
        Err(ImportError::Database(_))
    ));
    let changed = Submission {
        frame: json!({"alteration":true}),
        ..submission.clone()
    };
    let conflict = ImportBatch {
        submissions: vec![
            changed,
            Submission {
                effective_judgement_id: None,
                ..new
            },
        ],
        ..Default::default()
    };
    assert!(matches!(
        import(&mut connection, &scope, &conflict).await,
        Err(ImportError::IdentityConflict)
    ));
    assert_eq!(read(&pool, &scope).await.unwrap(), original);
    // A failure at the last insert must not retain either earlier relation
    // when the archive owner chooses to handle the domain conflict in its transaction.
    let fresh = Submission {
        external_id: "fresh-sub".into(),
        effective_judgement_id: None,
        ..submission
    };
    let fresh_judgement = Judgement {
        external_id: "fresh-judgement".into(),
        submission_id: fresh.external_id.clone(),
        ..original.judgements[0].clone()
    };
    let conflicted_run = Run {
        frame: json!({"conflicting":"run identity"}),
        ..original.runs[0].clone()
    };
    let late_conflict = ImportBatch {
        submissions: vec![fresh],
        judgements: vec![fresh_judgement],
        runs: vec![conflicted_run],
    };
    let mut owner = pool.begin().await.unwrap();
    assert!(matches!(
        import(&mut owner, &scope, &late_conflict).await,
        Err(ImportError::IdentityConflict)
    ));
    let remaining: (i64, i64) = sqlx::query_as(
        "SELECT
            (SELECT count(*) FROM judging_history_submissions WHERE contest_id=$1 AND external_id='fresh-sub'),
            (SELECT count(*) FROM judging_history_judgements WHERE contest_id=$1 AND external_id='fresh-judgement')",
    )
    .bind(scope.contest_id)
    .fetch_one(&mut *owner)
    .await
    .unwrap();
    assert_eq!(remaining, (0, 0));
    owner.commit().await.unwrap();
    assert_eq!(read(&pool, &scope).await.unwrap(), original);
}
