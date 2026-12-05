//! DOMjudge v4 collection compatibility used by BAPCtools solve_stats.
use super::standard;
use crate::{require, setup, Error};
use axum::{
    extract::{Multipart, Path, Query, RawQuery, State},
    http::StatusCode,
    routing::get,
    Extension, Json, Router,
};
use identity::{AuthContext, Role};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::PgPool;
use std::collections::BTreeSet;

#[derive(Default, Deserialize)]
struct TeamQuery {
    public: Option<String>,
}

#[derive(Serialize)]
struct EffectiveJudgement {
    #[serde(flatten)]
    record: Value,
    valid: bool,
}

async fn collection(
    State(db): State<PgPool>,
    Path((external, kind)): Path<(String, String)>,
    Query(query): Query<TeamQuery>,
    Extension(auth): Extension<AuthContext>,
) -> Result<axum::response::Response, Error> {
    use axum::response::IntoResponse;

    let staff = standard::staff(&auth);
    let contest = standard::resolve(&db, &external, staff).await?;
    let view = match kind.as_str() {
        "teams" => staff && query.public.as_deref() != Some("1"),
        "languages" | "judgement-types" | "judgements" => staff,
        _ => return Err(Error(StatusCode::NOT_FOUND, "not_found")),
    };
    let rows = standard::legacy_records(&db, contest, view, &kind).await?;
    if kind == "judgements" {
        // The shared projection joins active_judging_id of valid submissions.
        // Superseded and staged candidates never enter this collection.
        return Ok(Json(
            rows.into_iter()
                .map(|record| EffectiveJudgement {
                    record,
                    valid: true,
                })
                .collect::<Vec<_>>(),
        )
        .into_response());
    }
    Ok(Json(rows).into_response())
}

const SUBMISSION_NOT_FOUND: Error = Error(StatusCode::NOT_FOUND, "not_found");

#[derive(Default)]
struct SubmissionQuery {
    ids: BTreeSet<String>,
    language: Option<String>,
}

impl SubmissionQuery {
    fn parse(raw: Option<&str>) -> Result<Self, Error> {
        let mut params = reqwest::Url::parse("http://localhost").expect("static query parser URL");
        params.set_query(raw);
        let mut query = Self::default();
        for (key, value) in params.query_pairs() {
            match key.as_ref() {
                "ids" => return Err(Error(StatusCode::BAD_REQUEST, "invalid_submission_id_list")),
                "language_id" => query.language = Some(value.into_owned()),
                key if key
                    .strip_prefix("ids[")
                    .and_then(|key| key.strip_suffix(']'))
                    .is_some_and(|key| key.bytes().all(|byte| byte.is_ascii_digit())) =>
                {
                    query.ids.insert(value.into_owned());
                }
                _ => {}
            }
        }
        Ok(query)
    }
}

pub(super) async fn submission_scope(
    db: &PgPool,
    external: &str,
    staff: bool,
    own_user: Option<uuid::Uuid>,
    judgehost: bool,
) -> Result<(uuid::Uuid, bool, String), Error> {
    // Prefer the project's native contest UUID like the multipart POST adapter.
    Ok(sqlx::query_as::<_, (uuid::Uuid, bool, String)>(
        "SELECT c.id,c.public,c.external_id FROM contests c WHERE (c.external_id=$1 OR c.id::text=$1)
          AND ($2 OR (c.browsing_open AND (c.public OR $4 OR EXISTS (
              SELECT 1 FROM teams t WHERE t.contest_id=c.id AND t.user_id=$3
          ))))
         ORDER BY (c.id::text=$1) DESC LIMIT 1",
    )
    .bind(external)
    .bind(staff)
    .bind(own_user)
    .bind(judgehost)
    .fetch_optional(db)
    .await?
    .ok_or(SUBMISSION_NOT_FOUND)?)
}

async fn read_submissions(
    db: &PgPool,
    external: &str,
    auth: &AuthContext,
    query: SubmissionQuery,
) -> Result<Vec<Value>, Error> {
    let staff = standard::staff(auth);
    let judgehost = auth.has(Role::Judgehost);
    let own_user = auth.user_id.filter(|_| auth.has(Role::Team));
    let (id, public, canonical) =
        submission_scope(db, external, staff, own_user, judgehost).await?;
    let ids: Vec<_> = query.ids.into_iter().collect();
    let rows = standard::native_submissions(
        db,
        id,
        staff || judgehost,
        standard::NativeSubmissionFilter {
            ids: (!ids.is_empty()).then_some(ids.as_slice()),
            language: query.language.as_deref(),
            include_late: !ids.is_empty() || auth.has(Role::Admin) || auth.has(Role::Judgehost),
            own_user,
            own_only: !public,
        },
        super::sources::allowed(auth).then_some(canonical.as_str()),
    )
    .await?;
    if !ids.is_empty() && rows.len() != ids.len() {
        return Err(SUBMISSION_NOT_FOUND);
    }
    Ok(rows)
}

pub(super) async fn submissions(
    State(db): State<PgPool>,
    Path(external): Path<String>,
    RawQuery(query): RawQuery,
    Extension(auth): Extension<AuthContext>,
) -> Result<Json<Vec<Value>>, Error> {
    Ok(Json(
        read_submissions(
            &db,
            &external,
            &auth,
            SubmissionQuery::parse(query.as_deref())?,
        )
        .await?,
    ))
}

pub(super) async fn submission(
    State(db): State<PgPool>,
    Path((external, id)): Path<(String, String)>,
    RawQuery(query): RawQuery,
    Extension(auth): Extension<AuthContext>,
) -> Result<Json<Value>, Error> {
    let mut query = SubmissionQuery::parse(query.as_deref())?;
    query.ids = BTreeSet::from([id]);
    Ok(Json(
        read_submissions(&db, &external, &auth, query)
            .await?
            .into_iter()
            .next()
            .ok_or(SUBMISSION_NOT_FOUND)?,
    ))
}

async fn problems(
    State(db): State<PgPool>,
    Path(external): Path<String>,
    Extension(auth): Extension<AuthContext>,
) -> Result<Json<Vec<Value>>, Error> {
    let staff = standard::staff(&auth);
    let contest = standard::resolve(&db, &external, staff).await?;
    Ok(Json(
        standard::legacy_records(&db, contest, staff, "problems").await?,
    ))
}

async fn import_contest(
    State(db): State<PgPool>,
    Extension(auth): Extension<AuthContext>,
    mut multipart: Multipart,
) -> Result<Json<String>, Error> {
    require(&auth, &[Role::Admin])?;
    let malformed = Error(StatusCode::BAD_REQUEST, "invalid_contest_configuration");
    let mut yaml = None;
    while let Some(field) = multipart.next_field().await.map_err(|_| malformed)? {
        if field.name() != Some("yaml") || yaml.is_some() {
            return Err(malformed);
        }
        yaml = Some(field.text().await.map_err(|_| malformed)?);
    }
    Ok(Json(
        setup::import_legacy_yaml(&db, &yaml.ok_or(malformed)?).await?,
    ))
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route(
            "/contests",
            get(standard::contest_list).post(import_contest),
        )
        .route("/contests/{external}", get(standard::contest))
        .route("/contests/{external}/", get(standard::contest))
        .route("/contests/{cid}/problems", get(problems))
        .route("/contests/{external}/submissions", get(submissions))
        .route(
            "/contests/{external}/submissions/{submission}",
            get(submission),
        )
        .route(
            "/contests/{external}/submissions/{submission}/files",
            get(super::sources::native_scoped),
        )
        .route(
            "/submissions/{submission}/files",
            get(super::sources::native_unscoped),
        )
        .route("/contests/{external}/{kind}", get(collection))
}
