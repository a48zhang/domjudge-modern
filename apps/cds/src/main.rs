mod record;

use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use cds::{Cds, Source};
use sqlx::postgres::PgPoolOptions;
use tokio::io::AsyncReadExt;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    let max_connections = std::env::var("CDS_DB_POOL")
        .unwrap_or_else(|_| "4".to_owned())
        .parse()
        .context("invalid CDS_DB_POOL")?;
    let pool = PgPoolOptions::new()
        .max_connections(max_connections)
        .connect(&std::env::var("CDS_DATABASE_URL")?)
        .await?;
    // CDS can use a separate database without any judging or identity tables.
    let migrator = standalone_migrator();
    migrator.run(&pool).await?;
    let admin = std::env::var("CDS_ADMIN_TOKEN")?;
    let webhook = std::env::var("CDS_WEBHOOK_TOKEN")?;
    let mut state = Cds::new(pool, &admin, &webhook).map_err(|err| anyhow!("{err:?}"))?;
    let selection = std::env::var("CDS_NATIVE_PRESENTATION_CLASSES")
        .or_else(|_| std::env::var("CDS_NATIVE_PRESENTATION_CLASS"))
        .ok();
    let allowed_classes = selection
        .as_deref()
        .map(|classes| classes.split(',').map(str::trim).collect::<Vec<_>>())
        .unwrap_or_default();
    if let Some(path) = std::env::var_os("CDS_NATIVE_CATALOG_ZIP") {
        let mut bytes = Vec::new();
        tokio::fs::File::open(path)
            .await
            .context("cannot open CDS_NATIVE_CATALOG_ZIP")?
            .take(cds::MAX_NATIVE_CATALOG_ZIP as u64 + 1)
            .read_to_end(&mut bytes)
            .await?;
        state = state
            .with_native_catalog(&bytes, &allowed_classes)
            .map_err(|error| anyhow!("invalid native presentation catalog: {error:?}"))?;
    } else if selection.is_some() {
        anyhow::bail!("Native presentation classes require CDS_NATIVE_CATALOG_ZIP");
    }
    if let Ok(token) = std::env::var("CDS_RESTRICTED_WEBHOOK_TOKEN") {
        state = state
            .with_restricted_webhook(&token)
            .map_err(|e| anyhow!("{e:?}"))?;
    }
    if let Ok(token) = std::env::var("CDS_ANALYST_TOKEN") {
        state = state.with_analyst(&token);
    }
    if let Ok(token) = std::env::var("CDS_PRESENTATION_TOKEN") {
        state = state.with_presentation(&token);
    }
    if let Ok(entries) = std::env::var("CDS_COACH_TOKENS") {
        for pair in entries.split(',').filter(|s| !s.is_empty()) {
            let (team, token) = pair
                .split_once('=')
                .context("CDS_COACH_TOKENS uses contestId/teamId=token pairs")?;
            let (contest, team) = team
                .split_once('/')
                .context("CDS_COACH_TOKENS uses contestId/teamId=token pairs")?;
            state = state.with_coach(contest.to_owned(), team.to_owned(), token);
        }
    }
    let recording_directory = std::env::var_os("CDS_RECORDINGS_DIR").map(std::path::PathBuf::from);
    if let Some(directory) = &recording_directory {
        tokio::fs::create_dir_all(directory).await?;
        state = state.with_reactions();
    }
    let sources = [("PUBLIC", false), ("RESTRICTED", true)]
        .into_iter()
        .filter_map(|(env, restricted)| {
            let addr = std::env::var(format!("CDS_{env}_SOURCE")).ok()?;
            Some(Source {
                contest: std::env::var("CDS_CONTEST_ID").unwrap_or_else(|_| {
                    addr.trim_end_matches('/')
                        .rsplit('/')
                        .next()
                        .unwrap_or_default()
                        .to_owned()
                }),
                upstream_contest_url: addr,
                restricted,
                authorization: std::env::var(format!("CDS_{env}_SOURCE_AUTH")).ok(),
            })
        })
        .collect::<Vec<_>>();
    if std::env::args().any(|arg| arg == "--refresh-once") {
        for source in sources {
            cds::refresh(&state, &source, Duration::from_secs(4))
                .await
                .map_err(|err| anyhow!("{err:?}"))?;
        }
        return Ok(());
    }
    for source in sources {
        let refresh_state = state.clone();
        tokio::spawn(async move {
            loop {
                if let Err(error) =
                    cds::refresh(&refresh_state, &source, Duration::from_secs(4)).await
                {
                    tracing::warn!(contest=%source.contest,?error,"CDS input refresh failed");
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        });
    }
    let mut app = cds::router(state.clone());
    if let Some(directory) = recording_directory {
        app = app.merge(record::router(state.clone(), directory.clone()));
        tokio::spawn(record::watch(state, directory));
    }
    let app = app.route(
        "/healthz",
        axum::routing::get(|| async { axum::http::StatusCode::NO_CONTENT }),
    );
    let addr = std::env::var("CDS_BIND").unwrap_or_else(|_| {
        let port = std::env::var("FC_CUSTOM_LISTEN_PORT").unwrap_or_else(|_| "8081".to_owned());
        format!("0.0.0.0:{port}")
    });
    axum::serve(tokio::net::TcpListener::bind(&addr).await?, app).await?;
    Ok(())
}

pub fn standalone_migrator() -> sqlx::migrate::Migrator {
    use sqlx::migrate::{Migration, MigrationType, Migrator};
    use std::borrow::Cow;
    Migrator {
        migrations: Cow::Owned(vec![
            Migration::new(
                5,
                Cow::Borrowed("cds"),
                MigrationType::Simple,
                Cow::Borrowed(include_str!("../../../migrations/0005_cds.sql")),
                false,
            ),
            Migration::new(
                14,
                Cow::Borrowed("cds native screen preferences"),
                MigrationType::Simple,
                Cow::Borrowed(include_str!(
                    "../../../migrations/0014_cds_native_screen_preferences.sql"
                )),
                false,
            ),
        ]),
        ignore_missing: true,
        ..Migrator::DEFAULT
    }
}
