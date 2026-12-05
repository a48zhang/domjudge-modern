use crate::{logic::Verdict, management as mgmt, repo, submissions as sub};
use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, patch, post},
    Extension, Json, Router,
};
use identity::{AuthContext, Role};
use object_store::{aws::AmazonS3Builder, ObjectStore};
use serde::Deserialize;
use serde_json::json;
use sqlx::PgPool;
use std::sync::Arc;
use uuid::Uuid;

#[derive(Clone)]
pub struct App {
    pub pool: PgPool,
    pub submission_interval_seconds: u32,
    pub store: Option<Arc<dyn ObjectStore>>,
    pub oss_source_uploads: bool,
}

/// `DOJ_S3_PROVIDER=oss` selects Aliyun OSS PutObject compatibility for hashed sources.
/// `DOJ_SUBMISSION_INTERVAL_SECONDS`: minimum whole seconds between accepted
/// submissions per contest/team. Missing or zero preserves DOMjudge's unpaced default.
pub fn router(pool: PgPool) -> Router {
    routes(configured_app(pool))
}

fn configured_app(pool: PgPool) -> App {
    let submission_interval_seconds = match std::env::var("DOJ_SUBMISSION_INTERVAL_SECONDS") {
        Ok(raw) => raw
            .parse()
            .expect("DOJ_SUBMISSION_INTERVAL_SECONDS must be an unsigned integer"),
        Err(std::env::VarError::NotPresent) => 0,
        Err(err) => panic!("invalid DOJ_SUBMISSION_INTERVAL_SECONDS: {err}"),
    };
    let mut builder = AmazonS3Builder::from_env().with_bucket_name(
        std::env::var("DOJ_S3_BUCKET")
            .or_else(|_| std::env::var("AWS_BUCKET"))
            .unwrap_or_default(),
    );
    if let Ok(region) = std::env::var("DOJ_S3_REGION") {
        builder = builder.with_region(region);
    }
    if let Ok(endpoint) = std::env::var("DOJ_S3_ENDPOINT") {
        builder = builder
            .with_allow_http(endpoint.starts_with("http://"))
            .with_endpoint(endpoint);
    }
    App {
        pool,
        submission_interval_seconds,
        oss_source_uploads: std::env::var("DOJ_S3_PROVIDER").as_deref() == Ok("oss"),
        store: builder
            .build()
            .ok()
            .map(|s| Arc::new(s) as Arc<dyn ObjectStore>),
    }
}

#[derive(Clone)]
pub struct ArchiveSourceReader {
    pool: PgPool,
    store: Arc<dyn ObjectStore>,
    oss_source_uploads: bool,
}
impl ArchiveSourceReader {
    pub async fn stage_history_source(
        &self,
        name: String,
        bytes: axum::body::Bytes,
    ) -> Result<crate::history::SourceFile, object_store::Error> {
        crate::history::stage_source(self.store.as_ref(), self.oss_source_uploads, name, bytes)
            .await
    }

    pub async fn read_history_sources(
        &self,
        scope: &crate::history::Scope,
        external_submission: &str,
        byte_budget: usize,
    ) -> Result<Vec<(String, Vec<u8>)>, crate::ArchiveSourceError> {
        crate::history::read_sources(
            &self.pool,
            self.store.as_ref(),
            scope,
            external_submission,
            byte_budget,
        )
        .await
    }

    pub async fn read_history_source_bundles(
        &self,
        scope: &crate::history::Scope,
        ids: &[String],
        byte_budget: usize,
    ) -> Result<crate::history::HistorySourceBundles, crate::ArchiveSourceError> {
        crate::history::read_all_sources(&self.pool, self.store.as_ref(), scope, ids, byte_budget)
            .await
    }

    pub async fn read(
        &self,
        contest: Uuid,
        ids: &[Uuid],
        byte_budget: usize,
    ) -> Result<Vec<(Uuid, Vec<(String, Vec<u8>)>)>, crate::ArchiveSourceError> {
        crate::read_archive_sources(&self.pool, self.store.as_ref(), contest, ids, byte_budget)
            .await
    }
}

pub fn router_and_archive_reader(pool: PgPool) -> (Router, Option<ArchiveSourceReader>) {
    let app = configured_app(pool);
    let reader = app.store.as_ref().map(|store| ArchiveSourceReader {
        pool: app.pool.clone(),
        store: store.clone(),
        oss_source_uploads: app.oss_source_uploads,
    });
    (routes(app), reader)
}

pub fn router_with_store(pool: PgPool, store: Arc<dyn ObjectStore>) -> Router {
    router_with_store_and_submission_interval(pool, store, 0)
}

pub fn router_with_store_and_submission_interval(
    pool: PgPool,
    store: Arc<dyn ObjectStore>,
    submission_interval_seconds: u32,
) -> Router {
    routes(App {
        pool,
        submission_interval_seconds,
        store: Some(store),
        oss_source_uploads: false,
    })
}

fn routes(app: App) -> Router {
    Router::new()
        .route(
            "/api/judging/jobs/{id}/priority",
            patch(mgmt::set_job_priority),
        )
        .route("/api/judging/tasks/claim", post(claim))
        .route("/api/judging/tasks/{id}/renew", post(renew))
        .route("/api/judging/tasks/{id}/result", post(finish))
        .route("/api/judging/source", post(sub::upload))
        .route("/api/contests/{id}/submissions", post(sub::native_submit))
        .route("/api/judging/submissions", get(sub::list).post(sub::accept))
        .route(
            "/api/judging/problems/{problem_id}/versions/{version_id}/references",
            get(crate::references::list),
        )
        .route(
            "/api/judging/submissions/page",
            get(crate::pagination::list_page),
        )
        .route(
            "/api/judging/submissions/{id}",
            get(crate::diagnostics::detail),
        )
        .route(
            "/api/judging/submissions/{id}/source/{sha256}",
            get(sub::source),
        )
        .route(
            "/api/judging/submissions/{id}/validity",
            patch(sub::validity),
        )
        .route(
            "/api/judging/submissions/{id}/verdict",
            patch(sub::override_verdict),
        )
        .route("/api/judging/submissions/{id}/full", post(sub::full))
        .route(
            "/api/judging/submissions/{id}/runs/{run_id}/diagnostics/{kind}",
            get(crate::diagnostics::read_artifact),
        )
        .route(
            "/api/judging/contests/{contest_id}/sample-details",
            get(crate::diagnostics::get_sample_details).put(crate::diagnostics::set_sample_details),
        )
        .route(
            "/api/judging/rejudgings",
            get(mgmt::rejudgings).post(mgmt::create_rejudging),
        )
        .route("/api/judging/rejudgings/{id}", get(mgmt::rejudging))
        .route("/api/judging/rejudgings/{id}/apply", post(mgmt::apply))
        .route("/api/judging/rejudgings/{id}/cancel", post(mgmt::cancel))
        .route(
            "/api/judging/hosts",
            get(mgmt::hosts).post(mgmt::create_host),
        )
        .route("/api/judging/hosts/{id}", patch(mgmt::host))
        .route("/api/judging/hosts/{id}/heartbeat", post(mgmt::heartbeat))
        .route("/api/judging/errors", get(mgmt::errors))
        .route("/api/judging/errors/{id}/resolve", post(mgmt::resolve))
        .with_state(app)
}

pub struct Error(pub StatusCode, pub &'static str);
impl IntoResponse for Error {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"error": self.1}))).into_response()
    }
}
impl From<sqlx::Error> for Error {
    fn from(err: sqlx::Error) -> Self {
        match err.as_database_error() {
            Some(db) if db.is_unique_violation() => Self(StatusCode::CONFLICT, "duplicate"),
            Some(db) if db.is_foreign_key_violation() => {
                Self(StatusCode::BAD_REQUEST, "reference_not_found")
            }
            _ => {
                eprintln!("judging database: {err}");
                Self(StatusCode::INTERNAL_SERVER_ERROR, "judging_database_error")
            }
        }
    }
}
impl From<object_store::Error> for Error {
    fn from(err: object_store::Error) -> Self {
        match err {
            object_store::Error::NotFound { .. } => NOT_FOUND,
            err => {
                eprintln!("judging object storage: {err}");
                Self(StatusCode::SERVICE_UNAVAILABLE, "object_storage_error")
            }
        }
    }
}
pub const NOT_FOUND: Error = Error(StatusCode::NOT_FOUND, "not_found");
pub const BAD: Error = Error(StatusCode::BAD_REQUEST, "invalid_request");
pub const CONFLICT: Error = Error(StatusCode::CONFLICT, "invalid_state");
pub const FORBIDDEN: Error = Error(StatusCode::FORBIDDEN, "forbidden");

pub fn actor(auth: &AuthContext) -> Result<Uuid, Error> {
    auth.user_id
        .ok_or(Error(StatusCode::UNAUTHORIZED, "authentication_required"))
}
pub fn jury(auth: &AuthContext) -> bool {
    auth.has(Role::Jury) || auth.has(Role::Admin)
}
pub fn jury_actor(auth: &AuthContext) -> Result<Uuid, Error> {
    if jury(auth) {
        actor(auth)
    } else {
        Err(FORBIDDEN)
    }
}
fn worker_actor(auth: &AuthContext) -> Result<Uuid, Error> {
    if auth.has(Role::Judgehost) {
        actor(auth)
    } else {
        Err(FORBIDDEN)
    }
}
impl App {
    pub fn store(&self) -> Result<&dyn ObjectStore, Error> {
        self.store.as_deref().ok_or(Error(
            StatusCode::SERVICE_UNAVAILABLE,
            "object_storage_unconfigured",
        ))
    }
}
#[derive(Deserialize, utoipa::ToSchema)]
struct Claim {
    worker_id: Uuid,
}
#[derive(Deserialize, utoipa::ToSchema)]
struct Renewal {
    worker_id: Uuid,
    lease_epoch: i64,
}
#[derive(Deserialize, utoipa::ToSchema)]
struct ResultInput {
    worker_id: Uuid,
    lease_epoch: i64,
    verdict: Verdict,
    score: Option<f64>,
    score_multiplier: Option<f64>,
    cpu_time_ms: Option<i64>,
    wall_time_ms: Option<i64>,
    mem_kb: Option<i64>,
    output_diff_key: Option<String>,
    validator_log_key: Option<String>,
    judge_message_matches: Option<Vec<bool>>,
    interaction_log_key: Option<String>,
    compile_output: Option<String>,
    artifact_key: Option<String>,
    internal_error_scope: Option<ErrorScope>,
    internal_error: Option<String>,
}
#[derive(Deserialize, serde::Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
enum ErrorScope {
    Host,
    Problem,
}
#[utoipa::path(post, path = "/api/judging/tasks/claim", request_body = Claim, responses((status = 200, description = "Judging request completed", body = crate::repo::Lease), (status = 204, description = "No executable task")))]
async fn claim(
    State(app): State<App>,
    Extension(auth): Extension<AuthContext>,
    Json(input): Json<Claim>,
) -> Result<Response, Error> {
    let actor = worker_actor(&auth)?;
    Ok(
        match repo::claim(&app.pool, actor, input.worker_id).await? {
            Some(lease) => Json(lease).into_response(),
            None => StatusCode::NO_CONTENT.into_response(),
        },
    )
}
#[utoipa::path(post, path = "/api/judging/tasks/{id}/renew", request_body = Renewal, params(("id" = Uuid, Path)), responses((status = 200, description = "Judging request completed", body = Object)))]
async fn renew(
    State(app): State<App>,
    Extension(auth): Extension<AuthContext>,
    Path(id): Path<Uuid>,
    Json(input): Json<Renewal>,
) -> Result<Response, Error> {
    let actor = worker_actor(&auth)?;
    let until = repo::renew(&app.pool, actor, input.worker_id, id, input.lease_epoch)
        .await?
        .ok_or(Error(StatusCode::CONFLICT, "stale_lease"))?;
    Ok(Json(json!({"lease_until":until})).into_response())
}
#[utoipa::path(post, path = "/api/judging/tasks/{id}/result", request_body = ResultInput, params(("id" = Uuid, Path)), responses((status = 204, description = "Judging request completed")))]
async fn finish(
    State(app): State<App>,
    Extension(auth): Extension<AuthContext>,
    Path(id): Path<Uuid>,
    Json(input): Json<ResultInput>,
) -> Result<StatusCode, Error> {
    let actor = worker_actor(&auth)?;
    if [
        &input.artifact_key,
        &input.output_diff_key,
        &input.validator_log_key,
        &input.interaction_log_key,
    ]
    .into_iter()
    .filter_map(|value| value.as_deref())
    .any(|x| !crate::submissions::digest(x))
    {
        return Err(BAD);
    }
    let mut result = json!({"verdict":input.verdict.code(),"score":input.score,"score_multiplier":input.score_multiplier,"cpu_time_ms":input.cpu_time_ms,"wall_time_ms":input.wall_time_ms,
        "mem_kb":input.mem_kb,"output_diff_key":input.output_diff_key,"validator_log_key":input.validator_log_key,"interaction_log_key":input.interaction_log_key,"compile_output":input.compile_output,"artifact_key":input.artifact_key, "internal_error_scope":input.internal_error_scope, "internal_error":input.internal_error});
    if let Some(matches) = input.judge_message_matches {
        result["judge_message_matches"] = json!(matches);
    }
    match repo::finish(
        &app.pool,
        actor,
        input.worker_id,
        id,
        input.lease_epoch,
        result,
    )
    .await?
    .as_str()
    {
        "accepted" | "duplicate" => {
            mgmt::auto_apply_after_task(&app.pool, id).await?;
            Ok(StatusCode::NO_CONTENT)
        }
        _ => Err(Error(StatusCode::CONFLICT, "stale_lease")),
    }
}
