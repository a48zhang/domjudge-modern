use crate::{require, scoreboard, setup::team_for, Error};
use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post},
    Extension, Form, Json, Router,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use chrono::{DateTime, Utc};
use identity::{AuthContext, Role};
use serde::Deserialize;
use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

const JURY: &[Role] = &[Role::Jury, Role::Admin];
fn jury(auth: &AuthContext) -> bool {
    auth.has(Role::Jury) || auth.has(Role::Admin)
}

#[utoipa::path(get, path="/api/contests/{id}/clarifications", tag="contest", params(("id" = Uuid, Path)), responses((status=200, description="Success", body=[ClarificationDto]))) ]
async fn clarifications(
    State(db): State<PgPool>,
    Extension(auth): Extension<AuthContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<Vec<Value>>, Error> {
    let user = require(&auth, &[Role::Team, Role::Jury, Role::Admin])?;
    let staff = jury(&auth);
    let team = if staff {
        None
    } else {
        Some(team_for(&db, id, user).await?)
    };
    let items=sqlx::query_scalar("SELECT (CASE WHEN $2 THEN to_jsonb(c)-'tenant_id'-'from_team'-'external_id' ELSE to_jsonb(c)-'tenant_id'-'from_team'-'external_id'-'claim_user_id'-'author_id' END) || jsonb_build_object('unread', c.author_id<>$4 AND r.user_id IS NULL) FROM clarifications c LEFT JOIN clarification_reads r ON r.clarification_id=c.id AND r.user_id=$4 WHERE c.contest_id=$1 AND ($2 OR c.published OR c.team_id=$3) ORDER BY c.created_at,c.id")
        .bind(id).bind(staff).bind(team).bind(user).fetch_all(&db).await?;
    Ok(Json(items))
}
#[derive(Deserialize, utoipa::ToSchema)]
struct Message {
    body: String,
    problem_id: Option<Uuid>,
    reply_to_id: Option<Uuid>,
    #[serde(default)]
    published: bool,
    team_id: Option<Uuid>,
}
#[utoipa::path(post, path="/api/contests/{id}/clarifications", tag="contest", request_body=Message, params(("id" = Uuid, Path)), responses((status=201, description="Success", body=ClarificationDto))) ]
async fn send(
    State(db): State<PgPool>,
    Extension(auth): Extension<AuthContext>,
    Path(id): Path<Uuid>,
    Json(m): Json<Message>,
) -> Result<(StatusCode, Json<Value>), Error> {
    let user = require(&auth, &[Role::Team, Role::Jury, Role::Admin])?;
    let staff = jury(&auth);
    let team = if staff {
        m.team_id
    } else {
        Some(team_for(&db, id, user).await?)
    };
    let (_, record) = create_clarification(
        &db,
        id,
        NewClarification {
            user,
            staff,
            team,
            body: m.body,
            problem: m.problem_id,
            parent: m.reply_to_id.map(|id| id.to_string()),
            published: staff && m.published,
            from_team: !staff,
            external_id: None,
            time: None,
            canonical: false,
        },
    )
    .await?;
    Ok((StatusCode::CREATED, Json(record)))
}

pub(crate) struct NewClarification {
    pub user: Uuid,
    pub staff: bool,
    pub team: Option<Uuid>,
    pub body: String,
    pub problem: Option<Uuid>,
    pub parent: Option<String>,
    pub published: bool,
    pub from_team: bool,
    pub external_id: Option<String>,
    pub time: Option<DateTime<Utc>>,
    pub canonical: bool,
}

pub(crate) async fn create_clarification(
    db: &PgPool,
    contest: Uuid,
    message: NewClarification,
) -> Result<(Uuid, Value), Error> {
    let body = message.body.trim();
    if body.is_empty() {
        return Err(Error(StatusCode::BAD_REQUEST, "empty_message"));
    }
    let id = Uuid::now_v7();
    let inserted = sqlx::query_scalar::<_, Value>(
        "WITH parent AS (
            SELECT id, team_id FROM clarifications
            WHERE contest_id=$2 AND ($8 OR published OR team_id=$3)
              AND CASE WHEN $13 THEN COALESCE(external_id,id::text) ELSE id::text END=$5
         ), changed AS (
            INSERT INTO clarifications
              (id,contest_id,team_id,problem_id,reply_to_id,author_id,body,published,from_team,external_id,created_at)
            SELECT $1,$2,CASE WHEN NOT $13 AND $8 AND NOT $9 AND $5 IS NOT NULL
                             THEN (SELECT team_id FROM parent) ELSE $3 END,
                   $4,(SELECT id FROM parent),$6,$7,$9,$11,$12,COALESCE($14,now())
            WHERE EXISTS(SELECT 1 FROM contests WHERE id=$2 AND history_source_contest_id IS NULL)
              AND ($5::text IS NULL OR EXISTS(SELECT 1 FROM parent))
              AND ($4::uuid IS NULL OR EXISTS(SELECT 1 FROM contest_problems WHERE contest_id=$2 AND problem_id=$4))
              AND ($3::uuid IS NULL OR EXISTS(SELECT 1 FROM teams WHERE contest_id=$2 AND id=$3))
            RETURNING *
         ), event AS (
            INSERT INTO events(id,contest_id,entity_type,entity_id,op,payload)
            SELECT $10,contest_id,'clarifications',id,'create',to_jsonb(changed)-'tenant_id'-'from_team'-'external_id' FROM changed
         )
         SELECT to_jsonb(changed)-'tenant_id'-'from_team'-'external_id'-'author_id'-'claim_user_id' FROM changed",
    )
    .bind(id).bind(contest).bind(message.team).bind(message.problem).bind(message.parent)
    .bind(message.user).bind(body).bind(message.staff).bind(message.published).bind(Uuid::now_v7())
    .bind(message.from_team).bind(message.external_id).bind(message.canonical).bind(message.time)
    .fetch_optional(db)
    .await
    .map_err(|err| {
        if err.as_database_error().and_then(|err| err.constraint()) == Some("clarifications_canonical_id") {
            Error(StatusCode::BAD_REQUEST, "clarification_id_exists")
        } else {
            err.into()
        }
    })?;
    if let Some(record) = inserted {
        return Ok((id, record));
    }
    let archived: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM contests WHERE id=$1 AND history_source_contest_id IS NOT NULL)",
    )
    .bind(contest)
    .fetch_one(db)
    .await?;
    Err(if archived {
        Error(StatusCode::CONFLICT, "historical_contest_read_only")
    } else {
        Error(StatusCode::NOT_FOUND, "clarification_target_not_found")
    })
}

#[utoipa::path(post, path="/api/contests/{id}/clarifications/{clarification}/claim", tag="contest", params(("id" = Uuid, Path), ("clarification" = Uuid, Path)), responses((status=204, description="Success"))) ]
async fn claim(
    State(db): State<PgPool>,
    Extension(auth): Extension<AuthContext>,
    Path((id, clarification)): Path<(Uuid, Uuid)>,
) -> Result<StatusCode, Error> {
    let user = require(&auth, JURY)?;
    let ok:bool=sqlx::query_scalar("WITH changed AS (UPDATE clarifications SET claim_user_id=$3 WHERE contest_id=$1 AND id=$2 AND claim_user_id IS NULL RETURNING *), event AS (INSERT INTO events(id,contest_id,entity_type,entity_id,op,payload) SELECT $4,contest_id,'clarifications',id,'update',to_jsonb(changed)-'tenant_id'-'from_team'-'external_id' FROM changed) SELECT EXISTS(SELECT FROM changed) OR EXISTS(SELECT FROM clarifications WHERE contest_id=$1 AND id=$2 AND claim_user_id=$3)")
        .bind(id).bind(clarification).bind(user).bind(Uuid::now_v7()).fetch_one(&db).await?;
    if !ok {
        return Err(Error(StatusCode::CONFLICT, "clarification_unavailable"));
    }
    Ok(StatusCode::NO_CONTENT)
}
#[utoipa::path(post, path="/api/contests/{id}/clarifications/{clarification}/read", tag="contest", params(("id" = Uuid, Path), ("clarification" = Uuid, Path)), responses((status=204, description="Success"))) ]
async fn read(
    State(db): State<PgPool>,
    Extension(auth): Extension<AuthContext>,
    Path((id, clarification)): Path<(Uuid, Uuid)>,
) -> Result<StatusCode, Error> {
    let user = require(&auth, &[Role::Team, Role::Jury, Role::Admin])?;
    let staff = jury(&auth);
    let team = if staff {
        None
    } else {
        Some(team_for(&db, id, user).await?)
    };
    sqlx::query("INSERT INTO clarification_reads(clarification_id,user_id) SELECT id,$3 FROM clarifications WHERE contest_id=$1 AND id=$2 AND ($4 OR published OR team_id=$5) ON CONFLICT DO NOTHING")
        .bind(id).bind(clarification).bind(user).bind(staff).bind(team).execute(&db).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Materialize only pairs named by observed effective-AC judging events.
/// Return problems needing a winner patch in the absence of a new create event.
pub(crate) async fn materialize_balloon_candidates(
    db: &PgPool,
    contest: Uuid,
    judging_ids: &[Uuid],
) -> Result<Vec<Uuid>, Error> {
    if judging_ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = judging_ids
        .iter()
        .map(|judging_id| {
            serde_json::json!({
                "judging_id": judging_id, "id": Uuid::now_v7(), "event_id": Uuid::now_v7()
            })
        })
        .collect::<Vec<_>>();
    Ok(sqlx::query_scalar(
        "WITH src AS (
            SELECT * FROM jsonb_to_recordset($2) AS x(judging_id uuid,id uuid,event_id uuid)
        ), eligible AS (
            SELECT DISTINCT ON (s.team_id,s.problem_id) src.id,s.team_id,s.problem_id
            FROM src JOIN judgings j ON j.id=src.judging_id
            JOIN submissions s ON s.id=j.submission_id AND s.active_judging_id=j.id
            JOIN contests c ON c.id=s.contest_id JOIN teams t ON t.id=s.team_id
            LEFT JOIN team_categories g ON g.id=t.category_id
            WHERE c.id=$1 AND s.valid AND j.verdict='AC'
              AND NOT COALESCE(g.hidden,false) AND s.created_at>=c.start_time
              AND (c.end_time IS NULL OR s.created_at<c.end_time)
              AND (c.freeze_time IS NULL OR c.freeze_time>now() OR c.unfreeze_time<=now())
              AND EXISTS (SELECT 1 FROM events e WHERE e.contest_id=$1
                  AND e.entity_type='judgings' AND e.entity_id=j.id AND e.payload->>'verdict'='AC')
            ORDER BY s.team_id,s.problem_id,src.id
        ), changed AS (
            INSERT INTO balloons(id,contest_id,team_id,problem_id)
            SELECT id,$1,team_id,problem_id FROM eligible
            ON CONFLICT(contest_id,team_id,problem_id) DO NOTHING RETURNING *
        ), appended AS (
            INSERT INTO events(id,contest_id,entity_type,entity_id,op,payload)
            SELECT src.event_id,$1,'balloons',changed.id,'create',to_jsonb(changed)-'tenant_id'
            FROM changed JOIN src USING(id)
        )
        SELECT DISTINCT problem_id FROM eligible c
        WHERE NOT EXISTS (SELECT FROM changed WHERE changed.problem_id=c.problem_id)",
    )
    .bind(contest)
    .bind(serde_json::json!(rows))
    .fetch_all(db)
    .await?)
}

/// Rebuild the missing part of the balloon projection from effective AC events.
async fn reconcile_balloons(db: &PgPool, contest: Uuid) -> Result<(), Error> {
    let candidates:Vec<(Uuid,Uuid)>=sqlx::query_as("SELECT DISTINCT s.team_id,s.problem_id FROM submissions s JOIN contests c ON c.id=s.contest_id JOIN judgings j ON j.id=s.active_judging_id JOIN teams t ON t.id=s.team_id LEFT JOIN team_categories g ON g.id=t.category_id WHERE c.id=$1 AND s.valid AND j.verdict='AC' AND NOT COALESCE(g.hidden,false) AND s.created_at>=c.start_time AND (c.end_time IS NULL OR s.created_at<c.end_time) AND (c.freeze_time IS NULL OR c.freeze_time>now() OR c.unfreeze_time<=now()) AND EXISTS (SELECT 1 FROM events e WHERE e.contest_id=$1 AND e.entity_type='judgings' AND e.entity_id=j.id AND e.payload->>'verdict'='AC') AND NOT EXISTS (SELECT 1 FROM balloons b WHERE b.contest_id=$1 AND b.team_id=s.team_id AND b.problem_id=s.problem_id)")
        .bind(contest).fetch_all(db).await?;
    if candidates.is_empty() {
        return Ok(());
    }
    let rows=candidates.into_iter().map(|(team_id,problem_id)|serde_json::json!({"id":Uuid::now_v7(),"event_id":Uuid::now_v7(),"team_id":team_id,"problem_id":problem_id})).collect::<Vec<_>>();
    sqlx::query("WITH src AS (SELECT * FROM jsonb_to_recordset($2) AS x(id uuid,event_id uuid,team_id uuid,problem_id uuid)), changed AS (INSERT INTO balloons(id,contest_id,team_id,problem_id) SELECT src.id,$1,src.team_id,src.problem_id FROM src JOIN contests c ON c.id=$1 WHERE c.freeze_time IS NULL OR c.freeze_time>now() OR c.unfreeze_time<=now() ON CONFLICT(contest_id,team_id,problem_id) DO NOTHING RETURNING *) INSERT INTO events(id,contest_id,entity_type,entity_id,op,payload) SELECT src.event_id,$1,'balloons',changed.id,'create',to_jsonb(changed)-'tenant_id' FROM changed JOIN src USING(id)")
        .bind(contest).bind(serde_json::json!(rows)).execute(db).await?;
    Ok(())
}
#[utoipa::path(get, path="/api/contests/{id}/balloons", tag="contest", params(("id" = Uuid, Path)), responses((status=200, description="Success", body=[BalloonDto]))) ]
async fn balloons(
    State(db): State<PgPool>,
    Extension(auth): Extension<AuthContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<Vec<Value>>, Error> {
    require(&auth, &[Role::Balloon, Role::Jury, Role::Admin])?;
    reconcile_balloons(&db, id).await?;
    let rows: Vec<(Value, Uuid, Uuid)> = sqlx::query_as("SELECT (to_jsonb(b)-'tenant_id') || jsonb_build_object('team_name',t.name,'location',t.location,'problem_label',p.short_name,'color',p.color), b.team_id, b.problem_id FROM balloons b JOIN teams t ON t.id=b.team_id JOIN contest_problems p ON p.contest_id=b.contest_id AND p.problem_id=b.problem_id WHERE b.contest_id=$1 ORDER BY b.delivered_at NULLS FIRST,b.id")
        .bind(id).fetch_all(&db).await?;
    if rows.is_empty() {
        return Ok(Json(Vec::new()));
    }
    let first = scoreboard::balloon_first_solves(&db, id, chrono::Utc::now()).await?;
    Ok(Json(
        rows.into_iter()
            .map(|(mut item, team, problem)| {
                item["first_to_solve"] = Value::Bool(first.contains(&(team, problem)));
                item
            })
            .collect(),
    ))
}
#[utoipa::path(post, path="/api/contests/{id}/balloons/{balloon}/deliver", tag="contest", params(("id" = Uuid, Path), ("balloon" = Uuid, Path)), responses((status=204, description="Success"))) ]
async fn deliver(
    State(db): State<PgPool>,
    Extension(auth): Extension<AuthContext>,
    Path((id, balloon)): Path<(Uuid, Uuid)>,
) -> Result<StatusCode, Error> {
    require(&auth, &[Role::Balloon, Role::Jury, Role::Admin])?;
    let ok:bool=sqlx::query_scalar("WITH changed AS (UPDATE balloons b SET delivered_at=now() FROM contests c WHERE c.id=b.contest_id AND b.contest_id=$1 AND b.id=$2 AND b.delivered_at IS NULL AND (c.freeze_time IS NULL OR c.freeze_time>now() OR c.unfreeze_time<=now()) RETURNING b.*), event AS (INSERT INTO events(id,contest_id,entity_type,entity_id,op,payload) SELECT $3,contest_id,'balloons',id,'update',to_jsonb(changed)-'tenant_id' FROM changed) SELECT EXISTS(SELECT FROM changed) OR EXISTS(SELECT FROM balloons WHERE contest_id=$1 AND id=$2 AND delivered_at IS NOT NULL)")
        .bind(id).bind(balloon).bind(Uuid::now_v7()).fetch_one(&db).await?;
    if !ok {
        return Err(Error(StatusCode::NOT_FOUND, "balloon_not_found_or_frozen"));
    }
    Ok(StatusCode::NO_CONTENT)
}
pub(crate) fn routes() -> Router<PgPool> {
    Router::new()
        .route("/api/printing/team", post(legacy_print))
        .route(
            "/api/contests/{id}/clarifications",
            get(clarifications).post(send),
        )
        .route(
            "/api/contests/{id}/clarifications/{clarification}/claim",
            post(claim),
        )
        .route(
            "/api/contests/{id}/clarifications/{clarification}/read",
            post(read),
        )
        .route("/api/contests/{id}/balloons", get(balloons))
        .route(
            "/api/contests/{id}/balloons/{balloon}/deliver",
            post(deliver),
        )
        .route(
            "/api/contests/{id}/print-jobs",
            get(print_list).post(print_submit),
        )
        .route("/api/contests/{id}/print-jobs/claim", post(print_claim))
        .route(
            "/api/contests/{id}/print-jobs/{job}/finish",
            post(print_finish),
        )
}

#[derive(Deserialize, utoipa::ToSchema)]
struct PrintRequest {
    body: String,
}
#[utoipa::path(post, path="/api/contests/{id}/print-jobs", tag="contest", request_body=PrintRequest, params(("id" = Uuid, Path)), responses((status=201, description="Success", body=PrintJobDto))) ]
async fn print_submit(
    State(db): State<PgPool>,
    Extension(auth): Extension<AuthContext>,
    Path(id): Path<Uuid>,
    Json(req): Json<PrintRequest>,
) -> Result<(StatusCode, Json<Value>), Error> {
    let user = require(&auth, &[Role::Team])?;
    let team = team_for(&db, id, user).await?;
    let job = enqueue_print(&db, id, team, req.body).await?;
    Ok((StatusCode::CREATED, Json(job)))
}
async fn enqueue_print(db: &PgPool, id: Uuid, team: Uuid, content: String) -> Result<Value, Error> {
    let lines = content
        .split('\x0c')
        .map(|p| p.lines().count().max(1).div_ceil(60))
        .sum::<usize>();
    if content.is_empty() || lines > 20 {
        return Err(Error(StatusCode::BAD_REQUEST, "print_page_limit"));
    }
    let job=sqlx::query_scalar("WITH quota AS (INSERT INTO print_rate(contest_id,team_id,last_at) VALUES($1,$2,now()) ON CONFLICT(contest_id,team_id) DO UPDATE SET last_at=EXCLUDED.last_at WHERE print_rate.last_at <= EXCLUDED.last_at-interval '60 seconds' RETURNING contest_id,team_id), changed AS (INSERT INTO print_jobs(id,contest_id,team_id,mime_type,contents,page_count) SELECT $3,contest_id,team_id,'text/plain; charset=utf-8',$4,$5 FROM quota RETURNING *), event AS (INSERT INTO events(id,contest_id,entity_type,entity_id,op,payload) SELECT $6,contest_id,'print_jobs',id,'create',to_jsonb(changed)-'contents'-'tenant_id' FROM changed) SELECT to_jsonb(changed)-'contents'-'tenant_id' FROM changed")
        .bind(id).bind(team).bind(Uuid::now_v7()).bind(content.into_bytes()).bind(lines as i32).bind(Uuid::now_v7()).fetch_optional(db).await?.ok_or(Error(StatusCode::TOO_MANY_REQUESTS,"print_rate_limit"))?;
    Ok(job)
}
#[derive(Deserialize)]
struct CliPrint {
    file_contents: String,
}
async fn legacy_print(
    State(db): State<PgPool>,
    Extension(auth): Extension<AuthContext>,
    Form(req): Form<CliPrint>,
) -> Result<Json<Value>, Error> {
    let user = require(&auth, &[Role::Team])?;
    let (contest,team):(Uuid,Uuid)=sqlx::query_as("SELECT c.id,t.id FROM teams t JOIN contests c ON c.id=t.contest_id WHERE t.user_id=$1 AND contest_accepts_submissions(c, now()) ORDER BY c.start_time DESC NULLS LAST,c.id LIMIT 1").bind(user).fetch_one(&db).await?;
    let content = STANDARD
        .decode(req.file_contents)
        .ok()
        .and_then(|data| String::from_utf8(data).ok())
        .ok_or(Error(StatusCode::BAD_REQUEST, "invalid_print_source"))?;
    let job = enqueue_print(&db, contest, team, content).await?;
    Ok(Json(serde_json::json!({"success":true,"job_id":job["id"]})))
}
#[utoipa::path(get, path="/api/contests/{id}/print-jobs", tag="contest", params(("id" = Uuid, Path)), responses((status=200, description="Success", body=[PrintJobDto]))) ]
async fn print_list(
    State(db): State<PgPool>,
    Extension(auth): Extension<AuthContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<Vec<Value>>, Error> {
    let user = require(&auth, &[Role::Team, Role::Print, Role::Jury, Role::Admin])?;
    let staff = jury(&auth) || auth.has(Role::Print);
    let team = if staff {
        None
    } else {
        Some(team_for(&db, id, user).await?)
    };
    Ok(Json(sqlx::query_scalar("SELECT to_jsonb(j)-'contents'-'tenant_id' FROM print_jobs j WHERE contest_id=$1 AND ($2 OR team_id=$3) ORDER BY created_at,id").bind(id).bind(staff).bind(team).fetch_all(&db).await?))
}
#[utoipa::path(post, path="/api/contests/{id}/print-jobs/claim", tag="contest", params(("id" = Uuid, Path)), responses((status=200, description="Success", body=String))) ]
async fn print_claim(
    State(db): State<PgPool>,
    Extension(auth): Extension<AuthContext>,
    Path(id): Path<Uuid>,
) -> Result<axum::response::Response, Error> {
    use axum::response::IntoResponse;
    require(&auth, &[Role::Print, Role::Admin])?;
    let job:Option<(Uuid,String,Vec<u8>)>=sqlx::query_as("WITH changed AS (UPDATE print_jobs SET status='claimed' WHERE id=(SELECT id FROM print_jobs WHERE contest_id=$1 AND status='queued' ORDER BY created_at,id LIMIT 1 FOR UPDATE SKIP LOCKED) RETURNING *), event AS (INSERT INTO events(id,contest_id,entity_type,entity_id,op,payload) SELECT $2,contest_id,'print_jobs',id,'update',to_jsonb(changed)-'contents'-'tenant_id' FROM changed) SELECT id,mime_type,contents FROM changed").bind(id).bind(Uuid::now_v7()).fetch_optional(&db).await?;
    if let Some((job, mime, data)) = job {
        Ok((
            [("x-print-job-id", job.to_string()), ("content-type", mime)],
            data,
        )
            .into_response())
    } else {
        Ok(StatusCode::NO_CONTENT.into_response())
    }
}
#[derive(Deserialize, utoipa::ToSchema)]
struct PrintResult {
    printed: bool,
}
#[utoipa::path(post, path="/api/contests/{id}/print-jobs/{job}/finish", tag="contest", request_body=PrintResult, params(("id" = Uuid, Path), ("job" = Uuid, Path)), responses((status=204, description="Success"))) ]
async fn print_finish(
    State(db): State<PgPool>,
    Extension(auth): Extension<AuthContext>,
    Path((id, job)): Path<(Uuid, Uuid)>,
    Json(r): Json<PrintResult>,
) -> Result<StatusCode, Error> {
    require(&auth, &[Role::Print, Role::Admin])?;
    let ok:bool=sqlx::query_scalar("WITH changed AS (UPDATE print_jobs SET status=$3 WHERE contest_id=$1 AND id=$2 AND status='claimed' RETURNING *), event AS (INSERT INTO events(id,contest_id,entity_type,entity_id,op,payload) SELECT $4,contest_id,'print_jobs',id,'update',to_jsonb(changed)-'contents'-'tenant_id' FROM changed) SELECT EXISTS(SELECT FROM changed)")
        .bind(id).bind(job).bind(if r.printed{"printed"}else{"failed"}).bind(Uuid::now_v7()).fetch_one(&db).await?;
    if !ok {
        return Err(Error(StatusCode::CONFLICT, "print_job_not_claimed"));
    }
    Ok(StatusCode::NO_CONTENT)
}

#[allow(dead_code)]
#[derive(utoipa::ToSchema)]
struct ClarificationDto {
    id: Uuid,
    contest_id: Uuid,
    team_id: Option<Uuid>,
    problem_id: Option<Uuid>,
    reply_to_id: Option<Uuid>,
    body: String,
    published: bool,
    created_at: chrono::DateTime<chrono::Utc>,
    unread: Option<bool>,
    author_id: Option<Uuid>,
    claim_user_id: Option<Uuid>,
}
#[derive(serde::Serialize, serde::Deserialize, utoipa::ToSchema)]
pub(crate) struct BalloonDto {
    pub(crate) id: Uuid,
    contest_id: Uuid,
    pub(crate) team_id: Uuid,
    pub(crate) problem_id: Uuid,
    delivered_at: Option<chrono::DateTime<chrono::Utc>>,
    team_name: String,
    location: Option<String>,
    problem_label: String,
    color: Option<String>,
    #[serde(default)]
    #[schema(required = true)]
    pub(crate) first_to_solve: bool,
}
#[allow(dead_code)]
#[derive(utoipa::ToSchema)]
struct PrintJobDto {
    id: Uuid,
    contest_id: Uuid,
    team_id: Uuid,
    mime_type: String,
    page_count: i32,
    created_at: chrono::DateTime<chrono::Utc>,
    status: String,
}

#[cfg(test)]
mod balloon_candidates_tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires a scratch PostgreSQL URL with workspace migrations applied"]
    async fn balloon_candidate_materialization() {
        let db = PgPool::connect(&std::env::var("DJ_CONTEST_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
        let [contest, team, problem, version, language, user, submission, active, staged] =
            std::array::from_fn(|_| Uuid::now_v7());
        sqlx::query("INSERT INTO contests(id,external_id,name,lifecycle,start_time) VALUES($1,$2,'Balloon candidate','active',now()-interval '2 hours')")
            .bind(contest).bind(contest.to_string()).execute(&db).await.unwrap();
        sqlx::query(
            "INSERT INTO teams(id,contest_id,external_id,name) VALUES($1,$2,'team','Team')",
        )
        .bind(team)
        .bind(contest)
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
        sqlx::query("INSERT INTO users(id,username,password_hash,roles) VALUES($1,$2,'unused',ARRAY['team'])")
            .bind(user).bind(user.to_string()).execute(&db).await.unwrap();
        sqlx::query("INSERT INTO submissions(id,contest_id,problem_id,problem_version_id,team_id,user_id,language_id,files_manifest) VALUES($1,$2,$3,$4,$5,$6,$7,'[]')")
            .bind(submission).bind(contest).bind(problem).bind(version).bind(team).bind(user).bind(language).execute(&db).await.unwrap();
        sqlx::query("INSERT INTO judgings(id,submission_id,status,verdict) VALUES($1,$3,'running',NULL),($2,$3,'done','AC')")
            .bind(active).bind(staged).bind(submission).execute(&db).await.unwrap();
        sqlx::query("UPDATE submissions SET active_judging_id=$2 WHERE id=$1")
            .bind(submission)
            .bind(active)
            .execute(&db)
            .await
            .unwrap();
        let append = |judging| {
            sqlx::query("INSERT INTO events(id,contest_id,entity_type,entity_id,op,payload) VALUES($1,$2,'judgings',$3,'update','{\"verdict\":\"AC\"}')")
                .bind(Uuid::now_v7()).bind(contest).bind(judging)
        };
        let counts = || {
            sqlx::query_as::<_, (i64, i64)>("SELECT (SELECT count(*) FROM balloons WHERE contest_id=$1),(SELECT count(*) FROM events WHERE contest_id=$1 AND entity_type='balloons' AND op='create')")
                .bind(contest)
        };

        // Even a supplied AC event for an inactive candidate must not issue a balloon.
        append(staged).execute(&db).await.unwrap();
        materialize_balloon_candidates(&db, contest, &[active, staged])
            .await
            .unwrap();
        assert_eq!(counts().fetch_one(&db).await.unwrap(), (0, 0));

        // A stored verdict without the authoritative event is not enough.
        sqlx::query("UPDATE judgings SET status='done',verdict='AC' WHERE id=$1")
            .bind(active)
            .execute(&db)
            .await
            .unwrap();
        materialize_balloon_candidates(&db, contest, &[active])
            .await
            .unwrap();
        assert_eq!(counts().fetch_one(&db).await.unwrap(), (0, 0));

        sqlx::query("UPDATE contests SET lifecycle='frozen',freeze_time=now()-interval '1 hour' WHERE id=$1")
            .bind(contest).execute(&db).await.unwrap();
        append(active).execute(&db).await.unwrap();
        materialize_balloon_candidates(&db, contest, &[active])
            .await
            .unwrap();
        assert_eq!(counts().fetch_one(&db).await.unwrap(), (0, 0));

        sqlx::query("UPDATE contests SET lifecycle='active',unfreeze_time=now() WHERE id=$1")
            .bind(contest)
            .execute(&db)
            .await
            .unwrap();
        // The two scoped consumers/replays share one row and one create event.
        let first = [active, active];
        let second = [active];
        let (a, b) = tokio::join!(
            materialize_balloon_candidates(&db, contest, &first),
            materialize_balloon_candidates(&db, contest, &second)
        );
        a.unwrap();
        b.unwrap();
        assert_eq!(counts().fetch_one(&db).await.unwrap(), (1, 1));
    }
}
