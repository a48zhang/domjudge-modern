//! In-process adapter for the DOMjudge 9.0.2 multipart import protocol.
use axum::{
    body::Bytes,
    extract::{DefaultBodyLimit, Multipart, Path, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Extension, Json, Router,
};
use contest::legacy_import;
use domjudge_problems::api::{ApiError, PackageImports};
use identity::{AuthContext, Role};
use serde::Deserialize;
use serde_json::json;
use sqlx::PgPool;
use std::collections::BTreeMap;
use uuid::Uuid;

#[derive(Clone)]
struct StateData {
    pool: PgPool,
    packages: PackageImports,
}

pub fn router(pool: PgPool, packages: PackageImports) -> Router {
    Router::new()
        .route("/api/v4/contests/{cid}/problems/add-data", post(metadata))
        .route("/api/v4/contests/{cid}/problems", post(package))
        .route(
            "/api/v4/contests/{cid}/problemset",
            get(problemset).post(put_problemset).put(put_problemset),
        )
        .layer(DefaultBodyLimit::max(65 * 1024 * 1024))
        .with_state(StateData { pool, packages })
}

fn message(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "message": message }))).into_response()
}

fn require_admin(auth: AuthContext) -> Result<Uuid, Response> {
    let id = auth
        .user_id
        .ok_or_else(|| message(StatusCode::UNAUTHORIZED, "Authentication required"))?;
    if !auth.has(Role::Admin) {
        return Err(message(StatusCode::FORBIDDEN, "Admin role required"));
    }
    Ok(id)
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ProblemName {
    Single(String),
    Localized(BTreeMap<String, String>),
}

impl ProblemName {
    fn name(self) -> String {
        match self {
            Self::Single(s) => s,
            Self::Localized(mut names) => names
                .remove("en")
                .or_else(|| names.into_values().next())
                .unwrap_or_default(),
        }
    }
}

#[derive(Deserialize)]
struct CatalogItem {
    id: String,
    name: ProblemName,
    label: Option<String>,
    rgb: Option<String>,
    time_limit: Option<f64>,
}

async fn metadata(
    State(state): State<StateData>,
    Path(cid): Path<String>,
    Extension(auth): Extension<AuthContext>,
    mut multipart: Multipart,
) -> Result<Json<Vec<Uuid>>, Response> {
    require_admin(auth)?;
    let contest = legacy_import::contest_id(&state.pool, &cid).await?;
    let mut file = None;
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(IntoResponse::into_response)?
    {
        if field.name() == Some("data") {
            file = Some(field.bytes().await.map_err(IntoResponse::into_response)?);
            break;
        }
    }
    let data = file.ok_or_else(|| message(StatusCode::BAD_REQUEST, "Data field is missing"))?;
    let settings: Vec<CatalogItem> = serde_yaml::from_slice(&data)
        .map_err(|_| message(StatusCode::BAD_REQUEST, "Invalid problems.yaml"))?;
    let mut tx = state
        .pool
        .begin()
        .await
        .map_err(|e| ApiError::from(e).into_response())?;
    let mut ids = Vec::with_capacity(settings.len());
    for (ordinal, item) in settings.into_iter().enumerate() {
        let label = item.label.unwrap_or_else(|| item.id.clone());
        let problem =
            PackageImports::catalog_problem(&mut tx, item.id, item.name.name(), item.time_limit)
                .await
                .map_err(IntoResponse::into_response)?;
        legacy_import::link(
            &mut tx,
            contest,
            problem,
            label,
            item.rgb,
            ordinal as i32,
        )
        .await?;
        ids.push(problem);
    }
    tx.commit()
        .await
        .map_err(|e| ApiError::from(e).into_response())?;
    Ok(Json(ids))
}

async fn package(
    State(state): State<StateData>,
    Path(cid): Path<String>,
    Extension(auth): Extension<AuthContext>,
    mut multipart: Multipart,
) -> Result<Json<serde_json::Value>, Response> {
    let actor = require_admin(auth)?;
    let contest = legacy_import::contest_id(&state.pool, &cid).await?;
    let mut target = None;
    let mut archive: Option<(String, Bytes)> = None;
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(IntoResponse::into_response)?
    {
        match field.name() {
            Some("problem") => {
                let id = field.text().await.map_err(IntoResponse::into_response)?;
                target = Some(
                    id.parse()
                        .map_err(|_| message(StatusCode::BAD_REQUEST, "Invalid problem ID"))?,
                );
            }
            Some("zip") => {
                let id = field
                    .file_name()
                    .and_then(|s| s.strip_suffix(".zip"))
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| message(StatusCode::BAD_REQUEST, "ZIP filename is required"))?
                    .to_owned();
                archive = Some((
                    id,
                    field.bytes().await.map_err(IntoResponse::into_response)?,
                ));
            }
            _ => {}
        }
    }
    let (external_id, bytes) =
        archive.ok_or_else(|| message(StatusCode::BAD_REQUEST, "ZIP field is missing"))?;
    if let Some(id) = target {
        legacy_import::require_link(&state.pool, contest, id).await?;
    }
    let id = state
        .packages
        .import_and_activate(target, external_id.clone(), bytes, actor)
        .await
        .map_err(IntoResponse::into_response)?;
    if target.is_none() {
        legacy_import::link_new(&state.pool, contest, id, external_id).await?;
    }
    Ok(Json(json!({"problem_id": id, "messages": []})))
}

async fn put_problemset(
    State(state): State<StateData>,
    Path(cid): Path<String>,
    Extension(auth): Extension<AuthContext>,
    mut multipart: Multipart,
) -> Result<StatusCode, Response> {
    require_admin(auth)?;
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(IntoResponse::into_response)?
    {
        if field.name() != Some("problemset") {
            continue;
        }
        let media_type = match field.content_type() {
            Some("application/pdf") => "application/pdf",
            Some("text/html") => "text/html",
            Some("text/plain") => "text/plain",
            _ => {
                return Err(message(
                    StatusCode::BAD_REQUEST,
                    "Invalid problemset document type",
                ))
            }
        };
        let bytes = field.bytes().await.map_err(IntoResponse::into_response)?;
        let hash = state
            .packages
            .put_blob(bytes)
            .await
            .map_err(IntoResponse::into_response)?;
        legacy_import::save_problemset(&state.pool, &cid, &hash, media_type).await?;
        return Ok(StatusCode::NO_CONTENT);
    }
    Err(message(
        StatusCode::BAD_REQUEST,
        "Please supply a problemset document",
    ))
}

async fn problemset(
    State(state): State<StateData>,
    Path(cid): Path<String>,
    Extension(auth): Extension<AuthContext>,
) -> Result<Response, Response> {
    let staff = [Role::Admin, Role::Jury, Role::ApiReader]
        .into_iter()
        .any(|role| auth.has(role));
    let member = if auth.has(Role::Team) { auth.user_id } else { None };
    let (hash, media_type) = legacy_import::read_problemset(&state.pool, &cid, staff, member).await?;
    let bytes = state
        .packages
        .read_blob(&hash)
        .await
        .map_err(IntoResponse::into_response)?;
    let extension = match media_type.as_str() {
        "application/pdf" => "pdf",
        "text/html" => "html",
        _ => "txt",
    };
    Ok((
        [
            (header::CONTENT_TYPE, media_type),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=problemset.{extension}"),
            ),
        ],
        bytes,
    )
        .into_response())
}
