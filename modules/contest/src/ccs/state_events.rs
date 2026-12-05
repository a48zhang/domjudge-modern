use super::clock::Clock;
use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

const CLOCK: &str = "SELECT start_time_enabled,start_time,freeze_time,end_time,unfreeze_time,
    started_at,frozen_at,ended_at,thawed_at,finalized_at FROM contests WHERE id=$1";

pub(super) async fn current(
    db: &PgPool,
    id: Uuid,
    now: DateTime<Utc>,
) -> Result<Value, sqlx::Error> {
    Ok(sqlx::query_as::<_, Clock>(CLOCK)
        .bind(id)
        .fetch_one(db)
        .await?
        .state(now))
}

pub(super) async fn advance(db: &PgPool, id: Uuid) -> Result<Option<DateTime<Utc>>, sqlx::Error> {
    let clock: Clock = sqlx::query_as(CLOCK).bind(id).fetch_one(db).await?;
    let now = Utc::now();
    let milestones = clock.milestones(now);
    if milestones.is_empty() {
        return Ok(clock.next_due(now));
    }
    let published: Vec<String> =
        sqlx::query_scalar("SELECT op FROM events WHERE contest_id=$1 AND entity_type='state'")
            .bind(id)
            .fetch_all(db)
            .await?;
    if milestones
        .iter()
        .all(|(name, _)| published.iter().any(|op| op == name))
    {
        return Ok(clock.next_due(now));
    }

    // Serialize only a due transition for this contest; other readers do not lock.
    let mut tx = db.begin().await?;
    let clock: Clock = sqlx::query_as(&format!("{CLOCK} FOR NO KEY UPDATE"))
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
    let now = Utc::now();
    for (name, data) in clock.milestones(now) {
        if published.iter().any(|op| op == name) {
            continue;
        }
        sqlx::query(
            "INSERT INTO events(id,contest_id,entity_type,entity_id,op,payload)
            VALUES($1,$2,'state',$2,$3,$4)
            ON CONFLICT (contest_id,op) WHERE entity_type='state' DO NOTHING",
        )
        .bind(Uuid::now_v7())
        .bind(id)
        .bind(name)
        .bind(data)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(clock.next_due(now))
}

pub(super) async fn resume_cursor(
    db: &PgPool,
    id: Uuid,
    token: Uuid,
) -> Result<Option<bool>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM events
            WHERE contest_id=$1 AND entity_type='state' AND op='end_of_updates' AND id<=$2)
         FROM events WHERE contest_id=$1 AND id=$2",
    )
    .bind(id)
    .bind(token)
    .fetch_optional(db)
    .await
}

pub(super) struct Baseline {
    pub(super) watermark: Option<Uuid>,
    pub(super) state: Value,
    pub(super) terminal: Option<(Uuid, DateTime<Utc>)>,
}

// Read the state and terminal cursor in the same snapshot as the feed watermark.
pub(super) async fn baseline(db: &PgPool, id: Uuid) -> Result<Baseline, sqlx::Error> {
    let (watermark, state, terminal_token, terminal_time) = sqlx::query_as::<
        _,
        (
            Option<Uuid>,
            Option<Value>,
            Option<Uuid>,
            Option<DateTime<Utc>>,
        ),
    >(
        "SELECT (SELECT id FROM events WHERE contest_id=$1 ORDER BY id DESC LIMIT 1),
                state.payload,
                CASE WHEN state.op='end_of_updates' THEN state.id END,
                CASE WHEN state.op='end_of_updates' THEN state.created_at END
         FROM (SELECT 1) seed
         LEFT JOIN LATERAL (SELECT id,op,payload,created_at FROM events
            WHERE contest_id=$1 AND entity_type='state'
            ORDER BY (op='end_of_updates') DESC, id DESC LIMIT 1) state ON true",
    )
    .bind(id)
    .fetch_one(db)
    .await?;
    Ok(Baseline {
        watermark,
        state: state.unwrap_or_else(|| Clock::default().state(Utc::now())),
        terminal: terminal_token.zip(terminal_time),
    })
}
