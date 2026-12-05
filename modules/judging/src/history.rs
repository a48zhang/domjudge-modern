//! Read-only judging history imported from an authorized CCS archive.
//! These records never enter the local admission, scheduler or rejudging paths.

use crate::ArchiveSourceError;
use chrono::{DateTime, Utc};
use object_store::{path::Path, ObjectStore};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::{types::Json, PgConnection, PgPool};
use std::collections::HashMap;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scope {
    pub contest_id: Uuid,
    pub source_contest_id: String,
}

/// A named immutable object in the normal judging source CAS, not a remote URL.
/// The archive import boundary authorizes the source before staging it here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SourceFile {
    name: String,
    sha256: String,
}

pub async fn stage_source(
    store: &dyn ObjectStore,
    oss_compat: bool,
    name: String,
    bytes: axum::body::Bytes,
) -> Result<SourceFile, object_store::Error> {
    let sha256 = hex::encode(Sha256::digest(&bytes));
    crate::submissions::put_source_blob(store, &sha256, bytes, oss_compat).await?;
    Ok(SourceFile { name, sha256 })
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Submission {
    pub external_id: String,
    pub team_id: Uuid,
    pub problem_id: Uuid,
    pub language_id: Uuid,
    pub entry_point: Option<String>,
    pub submitted_at: DateTime<Utc>,
    /// None means the source archive had no retrievable attachment.
    pub files: Option<Vec<SourceFile>>,
    /// The archive selects this judgement; display never infers it from runs or timestamps.
    pub effective_judgement_id: Option<String>,
    pub frame: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, sqlx::FromRow)]
pub struct Judgement {
    pub external_id: String,
    pub submission_id: String,
    pub verdict: Option<String>,
    pub score: Option<f64>,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    pub frame: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, sqlx::FromRow)]
pub struct Run {
    pub external_id: String,
    pub judgement_id: String,
    pub ordinal: i32,
    pub verdict: Option<String>,
    pub run_time: Option<f64>,
    pub finished_at: Option<DateTime<Utc>>,
    pub frame: Value,
}

#[derive(Debug, Default, Clone, PartialEq, Serialize)]
pub struct ImportBatch {
    pub submissions: Vec<Submission>,
    pub judgements: Vec<Judgement>,
    pub runs: Vec<Run>,
}

#[derive(Debug)]
pub enum ImportError {
    UnknownTeamMapping,
    IdentityConflict,
    Database(sqlx::Error),
}

impl From<sqlx::Error> for ImportError {
    fn from(error: sqlx::Error) -> Self {
        Self::Database(error)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub submissions: Vec<Submission>,
    pub judgements: Vec<Judgement>,
    pub runs: Vec<Run>,
    pub effective: Vec<Judgement>,
}

/// Publish this archive batch with one database statement. Equal replays are
/// idempotent; a source identity conflict does not leave a partially added batch.
pub async fn import(
    connection: &mut PgConnection,
    scope: &Scope,
    batch: &ImportBatch,
) -> Result<(), ImportError> {
    let outcome: String = sqlx::query_scalar("SELECT import_judging_archive_history($1,$2,$3)")
        .bind(scope.contest_id)
        .bind(&scope.source_contest_id)
        .bind(Json(batch))
        .fetch_one(connection)
        .await?;
    match outcome.as_str() {
        "ok" => Ok(()),
        "unknown_team_mapping" => Err(ImportError::UnknownTeamMapping),
        "identity_conflict" => Err(ImportError::IdentityConflict),
        other => Err(sqlx::Error::Protocol(format!(
            "unknown judging history import outcome: {other}"
        ))
        .into()),
    }
}

#[derive(Deserialize)]
struct StoredSourceFile {
    name: String,
    sha256: String,
}

impl From<StoredSourceFile> for SourceFile {
    fn from(file: StoredSourceFile) -> Self {
        Self {
            name: file.name,
            sha256: file.sha256,
        }
    }
}

#[derive(sqlx::FromRow)]
struct StoredSubmission {
    external_id: String,
    team_id: Uuid,
    problem_id: Uuid,
    language_id: Uuid,
    entry_point: Option<String>,
    submitted_at: DateTime<Utc>,
    files: Option<Json<Vec<StoredSourceFile>>>,
    effective_judgement_id: Option<String>,
    frame: Value,
}

pub async fn read(pool: &PgPool, scope: &Scope) -> Result<Snapshot, sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *tx)
        .await?;
    let submissions = sqlx::query_as::<_, StoredSubmission>(
        "SELECT external_id,team_id,problem_id,language_id,entry_point,submitted_at,files,effective_judgement_id,frame
         FROM judging_history_submissions WHERE contest_id=$1 AND source_contest_id=$2 ORDER BY external_id",
    ).bind(scope.contest_id).bind(&scope.source_contest_id).fetch_all(&mut *tx).await?
        .into_iter().map(|row| Submission {
            external_id: row.external_id, team_id: row.team_id, problem_id: row.problem_id,
            language_id: row.language_id, entry_point: row.entry_point, submitted_at: row.submitted_at,
            files: row.files.map(|files| files.0.into_iter().map(SourceFile::from).collect()), effective_judgement_id: row.effective_judgement_id,
            frame: row.frame,
        }).collect::<Vec<_>>();
    let judgements = sqlx::query_as::<_, Judgement>(
        "SELECT external_id,submission_id,verdict,score,started_at,finished_at,frame
         FROM judging_history_judgements WHERE contest_id=$1 AND source_contest_id=$2 ORDER BY external_id",
    ).bind(scope.contest_id).bind(&scope.source_contest_id).fetch_all(&mut *tx).await?;
    let runs = sqlx::query_as::<_, Run>(
        "SELECT external_id,judgement_id,ordinal,verdict,run_time,finished_at,frame
         FROM judging_history_runs WHERE contest_id=$1 AND source_contest_id=$2 ORDER BY external_id",
    ).bind(scope.contest_id).bind(&scope.source_contest_id).fetch_all(&mut *tx).await?;
    tx.commit().await?;
    let conclusions = judgements
        .iter()
        .map(|judgement| (judgement.external_id.as_str(), judgement))
        .collect::<HashMap<_, _>>();
    let effective = submissions
        .iter()
        .filter_map(|submission| {
            conclusions
                .get(submission.effective_judgement_id.as_deref()?)
                .copied()
                .cloned()
        })
        .collect();
    Ok(Snapshot {
        submissions,
        judgements,
        runs,
        effective,
    })
}

/// Caller authorizes source access; this enforces both archive and submission scope.
pub async fn read_sources(
    pool: &PgPool,
    storage: &dyn ObjectStore,
    scope: &Scope,
    id: &str,
    byte_budget: usize,
) -> Result<Vec<(String, Vec<u8>)>, ArchiveSourceError> {
    use ArchiveSourceError::{Missing, Unavailable};
    let files = sqlx::query_scalar::<_, Option<Json<Vec<StoredSourceFile>>>>(
        "SELECT files FROM judging_history_submissions WHERE contest_id=$1 AND source_contest_id=$2 AND external_id=$3",
    ).bind(scope.contest_id).bind(&scope.source_contest_id).bind(id).fetch_optional(pool).await
        .map_err(|_| Unavailable)?.flatten().ok_or(Missing)?;
    let mut remaining = byte_budget;
    read_files(storage, files.0, &mut remaining).await
}

pub type HistorySourceBundles = Vec<(String, Vec<(String, Vec<u8>)>)>;

/// Resolve the complete requested ID batch in one scoped query. A known submission
/// without an attachment is omitted; an unknown submission invalidates the batch.
pub async fn read_all_sources(
    pool: &PgPool,
    storage: &dyn ObjectStore,
    scope: &Scope,
    ids: &[String],
    byte_budget: usize,
) -> Result<HistorySourceBundles, ArchiveSourceError> {
    use ArchiveSourceError::{Missing, Unavailable};
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = sqlx::query_as::<_, (String, Option<Json<Vec<StoredSourceFile>>>)>(
        "SELECT s.external_id, s.files
         FROM unnest($3::text[]) WITH ORDINALITY requested(id, ordinal)
         JOIN judging_history_submissions s ON s.external_id=requested.id
         WHERE s.contest_id=$1 AND s.source_contest_id=$2
         ORDER BY requested.ordinal",
    )
    .bind(scope.contest_id)
    .bind(&scope.source_contest_id)
    .bind(ids)
    .fetch_all(pool)
    .await
    .map_err(|_| Unavailable)?;
    if rows.len() != ids.len() {
        return Err(Missing);
    }
    let mut remaining = byte_budget;
    let mut bundles = Vec::new();
    for (id, files) in rows {
        if let Some(Json(files)) = files {
            bundles.push((id, read_files(storage, files, &mut remaining).await?));
        }
    }
    Ok(bundles)
}

async fn read_files(
    storage: &dyn ObjectStore,
    files: Vec<StoredSourceFile>,
    remaining: &mut usize,
) -> Result<Vec<(String, Vec<u8>)>, ArchiveSourceError> {
    use ArchiveSourceError::{TooLarge, Unavailable};
    let mut source = Vec::with_capacity(files.len());
    for file in files {
        let object = storage
            .get(&Path::from(format!("blobs/sha256/{}", file.sha256)))
            .await
            .map_err(|_| Unavailable)?;
        if object.meta.size > *remaining as u64 {
            return Err(TooLarge);
        }
        let bytes = object.bytes().await.map_err(|_| Unavailable)?;
        *remaining = remaining.checked_sub(bytes.len()).ok_or(TooLarge)?;
        source.push((file.name, bytes.to_vec()));
    }
    Ok(source)
}
