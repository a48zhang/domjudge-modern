mod archive_history;
mod bapctools;

use anyhow::Context;
use axum::{
    extract::{Request, State},
    http::{header, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{any, any_service, get},
    Json, Router,
};
use serde::Serialize;
use std::{env, net::SocketAddr, path::PathBuf};
use tower_http::services::{ServeDir, ServeFile};
use utoipa::OpenApi;

#[derive(Serialize, utoipa::ToSchema)]
struct Capabilities {
    cds: bool,
    printing: bool,
    registration: bool,
}
#[utoipa::path(get, path="/api/capabilities", responses((status=200, body=Capabilities)))]
async fn capabilities(
    State(identity): State<identity::Identity>,
) -> Result<Json<Capabilities>, identity::IdentityError> {
    Ok(Json(Capabilities {
        cds: env::var("DOMJUDGE_CDS_ENABLED").is_ok_and(|v| v == "1"),
        printing: env::var("DOMJUDGE_PRINT_ENABLED").is_ok_and(|v| v == "1"),
        registration: identity.registration_enabled().await?,
    }))
}
async fn cache_static_asset(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    if response.status() == StatusCode::OK {
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("public, max-age=60"),
        );
    }
    response
}
async fn health() -> impl IntoResponse {
    axum::http::StatusCode::NO_CONTENT
}

#[derive(OpenApi)]
#[openapi(
    info(title = "DOMjudge Control Plane"),
    paths(capabilities),
    components(schemas(Capabilities))
)]
struct PlatformApi;

fn openapi() -> utoipa::openapi::OpenApi {
    let mut doc = PlatformApi::openapi();
    doc.merge(identity::openapi());
    doc.merge(domjudge_problems::api::ProblemsApi::openapi());
    doc.merge(contest::openapi());
    doc.merge(domjudge_judging::openapi());
    for (path, item) in &mut doc.paths.paths {
        for (method, operation) in [
            ("get", &mut item.get),
            ("put", &mut item.put),
            ("post", &mut item.post),
            ("delete", &mut item.delete),
            ("patch", &mut item.patch),
            ("options", &mut item.options),
            ("head", &mut item.head),
            ("trace", &mut item.trace),
        ] {
            if let Some(operation) = operation {
                operation.operation_id = Some(format!("{method}:{path}"));
            }
        }
    }
    doc
}
async fn api_description() -> Json<utoipa::openapi::OpenApi> {
    Json(openapi())
}

fn bind_address() -> anyhow::Result<SocketAddr> {
    if let Ok(addr) = env::var("DOMJUDGE_BIND") {
        return addr.parse().context("invalid DOMJUDGE_BIND");
    }
    let port = env::var("FC_CUSTOM_LISTEN_PORT").unwrap_or_else(|_| "9000".into());
    Ok(SocketAddr::from((
        [0, 0, 0, 0],
        port.parse().context("invalid FC_CUSTOM_LISTEN_PORT")?,
    )))
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    let command = env::args().nth(1);
    if command.as_deref() == Some("openapi") {
        println!("{}", openapi().to_pretty_json()?);
        return Ok(());
    }
    let db = env::var("DATABASE_URL").context("DATABASE_URL is required")?;
    let limit = env::var("DOMJUDGE_DB_POOL")
        .unwrap_or_else(|_| "4".into())
        .parse()
        .context("invalid DOMJUDGE_DB_POOL")?;
    let pool = domjudge_shared::connect(&db, limit).await?;
    if command.as_deref() == Some("migrate") {
        domjudge_shared::MIGRATOR.run(&pool).await?;
        return Ok(());
    }
    if matches!(
        command.as_deref(),
        Some("cas-inventory" | "cas-sweep-offline")
    ) {
        use sqlx::types::chrono::{DateTime, Utc};
        let mode = command.as_deref().unwrap();
        let form = "usage: domjudge-server cas-inventory RFC3339_OLDER_THAN | cas-sweep-offline RFC3339_OLDER_THAN --writers-stopped";
        let mut args = env::args().skip(2);
        let cutoff = args.next().context(form)?;
        let cutoff = DateTime::parse_from_rfc3339(&cutoff)?.with_timezone(&Utc);
        let sweep = mode == "cas-sweep-offline";
        if sweep {
            anyhow::ensure!(
                args.next().as_deref() == Some("--writers-stopped"),
                "{form}"
            );
        }
        let store = domjudge_problems::api::object_store_from_env()?;
        let mut conn = pool.acquire().await?;
        if sweep {
            let report =
                domjudge_shared::cas_sweep::sweep_quiesced(&mut conn, store.as_ref(), cutoff)
                    .await?;
            println!(
                "{}",
                serde_json::json!({
                    "deleted_objects": report.deleted_objects,
                    "deleted_bytes": report.deleted_bytes,
                })
            );
            return Ok(());
        }
        let inventory =
            domjudge_shared::cas_inventory::inventory(&mut conn, store.as_ref(), cutoff).await?;
        println!(
            "{}",
            serde_json::json!({
                "marked_digests": inventory.marked_digests,
                "candidate_bytes": inventory.candidate_bytes,
                "candidates": inventory.candidates.into_iter().map(|entry| serde_json::json!({
                    "key": entry.location.as_ref(),
                    "size": entry.size,
                    "last_modified": entry.last_modified,
                })).collect::<Vec<_>>(),
            })
        );
        return Ok(());
    }
    let secret = env::var("DOMJUDGE_JWT_SECRET").context("DOMJUDGE_JWT_SECRET is required")?;
    let identity = identity::Identity::new(pool.clone(), secret.as_bytes())
        .map_err(|e| anyhow::anyhow!("could not configure identity: {e:?}"))?;
    if command.as_deref() == Some("bootstrap-admin") {
        use std::io::Read;
        let username = env::args()
            .nth(2)
            .context("usage: domjudge-server bootstrap-admin USERNAME < password-file")?;
        let mut password = String::new();
        std::io::stdin().read_to_string(&mut password)?;
        let password = password.trim_end_matches(['\r', '\n']).to_owned();
        let user = identity
            .bootstrap_admin(username, password)
            .await
            .map_err(|e| anyhow::anyhow!("could not bootstrap admin: {e:?}"))?;
        anyhow::ensure!(user.is_some(), "administrator already provisioned");
        return Ok(());
    }
    let (judging, archive_reader) = domjudge_judging::router_and_archive_reader(pool.clone());
    let history_writer = contest::archive_history::Writer(std::sync::Arc::new(
        archive_history::HistoryWriter::new(archive_reader.clone()),
    ));
    let mut contests = contest::router(pool.clone())
        .layer(axum::Extension(identity.clone()))
        .layer(axum::Extension(history_writer));
    if let Some(reader) = archive_reader {
        let sources = contest::ArchiveSources::new(move |id, submissions, budget| {
            let reader = reader.clone();
            async move {
                use contest::SourceReadError as Dest;
                use domjudge_judging::ArchiveSourceError as Src;
                reader
                    .read(id, &submissions, budget)
                    .await
                    .map_err(|e| match e {
                        Src::Missing => Dest::Missing,
                        Src::TooLarge => Dest::TooLarge,
                        Src::Unavailable => Dest::Unavailable,
                    })
            }
        });
        contests = contests.layer(axum::Extension(sources));
    }
    if let Ok(base) = env::var("DOMJUDGE_SHADOW_CCS_BASE") {
        let credentials = match (
            env::var("DOMJUDGE_SHADOW_CCS_USERNAME").ok(),
            env::var("DOMJUDGE_SHADOW_CCS_PASSWORD").ok(),
        ) {
            (Some(user), Some(password)) => Some((user, password)),
            (None, None) => None,
            _ => anyhow::bail!(
                "set both DOMJUDGE_SHADOW_CCS_USERNAME and DOMJUDGE_SHADOW_CCS_PASSWORD"
            ),
        };
        let upstream = contest::ShadowUpstream::new(&base, credentials)
            .map_err(|message| anyhow::anyhow!("{message}"))?;
        contests = contests.layer(axum::Extension(upstream));
    }
    let packages =
        domjudge_problems::api::PackageImports::new(pool.clone(), |request| async move {
            domjudge_judging::schedule_reference_submissions(
                &request.pool,
                request.store.as_ref(),
                request.actor,
                request.problem,
                request.version,
                &request.manifest,
            )
            .await
        });
    let mut app = Router::new()
        .route("/api/capabilities", get(capabilities))
        .route("/api/openapi.json", get(api_description))
        .with_state(identity.clone())
        .merge(identity.router())
        .merge(packages.router())
        .merge(bapctools::router(pool.clone(), packages))
        .merge(contests)
        .merge(judging)
        .layer(middleware::from_fn_with_state(
            identity,
            identity::authenticate,
        ))
        .route("/healthz", get(health));
    if let Some(web_dir) = env::var_os("DOMJUDGE_WEB_DIR") {
        let web_dir = PathBuf::from(web_dir);
        let entry = web_dir.join("index.html");
        anyhow::ensure!(
            entry.is_file(),
            "DOMJUDGE_WEB_DIR must contain a Vite index.html"
        );
        app = app
            .route("/api", any(|| async { StatusCode::NOT_FOUND }))
            .route("/api/{*unmatched}", any(|| async { StatusCode::NOT_FOUND }))
            .nest_service(
                "/assets",
                any_service(ServeDir::new(web_dir.join("assets")))
                    .layer(middleware::from_fn(cache_static_asset)),
            )
            .fallback_service(ServeDir::new(web_dir).fallback(ServeFile::new(entry)));
    }

    let listener = tokio::net::TcpListener::bind(bind_address()?).await?;
    tracing::info!(address = %listener.local_addr()?, "DOMjudge control plane listening");
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await?;
    Ok(())
}
