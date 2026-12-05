//! ICPC CCS Contest API 2022-07 testcase run projection.
use crate::Error;
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

/// Collection and object use identical contest, team, active-judgement and freeze boundaries.
#[cfg(test)]
async fn records(
    db: &PgPool,
    contest: Uuid,
    is_staff: bool,
    object: Option<&str>,
) -> Result<Vec<Value>, Error> {
    selected_records(db, contest, is_staff, object, None).await
}

pub(super) async fn selected_records(
    db: &PgPool,
    contest: Uuid,
    is_staff: bool,
    object: Option<&str>,
    keys: Option<&[String]>,
) -> Result<Vec<Value>, Error> {
    let run_id = object.and_then(|id| Uuid::parse_str(id).ok());
    let run_ids = keys.map(|keys| {
        keys.iter()
            .filter_map(|id| Uuid::parse_str(id).ok())
            .collect::<Vec<_>>()
    });
    type StoredRun = (
        String,
        String,
        i32,
        String,
        DateTime<Utc>,
        Option<DateTime<Utc>>,
        Option<i64>,
        Option<String>,
        Option<Value>,
    );
    let rows: Vec<StoredRun> = sqlx::query_as(r#"
        SELECT r.id::text, j.id::text, q.ordinal, r.verdict, r.finished_at, c.start_time,
               COALESCE(r.cpu_time_ms,r.wall_time_ms), NULL::text, NULL::jsonb
        FROM contests c
        JOIN submissions s ON s.contest_id=c.id
        JOIN judgings j ON j.id=s.active_judging_id
        JOIN runs r ON r.judging_id=j.id
        JOIN judge_tasks q ON q.id=r.task_id
        JOIN teams t ON t.id=s.team_id AND t.contest_id=c.id
        JOIN contest_problems cp ON cp.contest_id=c.id AND cp.problem_id=s.problem_id
        LEFT JOIN team_categories g ON g.id=t.category_id
        WHERE c.id=$1 AND c.history_source_contest_id IS NULL AND s.valid
          AND ($3::text IS NULL OR r.id=$4) AND ($5::uuid[] IS NULL OR r.id=ANY($5))
          AND r.finished_at IS NOT NULL AND c.start_time IS NOT NULL
          AND COALESCE(r.cpu_time_ms,r.wall_time_ms) IS NOT NULL
          AND ($2 OR (NOT COALESCE(g.hidden,false) AND (
             c.freeze_time IS NULL OR now()<c.freeze_time OR s.created_at<c.freeze_time OR c.unfreeze_time<=now()
          )))
        UNION ALL
        SELECT r.external_id,j.external_id,r.ordinal,r.verdict,r.finished_at,c.start_time,NULL::bigint,
               r.frame->>'contest_time',COALESCE(NULLIF(r.frame->'run_time','null'::jsonb),to_jsonb(r.run_time))
        FROM contests c
        JOIN judging_history_submissions s
            ON s.contest_id=c.id AND s.source_contest_id=c.history_source_contest_id
        JOIN judging_history_judgements j ON j.contest_id=s.contest_id
            AND j.source_contest_id=s.source_contest_id AND j.submission_id=s.external_id
            AND j.external_id=s.effective_judgement_id
        JOIN judging_history_runs r ON r.contest_id=j.contest_id
            AND r.source_contest_id=j.source_contest_id AND r.judgement_id=j.external_id
        JOIN teams t ON t.id=s.team_id AND t.contest_id=c.id
        LEFT JOIN team_categories g ON g.id=t.category_id
        WHERE c.id=$1 AND ($3::text IS NULL OR r.external_id=$3) AND ($6::text[] IS NULL OR r.external_id=ANY($6))
          AND r.finished_at IS NOT NULL AND r.run_time IS NOT NULL AND r.verdict IS NOT NULL
          AND ($2 OR (NOT COALESCE(g.hidden,false) AND (
             c.freeze_time IS NULL OR now()<c.freeze_time OR s.submitted_at<c.freeze_time OR c.unfreeze_time<=now()
          )))
        ORDER BY 2,3,1"#)
        .bind(contest).bind(is_staff).bind(object).bind(run_id).bind(run_ids).bind(keys).fetch_all(db).await?;
    Ok(rows.into_iter().map(|(id,judgement_id,ordinal,judgement_type_id,finished,start,millis,source_time,source_run_time)|{
        json!({
            "id":id, "judgement_id":judgement_id, "ordinal":ordinal, "judgement_type_id":judgement_type_id,
            "time":finished.to_rfc3339_opts(SecondsFormat::Millis,true),
            "contest_time":source_time.unwrap_or_else(|| relative(start.map_or(0, |s| (finished-s).num_milliseconds()))),
            "run_time":source_run_time.unwrap_or_else(|| json!(millis.map(|ms| ms as f64 / 1000.0)))
        })
    }).collect())
}

pub(super) fn relative(millis: i64) -> String {
    let sign = if millis < 0 { "-" } else { "" };
    let n = millis.unsigned_abs();
    format!(
        "{sign}{}:{:02}:{:02}.{:03}",
        n / 3_600_000,
        n / 60_000 % 60,
        n / 1_000 % 60,
        n % 1_000
    )
}

#[cfg(test)]
mod tests {
    use super::relative;
    #[test]
    fn contest_relative_time_preserves_millisecond_sign_and_full_hours() {
        assert_eq!(relative(4_962_420), "1:22:42.420");
        assert_eq!(relative(-1_001), "-0:00:01.001");
        assert_eq!(relative(90_000_000), "25:00:00.000");
    }
    #[tokio::test]
    #[ignore = "requires a disposable PostgreSQL database with migrations 0000–0006"]
    async fn frozen_public_view_omits_late_hidden_and_previous_runs() {
        use super::{records, PgPool, Uuid};
        use uuid::uuid;
        let db = PgPool::connect(
            &std::env::var("DJ_JUDGING_TEST_URL").expect("disposable test database"),
        )
        .await
        .unwrap();
        let fixture = include_str!("../../../judging/tests/ccs_runs.sql");
        let seed = fixture
            .split_once("BEGIN;")
            .unwrap()
            .1
            .rsplit_once("ROLLBACK;")
            .unwrap()
            .0;
        sqlx::raw_sql(seed).execute(&db).await.unwrap();
        const CONTEST: Uuid = uuid!("96000000-0000-7000-8000-000000000004");
        const RETIRED: Uuid = uuid!("96000000-0000-7000-8000-000000000030");
        const CANDIDATE: Uuid = uuid!("96000000-0000-7000-8000-000000000043");
        const LATE: Uuid = uuid!("96000000-0000-7000-8000-000000000031");
        const HIDDEN: Uuid = uuid!("96000000-0000-7000-8000-000000000032");
        let public = records(&db, CONTEST, false, None).await.unwrap();
        assert_eq!(public.len(), 1);
        let record = &public[0];
        assert_eq!(record["id"], CANDIDATE.to_string());
        assert_eq!(record["ordinal"], 1);
        assert_eq!(record["run_time"], 0.062);
        assert_eq!(record["judgement_type_id"], "AC");
        assert_eq!(record.as_object().unwrap().len(), 7);
        for hidden in [LATE, HIDDEN, RETIRED] {
            assert!(records(&db, CONTEST, false, Some(&hidden.to_string()))
                .await
                .unwrap()
                .is_empty());
        }
        assert_eq!(records(&db, CONTEST, true, None).await.unwrap().len(), 3);
        sqlx::query("UPDATE contests SET unfreeze_time=now() WHERE id=$1")
            .bind(CONTEST)
            .execute(&db)
            .await
            .unwrap();
        let public = records(&db, CONTEST, false, None).await.unwrap();
        assert_eq!(public.len(), 2);
        assert!(public.iter().any(|r| r["id"] == LATE.to_string()));
    }
}
