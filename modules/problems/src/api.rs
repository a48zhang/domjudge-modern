use crate::{
    logic::{self, Blob, IcpcZip, Package, Parser},
    repo::{self, Executable, Language, LanguageInput, Problem, ProblemInput, Version},
};
use axum::{
    body::Bytes,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, put},
    Extension, Json, Router,
};
use identity::{AuthContext, Role};
use object_store::ObjectStore;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use std::{future::Future, pin::Pin, sync::Arc};
use uuid::Uuid;

/// The control-plane maintenance command uses the same bucket configuration as imports.
pub fn object_store_from_env() -> Result<Arc<dyn ObjectStore>, object_store::Error> {
    repo::store_from_env()
}

pub struct VerificationRequest {
    pub pool: PgPool,
    pub store: Arc<dyn ObjectStore>,
    pub actor: Uuid,
    pub problem: Uuid,
    pub version: Uuid,
    pub manifest: serde_json::Value,
}

type VerifyFuture = Pin<Box<dyn Future<Output = Result<usize, String>> + Send>>;
type Verifier = Arc<dyn Fn(VerificationRequest) -> VerifyFuture + Send + Sync>;

#[derive(Clone)]
struct App {
    pool: PgPool,
    store: Result<Arc<dyn ObjectStore>, Arc<object_store::Error>>,
    verify: Option<Verifier>,
    legacy_stock_compare: Option<String>,
}

impl App {
    fn store(&self) -> Result<Arc<dyn ObjectStore>, ApiError> {
        self.store.clone().map_err(|_| ApiError::StorageUnavailable)
    }
}

#[derive(thiserror::Error, Debug)]
pub enum ApiError {
    #[error("jury or admin access required")]
    Forbidden,
    #[error("{0}")]
    BadRequest(String),
    #[error("problem object storage is not configured")]
    StorageUnavailable,
    #[error("package parser failed to start")]
    ParseWorker,
    #[error(transparent)]
    Sql(#[from] sqlx::Error),
    #[error(transparent)]
    Store(#[from] object_store::Error),
    #[error(transparent)]
    Package(#[from] logic::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, expose) = match &self {
            Self::Forbidden => (StatusCode::FORBIDDEN, true),
            Self::Package(_) | Self::BadRequest(_) => (StatusCode::UNPROCESSABLE_ENTITY, true),
            Self::Sql(sqlx::Error::RowNotFound)
            | Self::Store(object_store::Error::NotFound { .. }) => (StatusCode::NOT_FOUND, false),
            Self::Sql(sqlx::Error::Database(e)) if e.is_unique_violation() => {
                (StatusCode::CONFLICT, false)
            }
            Self::Sql(sqlx::Error::Database(e)) if e.is_check_violation() => {
                (StatusCode::UNPROCESSABLE_ENTITY, false)
            }
            Self::Store(_) | Self::StorageUnavailable => (StatusCode::SERVICE_UNAVAILABLE, false),
            _ => (StatusCode::INTERNAL_SERVER_ERROR, false),
        };
        let message = if expose {
            self.to_string()
        } else {
            status.canonical_reason().unwrap_or("Error").into()
        };
        (status, Json(serde_json::json!({ "error": message }))).into_response()
    }
}

fn staff(ctx: Option<Extension<AuthContext>>) -> bool {
    ctx.is_some_and(|Extension(ctx)| ctx.has(Role::Jury) || ctx.has(Role::Admin))
}

fn require_staff(ctx: Option<Extension<AuthContext>>) -> Result<(), ApiError> {
    if staff(ctx) {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

pub fn router(pool: PgPool) -> Router {
    router_inner(App {
        pool,
        store: repo::store_from_env().map_err(Arc::new),
        verify: None,
        legacy_stock_compare: std::env::var("DOJ_LEGACY_STOCK_COMPARE_SHA256").ok(),
    })
}

pub fn router_with_store(pool: PgPool, store: Arc<dyn ObjectStore>) -> Router {
    router_with_store_and_legacy_compare(pool, store, None)
}

pub fn router_with_store_and_legacy_compare(
    pool: PgPool,
    store: Arc<dyn ObjectStore>,
    legacy_stock_compare: Option<String>,
) -> Router {
    router_inner(App {
        pool,
        store: Ok(store),
        verify: None,
        legacy_stock_compare,
    })
}

pub fn router_with_verification<F, Fut>(pool: PgPool, verify: F) -> Router
where
    F: Fn(VerificationRequest) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<usize, String>> + Send + 'static,
{
    PackageImports::new(pool, verify).router()
}

fn router_inner(app: App) -> Router {
    Router::new()
        .route("/api/problems", get(list).post(create))
        .route(
            "/api/problems/languages",
            get(languages).post(create_language),
        )
        .route("/api/problems/languages/{id}", put(update_language))
        .route(
            "/api/problems/executables",
            get(executables).post(upload_executable),
        )
        .route("/api/problems/{id}", get(find).put(update))
        .route(
            "/api/problems/{id}/versions",
            get(versions).post(upload_version),
        )
        .route("/api/problems/{id}/versions/{version}", get(version))
        .route(
            "/api/problems/{id}/versions/{version}/package.zip",
            get(package_zip),
        )
        .route("/api/problems/{id}/active-version", put(activate))
        .route("/api/problems/{id}/samples.zip", get(sample_zip))
        .route("/api/problems/{id}/materials", get(materials))
        .route("/api/problems/{id}/materials/{hash}", get(material))
        .layer(DefaultBodyLimit::max(64 * 1024 * 1024))
        .with_state(app)
}

#[utoipa::path(get, path="/api/problems", tag="problems", responses((status=200, description="Successful response", body=[Problem])))]
async fn list(
    State(app): State<App>,
    ctx: Option<Extension<AuthContext>>,
) -> Result<Json<Vec<Problem>>, ApiError> {
    Ok(Json(repo::list(&app.pool, staff(ctx)).await?))
}

#[utoipa::path(get, path="/api/problems/{id}", tag="problems", params(("id" = Uuid, Path)), responses((status=200, description="Successful response", body=Problem)))]
async fn find(
    State(app): State<App>,
    Path(id): Path<Uuid>,
    ctx: Option<Extension<AuthContext>>,
) -> Result<Json<Problem>, ApiError> {
    Ok(Json(repo::find(&app.pool, id, staff(ctx)).await?))
}

fn validate_problem(p: &ProblemInput) -> Result<(), ApiError> {
    if p.external_id.trim().is_empty()
        || p.name.trim().is_empty()
        || !matches!(p.visibility.as_str(), "private" | "public")
    {
        return Err(ApiError::BadRequest(
            "external_id, name and valid visibility are required".into(),
        ));
    }
    Ok(())
}

#[utoipa::path(post, path="/api/problems", tag="problems", request_body=ProblemInput, responses((status=201, description="Successful response", body=Problem)))]
async fn create(
    State(app): State<App>,
    ctx: Option<Extension<AuthContext>>,
    Json(p): Json<ProblemInput>,
) -> Result<(StatusCode, Json<Problem>), ApiError> {
    require_staff(ctx)?;
    validate_problem(&p)?;
    Ok((StatusCode::CREATED, Json(repo::create(&app.pool, p).await?)))
}

#[utoipa::path(put, path="/api/problems/{id}", tag="problems", params(("id" = Uuid, Path)), request_body=ProblemInput, responses((status=200, description="Successful response", body=Problem)))]
async fn update(
    State(app): State<App>,
    Path(id): Path<Uuid>,
    ctx: Option<Extension<AuthContext>>,
    Json(p): Json<ProblemInput>,
) -> Result<Json<Problem>, ApiError> {
    require_staff(ctx)?;
    validate_problem(&p)?;
    Ok(Json(repo::update(&app.pool, id, p).await?))
}

#[utoipa::path(get, path="/api/problems/{id}/versions", tag="problems", params(("id" = Uuid, Path)), responses((status=200, description="Successful response", body=[Version])))]
async fn versions(
    State(app): State<App>,
    Path(id): Path<Uuid>,
    ctx: Option<Extension<AuthContext>>,
) -> Result<Json<Vec<Version>>, ApiError> {
    require_staff(ctx)?;
    Ok(Json(repo::list_versions(&app.pool, id).await?))
}

#[utoipa::path(get, path="/api/problems/{id}/versions/{version}", tag="problems", params(("id" = Uuid, Path), ("version" = Uuid, Path)), responses((status=200, description="Successful response", body=Version)))]
async fn version(
    State(app): State<App>,
    Path((id, version)): Path<(Uuid, Uuid)>,
    ctx: Option<Extension<AuthContext>>,
) -> Result<Json<Version>, ApiError> {
    require_staff(ctx)?;
    Ok(Json(repo::find_version(&app.pool, id, version).await?))
}

#[utoipa::path(post, path="/api/problems/{id}/versions", tag="problems", params(("id" = Uuid, Path)), request_body(content=Vec<u8>, content_type="application/zip"), responses((status=201, description="Successful response", body=ImportedVersion)))]
async fn upload_version(
    State(app): State<App>,
    Path(id): Path<Uuid>,
    ctx: Option<Extension<AuthContext>>,
    bytes: Bytes,
) -> Result<(StatusCode, Json<ImportedVersion>), ApiError> {
    let actor = ctx.as_ref().and_then(|Extension(ctx)| ctx.user_id);
    require_staff(ctx)?;
    let problem = repo::find(&app.pool, id, true).await?;
    let parsed = parse_package(bytes).await?;
    Ok((
        StatusCode::CREATED,
        Json(persist_package(&app, problem, parsed, actor).await?),
    ))
}

async fn parse_package(bytes: Bytes) -> Result<Package, ApiError> {
    Ok(tokio::task::spawn_blocking(move || IcpcZip.parse(&bytes))
        .await
        .map_err(|_| ApiError::ParseWorker)??)
}

async fn named_executable_archive(
    pool: &PgPool,
    store: &dyn ObjectStore,
    property: &str,
    kind: &str,
    name: &str,
) -> Result<(String, Bytes), ApiError> {
    let mut candidates = repo::named_executables(pool, kind, name).await?;
    let executable = match candidates.len() {
        1 => candidates.pop().unwrap(),
        0 => {
            return Err(ApiError::BadRequest(format!(
                "{property} '{name}' is not registered as a {kind} executable"
            )))
        }
        _ => {
            return Err(ApiError::BadRequest(format!(
                "{property} '{name}' resolves to multiple {} archives",
                kind.replace('_', " ")
            )))
        }
    };
    let archive = store
        .get(&object_store::path::Path::from(executable.archive_blob_key))
        .await?
        .bytes()
        .await?;
    Ok((executable.sha256, archive))
}

async fn persist_package(
    app: &App,
    problem: Problem,
    mut p: Package,
    actor: Option<Uuid>,
) -> Result<ImportedVersion, ApiError> {
    let id = problem.id;
    let store = app.store()?;
    if let Some(base_id) = problem.active_version_id.filter(|_| p.is_testcase_patch()) {
        let version = repo::find_version(&app.pool, id, base_id).await?;
        let base = repo::manifest(store.as_ref(), &version.manifest_hash).await?;
        p = p.merge_testcases(base)?;
    }
    if let Some(name) = p.legacy_run_name() {
        let (hash, archive) =
            named_executable_archive(&app.pool, store.as_ref(), "special_run", "run", name).await?;
        p.pin_legacy_run(hash, &archive)?;
    }
    if let Some(name) = p.legacy_compare_name() {
        let (hash, archive) = named_executable_archive(
            &app.pool,
            store.as_ref(),
            "special_compare",
            "output_validator",
            name,
        )
        .await?;
        p.pin_legacy_compare(hash, &archive)?;
    } else if let Some(hash) = app
        .legacy_stock_compare
        .as_ref()
        .filter(|_| p.needs_legacy_stock_compare())
    {
        let key = sqlx::query_scalar::<_, String>(
            "SELECT archive_blob_key FROM executables WHERE type='output_validator' AND sha256=$1 LIMIT 1",
        ).bind(hash).fetch_optional(&app.pool).await?.ok_or_else(|| ApiError::BadRequest(
            "configured legacy stock comparator archive is not registered".into(),
        ))?;
        let archive = store
            .get(&object_store::path::Path::from(key))
            .await?
            .bytes()
            .await?;
        p.pin_legacy_stock_compare(hash.clone(), &archive)?;
    }
    repo::upload(store.clone(), p.blobs).await?;
    let version = repo::insert_version(&app.pool, id, &p.manifest_hash, &p.manifest).await?;
    let reference_verification = if p.manifest.reference_submissions.is_empty() {
        None
    } else {
        let found = p.manifest.reference_submissions.len();
        Some(match (&app.verify, actor) {
            (Some(verify), Some(actor)) => {
                let request = VerificationRequest {
                    pool: app.pool.clone(),
                    store,
                    actor,
                    problem: id,
                    version: version.id,
                    manifest: serde_json::to_value(&p.manifest)?,
                };
                match verify(request).await {
                    Ok(newly_scheduled) => VerificationOutcome::Processed {
                        found,
                        newly_scheduled,
                    },
                    Err(message) => VerificationOutcome::Failed { found, message },
                }
            }
            _ => VerificationOutcome::Unavailable { found },
        })
    };
    Ok(ImportedVersion {
        version,
        reference_verification,
    })
}

/// Composition entry for DOMjudge's legacy import. The adapter authorizes the
/// admin operation; this service owns problem rows and immutable versions.
#[derive(Clone)]
pub struct PackageImports(App);

impl PackageImports {
    pub fn new<F, Fut>(pool: PgPool, verify: F) -> Self
    where
        F: Fn(VerificationRequest) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<usize, String>> + Send + 'static,
    {
        let callback = Arc::new(move |r| -> VerifyFuture { Box::pin(verify(r)) });
        Self(App {
            pool,
            store: repo::store_from_env().map_err(Arc::new),
            verify: Some(callback),
            legacy_stock_compare: std::env::var("DOJ_LEGACY_STOCK_COMPARE_SHA256").ok(),
        })
    }

    pub fn router(&self) -> Router {
        router_inner(self.0.clone())
    }

    pub async fn put_blob(&self, bytes: Bytes) -> Result<String, ApiError> {
        let hash = logic::sha256(&bytes);
        let store = self.0.store()?;
        repo::upload(store, [(logic::blob_key(&hash), bytes)]).await?;
        Ok(hash)
    }

    pub async fn read_blob(&self, hash: &str) -> Result<Bytes, ApiError> {
        let store = self.0.store()?;
        Ok(store
            .get(&object_store::path::Path::from(logic::blob_key(hash)))
            .await?
            .bytes()
            .await?)
    }

    pub async fn catalog_problem(
        db: &mut sqlx::PgConnection,
        external_id: String,
        name: String,
        time_limit: Option<f64>,
    ) -> Result<Uuid, ApiError> {
        let input = ProblemInput {
            external_id,
            name,
            visibility: "private".into(),
        };
        validate_problem(&input)?;
        if time_limit.is_some_and(|seconds| !seconds.is_finite() || seconds <= 0.0) {
            return Err(ApiError::BadRequest(
                "time_limit must be a positive number of seconds".into(),
            ));
        }
        repo::upsert_catalog(db, input, time_limit)
            .await
            .map_err(Into::into)
    }

    pub async fn import_and_activate(
        &self,
        existing: Option<Uuid>,
        external_id: String,
        bytes: Bytes,
        actor: Uuid,
    ) -> Result<Uuid, ApiError> {
        let mut parsed = parse_package(bytes).await?;
        let problem = if let Some(id) = existing {
            repo::find(&self.0.pool, id, true).await?
        } else {
            let input = ProblemInput {
                external_id,
                name: parsed.manifest.name.clone(),
                visibility: "private".into(),
            };
            validate_problem(&input)?;
            // ZIP-only imports cannot rename an already linked problem.
            repo::get_or_create_catalog(&self.0.pool, input).await?
        };
        let id = problem.id;
        if !parsed.manifest.limits.contains_key("time_limit") {
            if let Some(seconds) = repo::catalog_time_limit(&self.0.pool, id).await? {
                parsed = parsed.with_catalog_time_limit(seconds)?;
            }
        }
        let imported = persist_package(&self.0, problem, parsed, Some(actor)).await?;
        repo::activate(&self.0.pool, id, imported.version.id).await?;
        Ok(id)
    }
}

#[derive(Serialize, utoipa::ToSchema)]
struct ImportedVersion {
    #[serde(flatten)]
    version: Version,
    #[serde(skip_serializing_if = "Option::is_none")]
    reference_verification: Option<VerificationOutcome>,
}

#[derive(Serialize, utoipa::ToSchema)]
#[serde(tag = "status", rename_all = "snake_case")]
enum VerificationOutcome {
    Processed {
        found: usize,
        newly_scheduled: usize,
    },
    Failed {
        found: usize,
        message: String,
    },
    Unavailable {
        found: usize,
    },
}

#[derive(Deserialize, utoipa::ToSchema)]
struct Activate {
    version_id: Uuid,
}

#[utoipa::path(put, path="/api/problems/{id}/active-version", tag="problems", params(("id" = Uuid, Path)), request_body=Activate, responses((status=200, description="Successful response", body=Problem)))]
async fn activate(
    State(app): State<App>,
    Path(id): Path<Uuid>,
    ctx: Option<Extension<AuthContext>>,
    Json(input): Json<Activate>,
) -> Result<Json<Problem>, ApiError> {
    require_staff(ctx)?;
    Ok(Json(repo::activate(&app.pool, id, input.version_id).await?))
}

#[derive(Serialize, utoipa::ToSchema)]
struct Materials {
    limits: serde_json::Value,
    statements: Vec<Blob>,
    attachments: Vec<Blob>,
    samples: Vec<logic::Testcase>,
    sample_interactions: Vec<Blob>,
    sample_downloads: Vec<Blob>,
}

impl Materials {
    fn sample_files(&self) -> impl Iterator<Item = &Blob> {
        self.samples
            .iter()
            .flat_map(|c| [&c.input, &c.answer])
            .chain(&self.sample_interactions)
            .chain(&self.sample_downloads)
    }
}

#[derive(Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct MaterialScope {
    contest_id: Option<Uuid>,
    public_only: Option<bool>,
}

impl MaterialScope {
    async fn may_read_private(
        &self,
        app: &App,
        ctx: Option<Extension<AuthContext>>,
        problem: Uuid,
    ) -> Result<bool, ApiError> {
        if let Some(contest) = self.contest_id {
            let auth = ctx
                .map(|Extension(auth)| auth)
                .unwrap_or_else(AuthContext::anonymous);
            contest::setup::authorize_problem_materials(
                &app.pool,
                &auth,
                contest,
                problem,
                self.public_only.unwrap_or_default(),
            )
            .await?;
            return Ok(true);
        }
        if self.public_only.unwrap_or_default() {
            return Err(sqlx::Error::RowNotFound.into());
        }
        Ok(staff(ctx))
    }

    fn apply_cache_scope(&self, mut response: Response) -> Response {
        if self.contest_id.is_some() {
            response.headers_mut().insert(
                header::CACHE_CONTROL,
                header::HeaderValue::from_static("private, no-store"),
            );
        }
        response
    }
}

async fn public_materials(
    app: &App,
    id: Uuid,
    may_read_private: bool,
) -> Result<Materials, ApiError> {
    let problem = repo::find(&app.pool, id, may_read_private).await?;
    let version = repo::find_version(
        &app.pool,
        id,
        problem.active_version_id.ok_or(sqlx::Error::RowNotFound)?,
    )
    .await?;
    let manifest = repo::manifest(app.store()?.as_ref(), &version.manifest_hash).await?;
    let transcript_mode = matches!(
        manifest.validation_mode.as_str(),
        "interactive" | "multi-pass"
    );
    let mut sample_interactions = Vec::new();
    let mut sample_downloads = Vec::new();
    if transcript_mode {
        sample_interactions.extend(
            manifest
                .files
                .iter()
                .filter(|blob| {
                    blob.path.starts_with("data/sample/") && blob.path.ends_with(".interaction")
                })
                .cloned(),
        );
        let examples = sample_interactions
            .iter()
            .filter_map(|blob| blob.path.strip_suffix(".interaction"))
            .collect::<std::collections::BTreeSet<_>>();
        // The display transcript and its explicit download companions are public.
        // The test input and expected answer remain available only in the judge package.
        sample_downloads.extend(
            manifest
                .files
                .iter()
                .filter(|blob| {
                    blob.path
                        .strip_suffix(".in.download")
                        .or_else(|| blob.path.strip_suffix(".ans.download"))
                        .is_some_and(|stem| examples.contains(stem))
                })
                .cloned(),
        );
    }
    let mut samples: Vec<_> = manifest
        .testcases
        .into_iter()
        .filter(|case| !transcript_mode && case.sample)
        .collect();
    if !transcript_mode && manifest.version.as_deref() == Some("2025-09") {
        let files: std::collections::BTreeMap<_, _> = manifest
            .files
            .iter()
            .map(|blob| (blob.path.as_str(), blob))
            .collect();
        for sample in &mut samples {
            let override_download = |target: &mut Blob, suffixes: &[&str]| {
                if let Some(replacement) = suffixes.iter().find_map(|suffix| {
                    let path = format!("{}{}", sample.id, suffix);
                    files.get(path.as_str()).copied()
                }) {
                    let mut replacement = replacement.clone();
                    // Keep the original download filename and use the
                    // override's content address for the public response.
                    replacement.path.clone_from(&target.path);
                    *target = replacement;
                }
            };
            override_download(&mut sample.input, &[".in.download"]);
            override_download(&mut sample.answer, &[".out", ".ans.download"]);
        }
    }
    Ok(Materials {
        limits: version.limits,
        statements: manifest.statements,
        attachments: manifest.attachments,
        samples,
        sample_interactions,
        sample_downloads,
    })
}

#[utoipa::path(get, path="/api/problems/{id}/materials", tag="problems", params(("id" = Uuid, Path), MaterialScope), responses((status=200, description="Successful response", body=Materials)))]
async fn materials(
    State(app): State<App>,
    Path(id): Path<Uuid>,
    ctx: Option<Extension<AuthContext>>,
    Query(scope): Query<MaterialScope>,
) -> Result<Response, ApiError> {
    let allowed = scope.may_read_private(&app, ctx, id).await?;
    let materials = public_materials(&app, id, allowed).await?;
    Ok(scope.apply_cache_scope(Json(materials).into_response()))
}

#[utoipa::path(get, path="/api/problems/{id}/materials/{hash}", tag="problems", params(("id" = Uuid, Path), ("hash" = String, Path), MaterialScope), responses((status=200, description="Successful response", body=Vec<u8>, content_type="application/octet-stream")))]
async fn material(
    State(app): State<App>,
    Path((id, hash)): Path<(Uuid, String)>,
    ctx: Option<Extension<AuthContext>>,
    Query(scope): Query<MaterialScope>,
) -> Result<Response, ApiError> {
    let allowed = scope.may_read_private(&app, ctx, id).await?;
    let m = public_materials(&app, id, allowed).await?;
    let statement = m.statements.iter().find(|b| b.sha256 == hash);
    let b = statement
        .or_else(|| {
            m.attachments
                .iter()
                .chain(m.sample_files())
                .find(|b| b.sha256 == hash)
        })
        .ok_or(sqlx::Error::RowNotFound)?;
    let bytes = app
        .store()?
        .get(&object_store::path::Path::from(b.key.clone()))
        .await?
        .bytes()
        .await?;
    // HTML and SVG assets are served as downloads, so an uploaded statement cannot execute on the judge origin.
    let disposition = if b.path.to_ascii_lowercase().ends_with(".pdf") {
        "inline"
    } else {
        "attachment"
    };
    let mime = if disposition == "inline" {
        "application/pdf"
    } else {
        "application/octet-stream"
    };
    let mut response = (
        [
            (header::CONTENT_TYPE, mime),
            (header::CONTENT_DISPOSITION, disposition),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        bytes,
    )
        .into_response();
    if statement.is_some()
        && mime == "application/pdf"
        && scope.contest_id.is_some()
        && scope.public_only == Some(true)
    {
        // The authorization above used the public audience. Give shared venue
        // caches a bounded window while browsers revalidate each fetch.
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            header::HeaderValue::from_static("public, max-age=0, s-maxage=5"),
        );
        Ok(response)
    } else {
        Ok(scope.apply_cache_scope(response))
    }
}

#[utoipa::path(get, path="/api/problems/languages", tag="problems", responses((status=200, description="Successful response", body=[Language])))]
async fn languages(
    State(app): State<App>,
    ctx: Option<Extension<AuthContext>>,
) -> Result<Json<Vec<Language>>, ApiError> {
    let privileged = staff(ctx);
    let mut languages = repo::list_languages(&app.pool, privileged).await?;
    if !privileged {
        for l in &mut languages {
            l.compile_exec_hash.clear();
        }
    }
    Ok(Json(languages))
}

#[utoipa::path(post, path="/api/problems/languages", tag="problems", request_body=LanguageInput, responses((status=201, description="Successful response", body=Language)))]
async fn create_language(
    State(app): State<App>,
    ctx: Option<Extension<AuthContext>>,
    Json(l): Json<LanguageInput>,
) -> Result<(StatusCode, Json<Language>), ApiError> {
    require_staff(ctx)?;
    Ok((
        StatusCode::CREATED,
        Json(save_language(&app.pool, Uuid::now_v7(), l).await?),
    ))
}

#[utoipa::path(put, path="/api/problems/languages/{id}", tag="problems", params(("id" = Uuid, Path)), request_body=LanguageInput, responses((status=200, description="Successful response", body=Language)))]
async fn update_language(
    State(app): State<App>,
    Path(id): Path<Uuid>,
    ctx: Option<Extension<AuthContext>>,
    Json(l): Json<LanguageInput>,
) -> Result<Json<Language>, ApiError> {
    require_staff(ctx)?;
    Ok(Json(save_language(&app.pool, id, l).await?))
}

async fn save_language(pool: &PgPool, id: Uuid, l: LanguageInput) -> Result<Language, ApiError> {
    if l.name.trim().is_empty()
        || !l.time_factor.is_finite()
        || l.time_factor <= 0.0
        || l.memory_limit_mib.is_some_and(|n| n <= 0)
        || l.output_limit_mib.is_some_and(|n| n <= 0)
    {
        return Err(ApiError::BadRequest(
            "invalid name or resource limits".into(),
        ));
    }
    match repo::save_language(pool, id, l).await {
        Err(sqlx::Error::RowNotFound) => Err(ApiError::BadRequest(
            "compile_exec_hash must refer to a registered compiler".into(),
        )),
        other => Ok(other?),
    }
}

#[utoipa::path(get, path="/api/problems/executables", tag="problems", responses((status=200, description="Successful response", body=[Executable])))]
async fn executables(
    State(app): State<App>,
    ctx: Option<Extension<AuthContext>>,
) -> Result<Json<Vec<Executable>>, ApiError> {
    require_staff(ctx)?;
    Ok(Json(repo::list_executables(&app.pool).await?))
}

#[derive(Deserialize)]
struct ExecutableQuery {
    name: String,
    #[serde(rename = "type")]
    kind: String,
}

#[utoipa::path(post, path="/api/problems/executables", tag="problems", params(("name" = String, Query), ("type" = String, Query)), request_body(content=Vec<u8>, content_type="application/zip"), responses((status=201, description="Successful response", body=Executable)))]
async fn upload_executable(
    State(app): State<App>,
    ctx: Option<Extension<AuthContext>>,
    Query(q): Query<ExecutableQuery>,
    bytes: Bytes,
) -> Result<(StatusCode, Json<Executable>), ApiError> {
    require_staff(ctx)?;
    if q.name.trim().is_empty()
        || bytes.is_empty()
        || !matches!(
            q.kind.as_str(),
            "compile" | "run" | "output_validator" | "input_validator"
        )
    {
        return Err(ApiError::BadRequest(
            "executable type, name and archive are required".into(),
        ));
    }
    logic::validate_executable_archive(&bytes)?;
    let hash = logic::sha256(&bytes);
    repo::upload(app.store()?, [(logic::blob_key(&hash), bytes)]).await?;
    Ok((
        StatusCode::CREATED,
        Json(repo::insert_executable(&app.pool, q.name, q.kind, hash).await?),
    ))
}

#[utoipa::path(get, path="/api/problems/{id}/samples.zip", tag="problems", params(("id" = Uuid, Path), MaterialScope), responses((status=200, description="Successful response", body=Vec<u8>, content_type="application/zip")))]
async fn sample_zip(
    State(app): State<App>,
    Path(id): Path<Uuid>,
    ctx: Option<Extension<AuthContext>>,
    Query(scope): Query<MaterialScope>,
) -> Result<Response, ApiError> {
    let allowed = scope.may_read_private(&app, ctx, id).await?;
    let materials = public_materials(&app, id, allowed).await?;
    let mut members: Vec<_> = materials.sample_files().cloned().collect();
    for member in &mut members {
        if let Some(name) = member.path.strip_prefix("data/sample/") {
            member.path = name.strip_suffix(".download").unwrap_or(name).to_owned();
        }
    }
    let bytes = download_zip(app.store()?, members).await?;
    Ok(scope.apply_cache_scope(
        (
            [
                (header::CONTENT_TYPE, "application/zip"),
                (
                    header::CONTENT_DISPOSITION,
                    "attachment; filename=samples.zip",
                ),
            ],
            bytes,
        )
            .into_response(),
    ))
}

#[utoipa::path(get, path="/api/problems/{id}/versions/{version}/package.zip", tag="problems", params(("id" = Uuid, Path), ("version" = Uuid, Path)), responses((status=200, description="ICPC package ZIP", body=Vec<u8>, content_type="application/zip")))]
async fn package_zip(
    State(app): State<App>,
    Path((id, version)): Path<(Uuid, Uuid)>,
    ctx: Option<Extension<AuthContext>>,
) -> Result<impl IntoResponse, ApiError> {
    require_staff(ctx)?;
    let record = repo::find_version(&app.pool, id, version).await?;
    let store = app.store()?;
    let manifest = repo::manifest(store.as_ref(), &record.manifest_hash).await?;
    let bytes = download_zip(store, manifest.files).await?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/zip"),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=problem-package.zip",
            ),
        ],
        bytes,
    ))
}

async fn download_zip(
    store: Arc<dyn ObjectStore>,
    members: Vec<Blob>,
) -> Result<Vec<u8>, ApiError> {
    use std::io::{Cursor, Write};
    let mut files = Vec::with_capacity(members.len());
    for member in members {
        let bytes = store
            .get(&object_store::path::Path::from(member.key))
            .await?
            .bytes()
            .await?;
        files.push((member.path, member.executable, bytes));
    }
    Ok(
        tokio::task::spawn_blocking(move || -> Result<Vec<u8>, logic::Error> {
            let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
            for (path, executable, bytes) in files {
                let options = zip::write::SimpleFileOptions::default()
                    .unix_permissions(if executable { 0o755 } else { 0o644 });
                zip.start_file(path, options)?;
                zip.write_all(&bytes)?;
            }
            Ok(zip.finish()?.into_inner())
        })
        .await
        .map_err(|_| ApiError::ParseWorker)??,
    )
}

#[derive(utoipa::OpenApi)]
#[openapi(
    paths(
        list,
        find,
        create,
        update,
        versions,
        version,
        upload_version,
        activate,
        materials,
        material,
        sample_zip,
        package_zip,
        languages,
        create_language,
        update_language,
        executables,
        upload_executable
    ),
    components(schemas(
        Problem,
        ProblemInput,
        Version,
        ImportedVersion,
        VerificationOutcome,
        Activate,
        Blob,
        logic::Testcase,
        Materials,
        Language,
        LanguageInput,
        Executable
    ))
)]
pub struct ProblemsApi;
