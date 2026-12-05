use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

#[derive(Debug, FromRow, Serialize, utoipa::ToSchema)]
pub struct Lease {
    id: Uuid,
    judging_id: Uuid,
    lease_epoch: i64,
    lease_until: DateTime<Utc>,
    kind: String,
    testcase_id: Option<String>,
    payload: Value,
}

pub async fn claim(pool: &PgPool, actor: Uuid, worker: Uuid) -> sqlx::Result<Option<Lease>> {
    sqlx::query_as("SELECT * FROM claim_judge_task_with_start($1,$2,$3)")
        .bind(worker)
        .bind(actor)
        .bind(Uuid::now_v7())
        .fetch_optional(pool)
        .await
}

pub async fn renew(
    pool: &PgPool,
    actor: Uuid,
    host: Uuid,
    task: Uuid,
    epoch: i64,
) -> sqlx::Result<Option<DateTime<Utc>>> {
    sqlx::query_scalar(
        r#"UPDATE judge_tasks q SET lease_until=clock_timestamp()+interval '60 seconds'
        WHERE q.id=$1 AND q.worker_id=$2 AND q.lease_epoch=$3 AND q.status='running' AND q.lease_until>clock_timestamp()
          AND EXISTS (SELECT FROM judgehosts h WHERE h.id=$2 AND h.user_id=$4 AND h.enabled)
        RETURNING lease_until"#,
    ).bind(task).bind(host).bind(epoch).bind(actor).fetch_optional(pool).await
}

pub async fn finish(
    pool: &PgPool,
    actor: Uuid,
    host: Uuid,
    task: Uuid,
    epoch: i64,
    details: Value,
) -> sqlx::Result<String> {
    sqlx::query_scalar("SELECT complete_judge_task($1,$2,$3,$4,$5,$6,$7,$8)")
        .bind(task)
        .bind(host)
        .bind(actor)
        .bind(epoch)
        .bind(details)
        .bind(Uuid::now_v7())
        .bind(Uuid::now_v7())
        .bind(Uuid::now_v7())
        .fetch_one(pool)
        .await
}
