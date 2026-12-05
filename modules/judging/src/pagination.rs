use axum::{
    extract::{Query, State},
    Extension, Json,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use chrono::{DateTime, Utc};
use identity::AuthContext;
use serde::{Deserialize, Serialize};
use sqlx::{types::Json as PgJson, FromRow, Postgres, QueryBuilder};
use uuid::Uuid;

use crate::{
    api::{actor, jury, App, Error, BAD},
    logic::Verdict,
    submissions::{Source, LATE_SQL, SHOW_LATE_SQL},
};

const LIMIT_DEFAULT: u16 = 50;
const LIMIT_MAX: u16 = 250;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SubmissionPageStatus {
    Pending,
    Running,
    Done,
    Cancelled,
}
impl SubmissionPageStatus {
    fn code(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Done => "done",
            Self::Cancelled => "cancelled",
        }
    }
}

#[derive(Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in=Query)]
pub struct Options {
    pub contest_id: Option<Uuid>,
    pub team_id: Option<Uuid>,
    pub problem_id: Option<Uuid>,
    pub language_id: Option<Uuid>,
    verdict: Option<Verdict>,
    pub valid: Option<bool>,
    status: Option<SubmissionPageStatus>,
    pub cursor: Option<String>,
    pub limit: Option<u16>,
}

#[derive(Serialize, Deserialize)]
struct Cursor {
    at: DateTime<Utc>,
    id: Uuid,
}

#[derive(Serialize, FromRow, utoipa::ToSchema)]
pub(crate) struct SubmissionSummary {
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
    valid: bool,
    created_at: DateTime<Utc>,
    late: bool,
    verdict: Option<String>,
    status: Option<String>,
    score: Option<f64>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct Page {
    items: Vec<SubmissionSummary>,
    next_cursor: Option<String>,
}

#[utoipa::path(get,path="/api/judging/submissions/page",params(Options),
 responses((status=200,description="Submission page ordered by newest first",body=Page)))]
pub async fn list_page(
    State(app): State<App>,
    Extension(auth): Extension<AuthContext>,
    Query(q): Query<Options>,
) -> Result<Json<Page>, Error> {
    let user = actor(&auth)?;
    let before = q.cursor.as_deref().map(decode_cursor).transpose()?;
    let limit = q.limit.unwrap_or(LIMIT_DEFAULT).clamp(1, LIMIT_MAX) as usize;
    let state="CASE WHEN j.status='pending' AND compile.first_claim_at IS NOT NULL THEN 'running' ELSE j.status END";
    let staff = jury(&auth);
    let judge_visibility = if staff {
        String::new()
    } else {
        format!("AND (NOT {LATE_SQL} OR {SHOW_LATE_SQL})")
    };
    let mut sql = QueryBuilder::<Postgres>::new(format!(
        r#"
        SELECT s.id,s.contest_id,s.scope_type,s.problem_id,s.problem_version_id,s.team_id,s.user_id,s.language_id,
               s.entry_point,s.files_manifest,s.active_judging_id,s.valid,s.created_at,{LATE_SQL} AS late,j.verdict,
               {state} AS status,j.score
        FROM submissions s LEFT JOIN contests c ON c.id=s.contest_id
        LEFT JOIN judging_contest_settings pref ON pref.contest_id=s.contest_id
        LEFT JOIN judgings j ON j.id=s.active_judging_id {judge_visibility}
        LEFT JOIN judge_tasks compile ON compile.judging_id=j.id AND compile.testcase_id IS NULL
        WHERE true"#
    ));
    if !staff {
        sql.push(" AND s.scope_type<>'reference' AND s.user_id=")
            .push_bind(user);
    }
    for (column, value) in [
        ("s.contest_id=", q.contest_id),
        ("s.team_id=", q.team_id),
        ("s.problem_id=", q.problem_id),
        ("s.language_id=", q.language_id),
    ] {
        if let Some(value) = value {
            sql.push(" AND ").push(column).push_bind(value);
        }
    }
    if let Some(verdict) = q.verdict {
        sql.push(" AND j.verdict=").push_bind(verdict.code());
    }
    if let Some(valid) = q.valid {
        sql.push(" AND s.valid=").push_bind(valid);
    }
    if let Some(status) = q.status {
        sql.push(" AND ")
            .push(state)
            .push("=")
            .push_bind(status.code());
    }
    if let Some(cursor) = before {
        sql.push(" AND (s.created_at,s.id)<(")
            .push_bind(cursor.at)
            .push(",")
            .push_bind(cursor.id)
            .push(")");
    }
    sql.push(" ORDER BY s.created_at DESC,s.id DESC LIMIT ")
        .push_bind(limit as i64 + 1);
    let mut items: Vec<SubmissionSummary> = sql.build_query_as().fetch_all(&app.pool).await?;
    let more = items.len() > limit;
    items.truncate(limit);
    let next_cursor = if more {
        items
            .last()
            .map(|last| {
                encode_cursor(&Cursor {
                    at: last.created_at,
                    id: last.id,
                })
            })
            .transpose()?
    } else {
        None
    };
    Ok(Json(Page { items, next_cursor }))
}

fn decode_cursor(text: &str) -> Result<Cursor, Error> {
    if text.len() > 180 {
        return Err(BAD);
    }
    let bytes = URL_SAFE_NO_PAD.decode(text).map_err(|_| BAD)?;
    serde_json::from_slice(&bytes).map_err(|_| BAD)
}
fn encode_cursor(value: &Cursor) -> Result<String, Error> {
    Ok(URL_SAFE_NO_PAD.encode(serde_json::to_vec(value).map_err(|_| BAD)?))
}
