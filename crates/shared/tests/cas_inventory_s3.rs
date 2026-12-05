use anyhow::Result;
use domjudge_shared::{
    cas_inventory::{inventory, PREFIX},
    cas_sweep::{sweep_quiesced, Sweep},
    MIGRATOR,
};
use futures::TryStreamExt;
use object_store::{aws::AmazonS3Builder, path::Path, ObjectStore};
use sqlx::{types::chrono::Utc, Connection, PgConnection};
use std::{env, time::Duration};

const CHILD: &str = "084c799cd551dd1d8d5c5f9a5d593b2e931f5e36122ee5c793c1d08a19839cc0";
const HISTORICAL: &str = "826e0071ca6bac2f35109c43b3f87a6732bf574bade49fe63274378bbd781628";
const ORPHAN: &str = "2b2d2fa0c84d999ef6544e65d0488c82b9c11c4a08b7bf2925d130b366a3795b";
const FRESH: &str = "02db0d2659c9d48bc15f81a388594fc0e3cf4c780fdc27ea21e0671afc37de19";
const MANIFEST: &str = "ba85d63fa996c75d5b138a9dfd333e4a4e5241fdb5287a19dc96f3e2e2ba5d01";
const MANIFEST_BYTES: &str = r#"{"name":"Inventory fixture","version":null,"scoring":false,"validation_mode":"default","validator_flags":[],"limits":{},"legacy":{},"groups":{},"testcases":[],"statements":[],"attachments":[],"includes":[],"submissions":{},"reference_submissions":[],"output_validators":[],"input_validators":[],"files":[{"path":"data/secret/1.in","key":"blobs/sha256/084c799cd551dd1d8d5c5f9a5d593b2e931f5e36122ee5c793c1d08a19839cc0","sha256":"084c799cd551dd1d8d5c5f9a5d593b2e931f5e36122ee5c793c1d08a19839cc0","size":3,"executable":false}]}"#;

fn key(hash: &str) -> Path {
    Path::from(format!("{PREFIX}{hash}"))
}

// Fixture objects are written into a dedicated disposable local bucket by this test.
#[tokio::test]
#[ignore = "writes and removes synthetic data in a disposable local RustFS fixture"]
async fn inventory_and_offline_sweep_touch_only_the_old_orphan() -> Result<()> {
    let endpoint = env::var("CAS_TEST_S3_ENDPOINT")?;
    let bucket = env::var("CAS_TEST_S3_BUCKET")?;
    anyhow::ensure!(
        endpoint
            .strip_prefix("http://127.0.0.1:")
            .is_some_and(|port| port.parse::<u16>().is_ok())
            && bucket.strip_prefix("cas-sweep-fixture-").is_some_and(
                |suffix| suffix.len() == 16 && suffix.bytes().all(|b| b.is_ascii_hexdigit())
            ),
        "use a randomly named cas-sweep-fixture-<16 hex> bucket on loopback RustFS"
    );
    let mut db = PgConnection::connect(&env::var("CAS_TEST_DATABASE_URL")?).await?;
    MIGRATOR.run(&mut db).await?;
    let store = AmazonS3Builder::from_env()
        .with_region("us-east-1")
        .with_bucket_name(bucket)
        .with_endpoint(endpoint)
        .with_allow_http(true)
        .build()?;
    let outside = Path::from(format!("outside/{ORPHAN}"));
    store.put(&outside, "orphan\n".into()).await?;
    for (hash, contents) in [
        (CHILD, "42\n"),
        (MANIFEST, MANIFEST_BYTES),
        (ORPHAN, "orphan\n"),
        (HISTORICAL, "opaque historical source\n"),
    ] {
        store.put(&key(hash), contents.into()).await?;
    }

    sqlx::query(
        "INSERT INTO problems (id, external_id, name)
         VALUES ('00000000-0000-0000-0000-000000000001', 'cas-inventory', 'Inventory fixture')",
    )
    .execute(&mut db)
    .await?;
    sqlx::query(
        "INSERT INTO problem_versions
         (id, problem_id, manifest_hash, limits, validation_mode, testcases)
         VALUES ('00000000-0000-0000-0000-000000000002', '00000000-0000-0000-0000-000000000001',
                 $1, '{}', 'default', '[]')",
    )
    .bind(MANIFEST)
    .execute(&mut db)
    .await?;

    // This source is reachable only from an imported submission, with no local upload row.
    sqlx::raw_sql(
        "INSERT INTO contests (id,external_id,name) VALUES
           ('00000000-0000-0000-0000-000000000003','cas-history','History fixture');
         INSERT INTO teams (id,contest_id,external_id,name) VALUES
           ('00000000-0000-0000-0000-000000000004','00000000-0000-0000-0000-000000000003','team','History team');
         INSERT INTO contest_problems (contest_id,problem_id,short_name) VALUES
           ('00000000-0000-0000-0000-000000000003','00000000-0000-0000-0000-000000000001','A');
         INSERT INTO languages (id,name,extensions,compile_exec_hash) VALUES
           ('00000000-0000-0000-0000-000000000005','CAS fixture language',ARRAY['txt'],'fixture-compiler');",
    )
    .execute(&mut db)
    .await?;
    sqlx::query(
        "INSERT INTO judging_history_submissions
           (contest_id,source_contest_id,external_id,team_id,problem_id,language_id,submitted_at,files,frame)
         VALUES ('00000000-0000-0000-0000-000000000003','source-round','opaque-s1',
                 '00000000-0000-0000-0000-000000000004','00000000-0000-0000-0000-000000000001',
                 '00000000-0000-0000-0000-000000000005',now(),$1,$2)",
    )
    .bind(serde_json::json!([{"name":"solution.txt","sha256":HISTORICAL}]))
    .bind(serde_json::json!({"type":"submissions","id":"opaque-s1","data":{"id":"opaque-s1"}}))
    .execute(&mut db)
    .await?;

    let cutoff = store.head(&key(ORPHAN)).await?.last_modified + Duration::from_secs(1);
    if let Ok(wait) = (cutoff - Utc::now()).to_std() {
        tokio::time::sleep(wait).await;
    }
    store.put(&key(FRESH), "fresh\n".into()).await?;

    let report = inventory(&mut db, &store, cutoff).await?;
    assert_eq!(report.marked_digests, 3);
    assert_eq!(report.candidate_bytes, 7);
    assert_eq!(report.candidates.len(), 1);
    assert_eq!(report.candidates[0].location, key(ORPHAN));
    assert_eq!(
        sweep_quiesced(&mut db, &store, cutoff).await?,
        Sweep {
            deleted_objects: 1,
            deleted_bytes: 7
        }
    );
    let kept: std::collections::BTreeSet<_> = store
        .list(None)
        .map_ok(|object| object.location)
        .try_collect()
        .await?;
    assert_eq!(
        kept,
        [
            key(CHILD),
            key(MANIFEST),
            key(FRESH),
            key(HISTORICAL),
            outside
        ]
        .into()
    );
    Ok(())
}
