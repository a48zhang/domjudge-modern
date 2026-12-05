//! Contest-side membership operations used by the legacy package adapter.
use crate::{setup, Error};
use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
};
use sqlx::PgPool;
use uuid::Uuid;

pub async fn contest_id(db: &PgPool, external: &str) -> Result<Uuid, Response> {
    sqlx::query_scalar("SELECT id FROM contests WHERE external_id=$1")
        .bind(external)
        .fetch_one(db)
        .await
        .map_err(|e| Error::from(e).into_response())
}

pub async fn require_link(db: &PgPool, contest: Uuid, problem: Uuid) -> Result<(), Response> {
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM contest_problems WHERE contest_id=$1 AND problem_id=$2)",
    )
    .bind(contest)
    .bind(problem)
    .fetch_one(db)
    .await
    .map_err(|e| Error::from(e).into_response())?;
    if !exists {
        return Err(Error(StatusCode::NOT_FOUND, "problem_not_in_contest").into_response());
    }
    Ok(())
}

pub async fn link(
    db: &mut sqlx::PgConnection,
    contest: Uuid,
    problem: Uuid,
    label: String,
    color: Option<String>,
    ordinal: i32,
) -> Result<(), Response> {
    setup::persist_problem_link(
        db,
        contest,
        setup::ContestProblemInput {
            problem_id: problem,
            short_name: label,
            color,
            points: 1,
            ordinal,
            lazy_eval_override: None,
        },
    )
    .await
    .map(|_| ())
    .map_err(|e| e.into_response())
}

pub async fn link_new(
    db: &PgPool,
    contest: Uuid,
    problem: Uuid,
    label: String,
) -> Result<(), Response> {
    sqlx::query(
        "WITH changed AS (
            INSERT INTO contest_problems(contest_id,problem_id,short_name,ordinal)
            VALUES ($1,$2,$3,COALESCE((SELECT max(ordinal)+1 FROM contest_problems WHERE contest_id=$1),0))
            ON CONFLICT (contest_id,problem_id) DO NOTHING RETURNING *
        )
        INSERT INTO events(id,contest_id,entity_type,entity_id,op,payload)
        SELECT $4,contest_id,'problems',problem_id,'update',to_jsonb(changed)-'tenant_id' FROM changed",
    )
    .bind(contest)
    .bind(problem)
    .bind(label)
    .bind(Uuid::now_v7())
    .execute(db)
    .await
    .map(|_| ())
    .map_err(|e| Error::from(e).into_response())
}

pub async fn save_problemset(
    db: &PgPool,
    external: &str,
    hash: &str,
    media_type: &str,
) -> Result<(), Response> {
    sqlx::query_scalar::<_, Uuid>(
        "WITH changed AS (
            UPDATE contests SET problemset_hash=$2,problemset_media_type=$3
            WHERE external_id=$1 RETURNING id
        ), notice AS (
            INSERT INTO events(id,contest_id,entity_type,entity_id,op,payload)
            SELECT $4,id,'contests',id,'update','{}' FROM changed
        )
        SELECT id FROM changed",
    )
    .bind(external)
    .bind(hash)
    .bind(media_type)
    .bind(Uuid::now_v7())
    .fetch_one(db)
    .await
    .map(|_| ())
    .map_err(|e| Error::from(e).into_response())
}

pub async fn read_problemset(
    db: &PgPool,
    external: &str,
    staff: bool,
    member: Option<Uuid>,
) -> Result<(String, String), Response> {
    sqlx::query_as(
        "SELECT c.problemset_hash,c.problemset_media_type FROM contests c
         WHERE c.external_id=$1 AND c.problemset_hash IS NOT NULL
           AND ($2 OR (c.browsing_open AND c.start_time_enabled AND c.start_time<=now()
                AND (c.public OR EXISTS(SELECT FROM teams WHERE contest_id=c.id AND user_id=$3))))",
    )
    .bind(external)
    .bind(staff)
    .bind(member)
    .fetch_one(db)
    .await
    .map_err(|e| Error::from(e).into_response())
}
