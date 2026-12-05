//! Opt-in CAS acceptance using the deployed control and runner routes.
//! Writes only a unique synthetic object to the provided test bucket.
use anyhow::{ensure, Context, Result};
use axum::body::Bytes;
use std::env;
use uuid::Uuid;

const RUNNER_DIGEST: &str = "DJ_OSS_PROBE_RUNNER_DIGEST";

#[tokio::test]
#[ignore = "requires an isolated test bucket and credentials"]
async fn oss_cas() -> Result<()> {
    if let Ok(digest) = env::var(RUNNER_DIGEST) {
        let cache = env::temp_dir().join(format!("domjudge-oss-probe-{}", Uuid::now_v7()));
        let runner = domjudge_runner::Blobs::from_env(cache, 0)?;
        // A fresh read uses the configured route and verifies SHA-256 before caching.
        runner.get(&digest).await?;
        println!("Runner GET verified SHA-256 {digest}");
        return Ok(());
    }

    ensure!(
        env::var("DOJ_S3_PROVIDER").as_deref() == Ok("oss"),
        "set DOJ_S3_PROVIDER=oss to test the deployed write mode"
    );
    let pool = sqlx::postgres::PgPoolOptions::new()
        .connect_lazy("postgres://localhost/domjudge_oss_probe")?;
    let (_, reader) = domjudge_judging::router_and_archive_reader(pool);
    let reader = reader.context("configure the control-plane object store")?;
    let store = domjudge_problems::api::object_store_from_env()?;
    let body = Bytes::from(format!("// DOMjudge OSS acceptance {}\n", Uuid::now_v7()));
    let source = reader
        .stage_history_source("probe.cpp".into(), body.clone())
        .await?;
    let source = serde_json::to_value(source)?;
    let digest = source["sha256"]
        .as_str()
        .context("control-plane CAS digest")?;
    reader
        .stage_history_source("probe.cpp".into(), body.clone())
        .await?;
    let key = format!("blobs/sha256/{digest}");
    let metadata = store.head(&key.as_str().into()).await?;
    ensure!(metadata.size == body.len() as u64, "unexpected object size");

    println!("Control-plane PUT twice and HEAD; DJ_OSS_PROBE_RUNNER_DIGEST={digest}");
    Ok(())
}
