//! Judging-owned source reader for the staff contest archive composer.

use object_store::{path::Path, ObjectStore};
use serde::Deserialize;
use sqlx::{types::Json, PgPool};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveSourceError {
    /// A requested submission is absent from the contest submission scope.
    Missing,
    /// Aggregate uncompressed source exceeds the caller's remaining budget.
    TooLarge,
    /// PostgreSQL, the stored manifest, or a referenced CAS object is unavailable.
    Unavailable,
}

pub type ArchiveSources = Vec<(Uuid, Vec<(String, Vec<u8>)>)>;

#[derive(Deserialize)]
struct File {
    name: String,
    sha256: String,
}

/// Read the complete requested contest batch, preserving the input ID order and
/// each submission's admitted file order. The archive boundary authorizes the
/// operation; this reader owns contest scoping and source representation.
pub async fn read_archive_sources(
    pool: &PgPool,
    storage: &dyn ObjectStore,
    contest: Uuid,
    ids: &[Uuid],
    byte_budget: usize,
) -> Result<ArchiveSources, ArchiveSourceError> {
    use ArchiveSourceError::{Missing, TooLarge, Unavailable};

    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = sqlx::query_as::<_, (Uuid, Json<Vec<File>>)>(
        "SELECT s.id, s.files_manifest
         FROM unnest($2::uuid[]) WITH ORDINALITY AS requested(id, ordinal)
         JOIN submissions s ON s.id = requested.id
         WHERE s.contest_id = $1 AND s.scope_type = 'contest'
         ORDER BY requested.ordinal",
    )
    .bind(contest)
    .bind(ids)
    .fetch_all(pool)
    .await
    .map_err(|_| Unavailable)?;
    if rows.len() != ids.len() {
        return Err(Missing);
    }

    let mut remaining = byte_budget;
    let mut submissions = Vec::with_capacity(rows.len());
    for (id, Json(files)) in rows {
        let mut source = Vec::with_capacity(files.len());
        for file in files {
            let object = storage
                .get(&Path::from(format!("blobs/sha256/{}", file.sha256)))
                .await
                .map_err(|_| Unavailable)?;
            if object.meta.size > remaining as u64 {
                return Err(TooLarge);
            }
            let bytes = object.bytes().await.map_err(|_| Unavailable)?;
            remaining = remaining.checked_sub(bytes.len()).ok_or(TooLarge)?;
            source.push((file.name, bytes.to_vec()));
        }
        submissions.push((id, source));
    }
    Ok(submissions)
}
