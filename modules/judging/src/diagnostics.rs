use axum::{
    extract::{Path, Query, State},
    http::header,
    response::{IntoResponse, Response},
    Extension, Json,
};
use chrono::{DateTime, Utc};
use identity::AuthContext;
use object_store::{path::Path as ObjectPath, GetOptions, GetRange};
use serde::{Deserialize, Serialize};
use sqlx::{types::Json as PgJson, FromRow};
use uuid::Uuid;

use crate::{
    api::{actor, jury, jury_actor, App, Error, FORBIDDEN, NOT_FOUND},
    submissions::{digest, Source},
};

const MAX_ARTIFACT: usize = 64 * 1024;

#[derive(Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in=Query)]
pub struct DetailOptions {
    /// Optional staged or historical evaluation, available only to jury staff.
    judging_id: Option<Uuid>,
}

#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub(crate) struct SubmissionRun {
    id: Uuid,
    testcase_id: String,
    ordinal: i32,
    sample: bool,
    verdict: String,
    cpu_time_ms: Option<i64>,
    wall_time_ms: Option<i64>,
    mem_kb: Option<i64>,
    has_compare_log: bool,
    has_validator_log: bool,
    has_interaction_log: bool,
}

#[derive(Serialize, FromRow, utoipa::ToSchema)]
pub struct SubmissionDetail {
    id: Uuid,
    contest_id: Option<Uuid>,
    scope_type: String,
    problem_id: Uuid,
    problem_version_id: Uuid,
    team_id: Option<Uuid>,
    user_id: Uuid,
    language_id: Uuid,
    entry_point: Option<String>,
    #[schema(value_type=Vec<Source>)]
    files_manifest: PgJson<Vec<Source>>,
    active_judging_id: Option<Uuid>,
    judging_id: Option<Uuid>,
    valid: bool,
    created_at: DateTime<Utc>,
    late: bool,
    verdict: Option<String>,
    status: Option<String>,
    score: Option<f64>,
    compile_output: Option<String>,
    sample_details_enabled: bool,
    #[schema(value_type=Vec<SubmissionRun>)]
    runs: PgJson<Vec<SubmissionRun>>,
}

#[utoipa::path(get,path="/api/judging/submissions/{id}",params(("id"=Uuid,Path),DetailOptions),
 responses((status=200,description="Submission detail with role-scoped testcase results",body=SubmissionDetail)))]
pub async fn detail(
    State(app): State<App>,
    Extension(auth): Extension<AuthContext>,
    Path(id): Path<Uuid>,
    Query(options): Query<DetailOptions>,
) -> Result<Json<SubmissionDetail>, Error> {
    let user = actor(&auth)?;
    let staff = jury(&auth);
    if !staff && options.judging_id.is_some() {
        return Err(FORBIDDEN);
    }
    use crate::submissions::{LATE_SQL, SHOW_LATE_SQL};
    let sql = format!(
        r#"
      SELECT s.id,s.contest_id,s.scope_type,s.problem_id,s.problem_version_id,s.team_id,s.user_id,s.language_id,
         s.entry_point,s.files_manifest,s.active_judging_id,j.id AS judging_id,s.valid,s.created_at,{LATE_SQL} AS late,j.verdict,
         CASE WHEN j.status='pending' AND compile.first_claim_at IS NOT NULL THEN 'running' ELSE j.status END AS status,
         j.score,j.compile_output,COALESCE(pref.team_sample_details,false) AS sample_details_enabled,
         COALESCE(visible.rows,'[]'::jsonb) AS runs
      FROM submissions s LEFT JOIN contests c ON c.id=s.contest_id
      LEFT JOIN judging_contest_settings pref ON pref.contest_id=s.contest_id
      LEFT JOIN judgings j ON j.id=COALESCE($4,s.active_judging_id) AND j.submission_id=s.id
         AND ($2 OR NOT {LATE_SQL} OR {SHOW_LATE_SQL})
      LEFT JOIN judge_tasks compile ON compile.judging_id=j.id AND compile.testcase_id IS NULL
      LEFT JOIN problem_versions pv ON pv.id=s.problem_version_id
      LEFT JOIN LATERAL (
        SELECT jsonb_agg(jsonb_build_object(
          'id',r.id,'testcase_id',r.testcase_id,'ordinal',q.ordinal,'sample',marked.sample,'verdict',r.verdict,
          'cpu_time_ms',r.cpu_time_ms,'wall_time_ms',r.wall_time_ms,
          'mem_kb',CASE WHEN $2 THEN r.mem_kb END,
          'has_compare_log',($2 AND r.output_diff_key IS NOT NULL),
          'has_validator_log',($2 AND q.result->>'validator_log_key' IS NOT NULL),
          'has_interaction_log',($2 AND q.result->>'interaction_log_key' IS NOT NULL)
        ) ORDER BY q.ordinal,r.id) AS rows
        FROM runs r JOIN judge_tasks q ON q.id=r.task_id
        CROSS JOIN LATERAL (
          SELECT COALESCE(
              q.payload->'sample',
              (SELECT x->'sample' FROM jsonb_array_elements(pv.testcases) x WHERE x->>'id'=q.testcase_id LIMIT 1),
              'false'::jsonb
          )='true'::jsonb AS sample
        ) marked
        WHERE r.judging_id=j.id AND ($2 OR (pref.team_sample_details AND marked.sample))
      ) visible ON true
      WHERE s.id=$1 AND ($2 OR (s.user_id=$3 AND s.scope_type<>'reference')) AND ($4::uuid IS NULL OR j.id IS NOT NULL)"#
    );
    let result = sqlx::query_as(&sql)
        .bind(id)
        .bind(staff)
        .bind(user)
        .bind(options.judging_id)
        .fetch_optional(&app.pool)
        .await?;
    Ok(Json(result.ok_or(NOT_FOUND)?))
}

#[derive(Clone, Copy, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RunDiagnosticKind {
    Compare,
    Validator,
    Interaction,
}
impl RunDiagnosticKind {
    fn code(self) -> &'static str {
        match self {
            Self::Compare => "compare",
            Self::Validator => "validator",
            Self::Interaction => "interaction",
        }
    }
}
#[utoipa::path(get,path="/api/judging/submissions/{id}/runs/{run_id}/diagnostics/{kind}",
 params(("id"=Uuid,Path),("run_id"=Uuid,Path),("kind"=RunDiagnosticKind,Path)),
 responses((status=200,description="Bounded staff-only testcase diagnostics",content_type="text/plain",body=String)))]
pub async fn read_artifact(
    State(app): State<App>,
    Extension(auth): Extension<AuthContext>,
    Path((id, run, kind)): Path<(Uuid, Uuid, RunDiagnosticKind)>,
) -> Result<Response, Error> {
    jury_actor(&auth)?;
    let key: Option<String> = sqlx::query_scalar(
        r#"
     SELECT CASE $3 WHEN 'compare' THEN r.output_diff_key
         WHEN 'validator' THEN q.result->>'validator_log_key'
         WHEN 'interaction' THEN q.result->>'interaction_log_key' END
     FROM runs r JOIN judgings j ON j.id=r.judging_id JOIN judge_tasks q ON q.id=r.task_id
     WHERE j.submission_id=$1 AND r.id=$2"#,
    )
    .bind(id)
    .bind(run)
    .bind(kind.code())
    .fetch_optional(&app.pool)
    .await?
    .flatten();
    let hash = key.filter(|x| digest(x)).ok_or(NOT_FOUND)?;
    let bytes = app
        .store()?
        .get_opts(
            &ObjectPath::from(format!("blobs/sha256/{hash}")),
            GetOptions {
                range: Some(GetRange::Bounded(0..MAX_ARTIFACT as u64 + 1)),
                ..Default::default()
            },
        )
        .await?
        .bytes()
        .await?;
    Ok((
        [
            (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
            (header::CACHE_CONTROL, "private, no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        bounded_text(&bytes),
    )
        .into_response())
}

fn bounded_text(bytes: &[u8]) -> String {
    let mut result = String::from_utf8_lossy(&bytes[..bytes.len().min(MAX_ARTIFACT)]).into_owned();
    if bytes.len() > MAX_ARTIFACT || result.len() > MAX_ARTIFACT {
        const NOTE: &str = "\n[… diagnostic truncated …]";
        let mut end = result.len().min(MAX_ARTIFACT - NOTE.len());
        while !result.is_char_boundary(end) {
            end -= 1;
        }
        result.truncate(end);
        result.push_str(NOTE);
    }
    result
}

#[derive(Serialize, FromRow, utoipa::ToSchema)]
pub struct TeamSampleDetails {
    team_sample_details: bool,
    team_show_late_result: bool,
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct TeamResultSettingsUpdate {
    team_sample_details: Option<bool>,
    team_show_late_result: Option<bool>,
}

#[utoipa::path(get,path="/api/judging/contests/{contest_id}/sample-details",params(("contest_id"=Uuid,Path)),
 responses((status=200,description="Sample testcase visibility setting",body=TeamSampleDetails)))]
pub async fn get_sample_details(
    State(app): State<App>,
    Extension(auth): Extension<AuthContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<TeamSampleDetails>, Error> {
    jury_actor(&auth)?;
    let setting = sqlx::query_as(
        r#"
      SELECT COALESCE(j.team_sample_details,false) AS team_sample_details,
             COALESCE(j.team_show_late_result,false) AS team_show_late_result
      FROM contests c LEFT JOIN judging_contest_settings j ON j.contest_id=c.id WHERE c.id=$1"#,
    )
    .bind(id)
    .fetch_optional(&app.pool)
    .await?
    .ok_or(NOT_FOUND)?;
    Ok(Json(setting))
}

#[utoipa::path(put,path="/api/judging/contests/{contest_id}/sample-details",params(("contest_id"=Uuid,Path)),
 request_body=TeamResultSettingsUpdate,responses((status=200,description="Sample testcase visibility updated",body=TeamSampleDetails)))]
pub async fn set_sample_details(
    State(app): State<App>,
    Extension(auth): Extension<AuthContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<TeamResultSettingsUpdate>,
) -> Result<Json<TeamSampleDetails>, Error> {
    jury_actor(&auth)?;
    let new = sqlx::query_as(
        r#"
      INSERT INTO judging_contest_settings AS j (contest_id,team_sample_details,team_show_late_result)
      SELECT id,COALESCE($2,false),COALESCE($3,false) FROM contests WHERE id=$1
      ON CONFLICT(contest_id) DO UPDATE SET
          team_sample_details=COALESCE($2,j.team_sample_details),
          team_show_late_result=COALESCE($3,j.team_show_late_result)
      RETURNING team_sample_details,team_show_late_result"#,
    )
    .bind(id)
    .bind(body.team_sample_details)
    .bind(body.team_show_late_result)
    .fetch_optional(&app.pool)
    .await?
    .ok_or(NOT_FOUND)?;
    Ok(Json(new))
}
