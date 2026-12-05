//! Offline CAS reclamation. This module does not start a scheduler or expose an HTTP route.

use crate::cas_inventory::inventory;
use anyhow::{Context, Result};
use object_store::ObjectStore;
use sqlx::{
    types::chrono::{DateTime, Utc},
    PgConnection,
};

#[derive(Debug, PartialEq, Eq)]
pub struct Sweep {
    pub deleted_objects: usize,
    pub deleted_bytes: u64,
}

/// Recompute reachability and delete old unreferenced objects during a writer maintenance window.
///
/// The caller must keep all database/root publishers and CAS writers stopped and drained throughout
/// this operation, including judgehost uploads and result retries. Do not call from a live route
/// or timer without deployment-level enforcement of that window. A previous inventory is never
/// accepted as input. If marking or listing fails, no deletes are attempted; a later delete error
/// can leave some already-reclaimed objects removed.
pub async fn sweep_quiesced(
    db: &mut PgConnection,
    store: &dyn ObjectStore,
    older_than: DateTime<Utc>,
) -> Result<Sweep> {
    let report = inventory(db, store, older_than).await?;
    let mut swept = Sweep {
        deleted_objects: 0,
        deleted_bytes: 0,
    };
    for orphan in report.candidates {
        store
            .delete(&orphan.location)
            .await
            .with_context(|| format!("delete orphan {}", orphan.location))?;
        swept.deleted_objects += 1;
        swept.deleted_bytes += orphan.size;
    }
    Ok(swept)
}
