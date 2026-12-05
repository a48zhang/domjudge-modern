use crate::{
    api::{actor, jury_actor, App, Error, BAD, CONFLICT, FORBIDDEN, NOT_FOUND},
    logic::Verdict,
};
use axum::{
    extract::{Path, State},
    http::StatusCode,
    Extension, Json,
};
use identity::{AuthContext, Role};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum JobPriority {
    Low,
    Default,
    High,
}

impl JobPriority {
    fn rank(self) -> i32 {
        // DOMjudge 9.0.2 uses -10 / 0 / 10 for high / default / low
        // and sorts ascending. The modern dispatcher sorts descending.
        match self {
            Self::Low => -10,
            Self::Default => 0,
            Self::High => 10,
        }
    }
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct JobPriorityInput {
    priority: JobPriority,
}

#[utoipa::path(
    patch, path = "/api/judging/jobs/{id}/priority",
    params(("id" = Uuid, Path)), request_body = JobPriorityInput,
    responses(
        (status = 204, description = "Queue job priority updated"),
        (status = 403, description = "Administrator required"),
        (status = 404, description = "No editable queue job")
    ),
    tag = "judging"
)]
pub async fn set_job_priority(
    State(app): State<App>,
    Extension(auth): Extension<AuthContext>,
    Path(id): Path<Uuid>,
    Json(input): Json<JobPriorityInput>,
) -> Result<StatusCode, Error> {
    if !auth.has(Role::Admin) {
        return Err(FORBIDDEN);
    }
    actor(&auth)?;
    // All child claims order by the parent rank. Writing it exactly once
    // applies to future dispatch and does not touch already-issued leases.
    let result = sqlx::query(
        r#"UPDATE judgings j SET priority=$2
           WHERE j.id=$1 AND j.status IN ('pending','running') AND EXISTS (
             SELECT FROM judge_tasks q WHERE q.judging_id=j.id AND (
               q.status IN ('blocked','pending') OR
               (q.status='running' AND q.lease_until<=clock_timestamp())
             )
           )"#,
    )
    .bind(id)
    .bind(input.priority.rank())
    .execute(&app.pool)
    .await?;
    if result.rows_affected() == 1 {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(NOT_FOUND)
    }
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct HostInput {
    user_id: Uuid,
    hostname: String,
    parallel_slots: Option<i32>,
    restrictions: Option<Value>,
}
#[derive(Deserialize, utoipa::ToSchema)]
pub struct HostUpdate {
    enabled: Option<bool>,
    parallel_slots: Option<i32>,
    restrictions: Option<Value>,
}

#[utoipa::path(get, path = "/api/judging/hosts", responses((status = 200, description = "Judging request completed", body = [Object])))]
pub async fn hosts(
    State(app): State<App>,
    Extension(auth): Extension<AuthContext>,
) -> Result<Json<Vec<Value>>, Error> {
    jury_actor(&auth)?;
    let rows = sqlx::query_scalar(
        r#"
        SELECT to_jsonb(h) || jsonb_build_object('active_slots', (
          SELECT count(*) FROM judge_tasks t
          WHERE t.worker_id=h.id AND t.status='running' AND t.lease_until>statement_timestamp()
        ))
        FROM judgehosts h ORDER BY h.hostname
    "#,
    )
    .fetch_all(&app.pool)
    .await?;
    Ok(Json(rows))
}
#[utoipa::path(post, path = "/api/judging/hosts", request_body = HostInput, responses((status = 201, description = "Judging request completed", body = Object)))]
pub async fn create_host(
    State(app): State<App>,
    Extension(auth): Extension<AuthContext>,
    Json(body): Json<HostInput>,
) -> Result<(StatusCode, Json<Value>), Error> {
    jury_actor(&auth)?;
    let slots = body.parallel_slots.unwrap_or(1);
    if body.hostname.trim().is_empty()
        || slots <= 0
        || body.restrictions.as_ref().is_some_and(|v| !v.is_object())
    {
        return Err(BAD);
    }
    let row: Value = sqlx::query_scalar(
        r#"WITH added AS (
         INSERT INTO judgehosts(id,user_id,hostname,parallel_slots,restrictions) VALUES($1,$2,$3,$4,$5) RETURNING *
        ), ev AS (
         INSERT INTO events(id,entity_type,entity_id,op,payload) SELECT $6,'judgehosts',id,'create',jsonb_build_object('id',id,'enabled',enabled) FROM added
        ) SELECT to_jsonb(h) FROM added h"#,
    )
    .bind(Uuid::now_v7())
    .bind(body.user_id)
    .bind(body.hostname)
    .bind(slots)
    .bind(body.restrictions.unwrap_or_else(|| json!({})))
    .bind(Uuid::now_v7())
    .fetch_one(&app.pool)
    .await?;
    Ok((StatusCode::CREATED, Json(row)))
}
#[utoipa::path(patch, path = "/api/judging/hosts/{id}", request_body = HostUpdate, params(("id" = Uuid, Path)), responses((status = 200, description = "Judging request completed", body = Object)))]
pub async fn host(
    State(app): State<App>,
    Extension(auth): Extension<AuthContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<HostUpdate>,
) -> Result<Json<Value>, Error> {
    jury_actor(&auth)?;
    if body.parallel_slots.is_some_and(|n| n <= 0)
        || body.restrictions.as_ref().is_some_and(|v| !v.is_object())
    {
        return Err(BAD);
    }
    let row:Option<Value>=sqlx::query_scalar(r#"WITH edited AS (
        UPDATE judgehosts SET enabled=COALESCE($2,enabled),parallel_slots=COALESCE($3,parallel_slots),restrictions=COALESCE($4,restrictions)
         WHERE id=$1 RETURNING *
        ), ev AS (
         INSERT INTO events(id,entity_type,entity_id,op,payload) SELECT $5,'judgehosts',id,'update',jsonb_build_object('id',id,'enabled',enabled) FROM edited
        ) SELECT to_jsonb(h) FROM edited h"#)
        .bind(id).bind(body.enabled).bind(body.parallel_slots).bind(body.restrictions).bind(Uuid::now_v7()).fetch_optional(&app.pool).await?;
    Ok(Json(row.ok_or(NOT_FOUND)?))
}
#[utoipa::path(post, path = "/api/judging/hosts/{id}/heartbeat", params(("id" = Uuid, Path)), responses((status = 204, description = "Judging request completed")))]
pub async fn heartbeat(
    State(app): State<App>,
    Extension(auth): Extension<AuthContext>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, Error> {
    if !auth.has(Role::Judgehost) {
        return Err(FORBIDDEN);
    }
    let user = actor(&auth)?;
    let n = sqlx::query(
        r#"
        WITH beat AS (
          UPDATE judgehosts SET last_heartbeat=clock_timestamp()
          WHERE id=$1 AND user_id=$2 AND enabled
          RETURNING id,last_heartbeat
        )
        INSERT INTO events(id,entity_type,entity_id,op,payload)
        SELECT $3,'judgehosts',beat.id,'heartbeat',
               jsonb_build_object('id',beat.id,'last_heartbeat',beat.last_heartbeat,'active_slots',(
                 SELECT count(*) FROM judge_tasks t
                 WHERE t.worker_id=beat.id AND t.status='running' AND t.lease_until>beat.last_heartbeat
               ))
        FROM beat
    "#,
    )
    .bind(id)
    .bind(user)
    .bind(Uuid::now_v7())
    .execute(&app.pool)
    .await?
    .rows_affected();
    if n == 1 {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(NOT_FOUND)
    }
}
#[utoipa::path(get, path = "/api/judging/errors", responses((status = 200, description = "Judging request completed", body = [Object])))]
pub async fn errors(
    State(app): State<App>,
    Extension(auth): Extension<AuthContext>,
) -> Result<Json<Vec<Value>>, Error> {
    jury_actor(&auth)?;
    Ok(Json(
        sqlx::query_scalar("SELECT to_jsonb(e) FROM internal_errors e ORDER BY resolved,id DESC")
            .fetch_all(&app.pool)
            .await?,
    ))
}
#[utoipa::path(post, path = "/api/judging/errors/{id}/resolve", params(("id" = Uuid, Path)), responses((status = 204, description = "Judging request completed")))]
pub async fn resolve(
    State(app): State<App>,
    Extension(auth): Extension<AuthContext>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, Error> {
    jury_actor(&auth)?;
    let n = sqlx::query(r#"
        WITH resolved AS (UPDATE internal_errors SET resolved=true WHERE id=$1 RETURNING id)
        INSERT INTO events(id,entity_type,entity_id,op,payload)
        SELECT $2,'internal_errors',id,'update',jsonb_build_object('id',id,'resolved',true) FROM resolved"#)
        .bind(id)
        .bind(Uuid::now_v7())
        .execute(&app.pool)
        .await?
        .rows_affected();
    if n == 1 {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(NOT_FOUND)
    }
}

#[derive(Default, Deserialize, Serialize, utoipa::ToSchema)]
struct Filter {
    contest_id: Option<Uuid>,
    problem_id: Option<Uuid>,
    team_id: Option<Uuid>,
    language_id: Option<Uuid>,
    verdict: Option<Verdict>,
    judgehost_id: Option<Uuid>,
}
#[derive(Deserialize, utoipa::ToSchema)]
pub struct BatchInput {
    reason: String,
    #[serde(default)]
    filter: Filter,
    auto_apply: Option<bool>,
    repeat_count: Option<i32>,
}

#[utoipa::path(get, path = "/api/judging/rejudgings", responses((status = 200, description = "Judging request completed", body = [Object])))]
pub async fn rejudgings(
    State(app): State<App>,
    Extension(auth): Extension<AuthContext>,
) -> Result<Json<Vec<Value>>, Error> {
    jury_actor(&auth)?;
    Ok(Json(
        sqlx::query_scalar(
            r#"SELECT to_jsonb(r) || jsonb_build_object(
       'judging_count',(SELECT count(*) FROM judgings WHERE rejudging_id=r.id),
       'finished_count',(SELECT count(*) FROM judgings WHERE rejudging_id=r.id AND status='done'))
       FROM rejudgings r ORDER BY r.id DESC LIMIT 250"#,
        )
        .fetch_all(&app.pool)
        .await?,
    ))
}
#[utoipa::path(get, path = "/api/judging/rejudgings/{id}", params(("id" = Uuid, Path)), responses((status = 200, description = "Judging request completed", body = Object)))]
pub async fn rejudging(
    State(app): State<App>,
    Extension(auth): Extension<AuthContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, Error> {
    jury_actor(&auth)?;
    let b:Option<Value>=sqlx::query_scalar(r#"
        SELECT to_jsonb(r) || jsonb_build_object('items',(
         SELECT COALESCE(jsonb_agg(jsonb_build_object(
            'judging_id',j.id,'submission_id',s.id,'repeat_index',j.repeat_index,'status',j.status,
            'old_verdict',j0.verdict,'new_verdict',j.verdict) ORDER BY j.submission_id,j.repeat_index),'[]')
         FROM judgings j JOIN submissions s ON s.id=j.submission_id
           LEFT JOIN judgings j0 ON j0.id=j.baseline_judging_id WHERE j.rejudging_id=r.id))
        FROM rejudgings r WHERE r.id=$1"#).bind(id).fetch_optional(&app.pool).await?;
    Ok(Json(b.ok_or(NOT_FOUND)?))
}
#[utoipa::path(post, path = "/api/judging/rejudgings", request_body = BatchInput, responses((status = 201, description = "Judging request completed", body = Object)))]
pub async fn create_rejudging(
    State(app): State<App>,
    Extension(auth): Extension<AuthContext>,
    Json(body): Json<BatchInput>,
) -> Result<(StatusCode, Json<Value>), Error> {
    jury_actor(&auth)?;
    let n = body.repeat_count.unwrap_or(1);
    if body.reason.trim().is_empty() || n <= 0 {
        return Err(BAD);
    }
    let f = &body.filter;
    let src:Vec<(Uuid,Vec<Uuid>)>=sqlx::query_as(r#"
        SELECT j.id, array_agg(q.id ORDER BY q.ordinal)
        FROM submissions s JOIN judgings j ON j.id=s.active_judging_id JOIN judge_tasks q ON q.judging_id=j.id
        WHERE s.valid AND ($1::uuid IS NULL OR s.contest_id=$1) AND ($2::uuid IS NULL OR s.problem_id=$2)
          AND ($3::uuid IS NULL OR s.team_id=$3) AND ($4::uuid IS NULL OR s.language_id=$4)
          AND ($5::text IS NULL OR j.verdict=$5)
          AND ($6::uuid IS NULL OR EXISTS(SELECT FROM judge_tasks t WHERE t.judging_id=j.id AND t.worker_id=$6))
        GROUP BY j.id ORDER BY j.id"#).bind(f.contest_id).bind(f.problem_id).bind(f.team_id).bind(f.language_id)
       .bind(f.verdict.map(Verdict::code)).bind(f.judgehost_id).fetch_all(&app.pool).await?;
    if src.is_empty() {
        return Err(Error(StatusCode::BAD_REQUEST, "no_matching_submissions"));
    }
    let mut copies = Vec::new();
    let mut tasks = Vec::new();
    for (source, ids) in &src {
        for repeat in 0..n {
            let id = Uuid::now_v7();
            copies.push(json!({"id":id,"source":source,"repeat":repeat}));
            tasks.extend(
                ids.iter()
                    .map(|q| json!({"id":Uuid::now_v7(),"source":q,"judging":id})),
            );
        }
    }
    let value:Value=sqlx::query_scalar(r#"WITH batch AS (
      INSERT INTO rejudgings(id,reason,filter,auto_apply,repeat_count) VALUES($1,$2,$3,$4,$5) RETURNING *
    ), copied AS (
      INSERT INTO judgings(id,submission_id,rejudging_id,baseline_judging_id,repeat_index,priority,lazy,parallel_tasks,score_config)
      SELECT c.id,j.submission_id,b.id,j.id,c.repeat,-1,j.lazy,j.parallel_tasks,j.score_config
      FROM batch b CROSS JOIN jsonb_to_recordset($6::jsonb) c(id uuid,source uuid,repeat integer)
      JOIN judgings j ON j.id=c.source RETURNING id
    ), staged AS (
      INSERT INTO judge_tasks(id,judging_id,kind,testcase_id,ordinal,status,payload)
      SELECT t.id,c.id,q.kind,q.testcase_id,q.ordinal,CASE WHEN q.kind='compile' THEN 'pending' ELSE 'blocked' END,q.payload
      FROM jsonb_to_recordset($7::jsonb) t(id uuid,source uuid,judging uuid)
      JOIN judge_tasks q ON q.id=t.source JOIN copied c ON c.id=t.judging
    ), ev AS (
      INSERT INTO events(id,entity_type,entity_id,op,payload)
      SELECT $8,'rejudgings',id,'create',jsonb_build_object('id',id,'status',status) FROM batch
    ) SELECT to_jsonb(b) FROM batch b"#)
        .bind(Uuid::now_v7()).bind(body.reason).bind(json!(body.filter)).bind(body.auto_apply.unwrap_or(false))
        .bind(n).bind(json!(copies)).bind(json!(tasks)).bind(Uuid::now_v7()).fetch_one(&app.pool).await?;
    Ok((StatusCode::CREATED, Json(value)))
}
pub async fn apply_batch(pool: &sqlx::PgPool, id: Uuid) -> sqlx::Result<bool> {
    let retired:Vec<Uuid>=sqlx::query_scalar(r#"
        SELECT r.id FROM submissions s JOIN runs r ON r.judging_id=s.active_judging_id
        WHERE EXISTS(SELECT FROM judgings j WHERE j.rejudging_id=$1 AND j.submission_id=s.id)
          AND EXISTS(SELECT FROM events e WHERE e.entity_type='runs' AND e.entity_id=r.id AND e.op='create')
        ORDER BY r.id"#).bind(id).fetch_all(pool).await?;
    let retired_tokens: serde_json::Map<String, Value> = retired
        .into_iter()
        .map(|id| (id.to_string(), json!(Uuid::now_v7())))
        .collect();
    let ids: Vec<Uuid> =
        sqlx::query_scalar("SELECT DISTINCT submission_id FROM judgings WHERE rejudging_id=$1")
            .bind(id)
            .fetch_all(pool)
            .await?;
    let map: serde_json::Map<String, Value> = ids
        .into_iter()
        .map(|id| (id.to_string(), json!(Uuid::now_v7())))
        .collect();
    // The final repeat of each submission is the one published by the batch apply operation.
    let runs:Vec<Uuid>=sqlx::query_scalar(r#"
        WITH chosen AS (
          SELECT DISTINCT ON (submission_id) id FROM judgings WHERE rejudging_id=$1 ORDER BY submission_id,repeat_index DESC
        )
        SELECT r.id FROM runs r JOIN chosen j ON j.id=r.judging_id
          WHERE r.finished_at IS NOT NULL AND COALESCE(r.cpu_time_ms,r.wall_time_ms) IS NOT NULL
        ORDER BY r.id"#).bind(id).fetch_all(pool).await?;
    let run_tokens: serde_json::Map<String, Value> = runs
        .into_iter()
        .map(|id| (id.to_string(), json!(Uuid::now_v7())))
        .collect();
    sqlx::query_scalar("SELECT apply_judging_batch_with_runs($1,$2,$3,$4,$5)")
        .bind(id)
        .bind(Value::Object(map))
        .bind(Uuid::now_v7())
        .bind(Value::Object(run_tokens))
        .bind(Value::Object(retired_tokens))
        .fetch_one(pool)
        .await
}
#[utoipa::path(post, path = "/api/judging/rejudgings/{id}/apply", params(("id" = Uuid, Path)), responses((status = 204, description = "Judging request completed")))]
pub async fn apply(
    State(app): State<App>,
    Extension(auth): Extension<AuthContext>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, Error> {
    jury_actor(&auth)?;
    if apply_batch(&app.pool, id).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(CONFLICT)
    }
}
#[utoipa::path(post, path = "/api/judging/rejudgings/{id}/cancel", params(("id" = Uuid, Path)), responses((status = 204, description = "Judging request completed")))]
pub async fn cancel(
    State(app): State<App>,
    Extension(auth): Extension<AuthContext>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, Error> {
    jury_actor(&auth)?;
    let ok: bool = sqlx::query_scalar("SELECT cancel_judging_batch($1,$2)")
        .bind(id)
        .bind(Uuid::now_v7())
        .fetch_one(&app.pool)
        .await?;
    if ok {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(CONFLICT)
    }
}
pub async fn auto_apply_after_task(pool: &sqlx::PgPool, id: Uuid) -> sqlx::Result<()> {
    let b:Option<Uuid>=sqlx::query_scalar(r#"
      SELECT b.id FROM judge_tasks q JOIN judgings j ON j.id=q.judging_id JOIN rejudgings b ON b.id=j.rejudging_id
      WHERE q.id=$1 AND b.auto_apply AND b.status='staged' AND NOT EXISTS(
          SELECT FROM judgings WHERE rejudging_id=b.id AND status<>'done')"#)
      .bind(id).fetch_optional(pool).await?;
    if let Some(batch) = b {
        apply_batch(pool, batch).await?;
    }
    Ok(())
}
