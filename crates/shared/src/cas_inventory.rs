//! Read-only mark and inventory for the DB-backed CAS namespace.

use anyhow::{Context, Result};
use futures::TryStreamExt;
use object_store::{path::Path, ObjectMeta, ObjectStore};
use sqlx::{
    types::{
        chrono::{DateTime, Utc},
        JsonValue,
    },
    PgConnection,
};
use std::collections::HashSet;

pub const PREFIX: &str = "blobs/sha256/";

const ROOTS: &str = r#"
    SELECT manifest_hash AS value, true AS manifest FROM problem_versions
    UNION SELECT value, false FROM (
        SELECT statement_blob_key AS value FROM problem_versions
        UNION ALL SELECT jsonb_path_query(testcases, '$[*].input.sha256') #>> '{}' FROM problem_versions
        UNION ALL SELECT jsonb_path_query(testcases, '$[*].answer.sha256') #>> '{}' FROM problem_versions
        UNION ALL SELECT archive_blob_key FROM executables
        UNION ALL SELECT sha256 FROM executables
        UNION ALL SELECT compile_exec_hash FROM languages
        UNION ALL SELECT problemset_hash FROM contests
        UNION ALL SELECT sha256 FROM submission_blobs
        UNION ALL SELECT jsonb_path_query(files_manifest, '$[*].sha256') #>> '{}' FROM submissions
        UNION ALL SELECT jsonb_path_query(files, '$[*].sha256') #>> '{}' FROM judging_history_submissions
        UNION ALL SELECT build_artifact_key FROM judgings
        UNION ALL SELECT output_diff_key FROM runs
        UNION ALL SELECT result->>field FROM judge_tasks
            CROSS JOIN (VALUES ('artifact_key'), ('output_diff_key'),
                               ('validator_log_key'), ('interaction_log_key')) keys(field)
    ) refs WHERE value IS NOT NULL
"#;

fn digest(value: &str) -> Option<&str> {
    (value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
    .then_some(value)
}

fn mark_children(marked: &mut HashSet<String>, manifest: &JsonValue) -> Result<()> {
    let files = manifest
        .get("files")
        .and_then(JsonValue::as_array)
        .context("CAS manifest lacks its files array")?;
    for file in files {
        let hash = file
            .get("sha256")
            .and_then(JsonValue::as_str)
            .and_then(digest)
            .context("CAS manifest file lacks its SHA-256 digest")?;
        marked.insert(hash.into());
    }
    Ok(())
}

/// Mark all current durable roots, including files in every historical problem version.
/// Missing or malformed manifests abort the mark because their child references are unknown.
pub async fn mark(db: &mut PgConnection, store: &dyn ObjectStore) -> Result<HashSet<String>> {
    let mut roots = sqlx::query_as::<_, (String, bool)>(ROOTS).fetch(db);
    let mut marked = HashSet::new();
    let mut manifests = HashSet::new();
    while let Some((value, is_manifest)) = roots.try_next().await.context("read CAS DB roots")? {
        if let Some(hash) = digest(value.strip_prefix(PREFIX).unwrap_or(&value)) {
            marked.insert(hash.to_owned());
            if is_manifest {
                manifests.insert(hash.to_owned());
            }
        } else if is_manifest {
            anyhow::bail!("problem version has a non-CAS manifest reference: {value}");
        }
        // Non-manifest roots include built-in compiler aliases, which have no CAS key.
    }
    drop(roots);
    for hash in manifests {
        let key = Path::from(format!("{PREFIX}{hash}"));
        let bytes = async { store.get(&key).await?.bytes().await }
            .await
            .with_context(|| format!("read CAS manifest {hash}"))?;
        let manifest = serde_json::from_slice(&bytes)
            .with_context(|| format!("decode CAS manifest {hash}"))?;
        mark_children(&mut marked, &manifest)
            .with_context(|| format!("mark CAS manifest {hash}"))?;
    }
    Ok(marked)
}

#[derive(Debug)]
pub struct Inventory {
    pub marked_digests: usize,
    pub candidates: Vec<ObjectMeta>,
    pub candidate_bytes: u64,
}

impl Inventory {
    fn new(marked_digests: usize) -> Self {
        Self {
            marked_digests,
            candidates: Vec::new(),
            candidate_bytes: 0,
        }
    }

    fn observe(&mut self, roots: &HashSet<String>, object: ObjectMeta, older_than: DateTime<Utc>) {
        let Some(hash) = object
            .location
            .as_ref()
            .strip_prefix(PREFIX)
            .and_then(digest)
        else {
            return;
        };
        if object.last_modified < older_than && !roots.contains(hash) {
            self.candidate_bytes += object.size;
            self.candidates.push(object);
        }
    }
}

/// Classify an observed listing with an already-built mark. The result is an observation,
/// not authority to delete: an object can gain a durable reference after the mark.
pub fn plan(
    roots: &HashSet<String>,
    objects: impl IntoIterator<Item = ObjectMeta>,
    older_than: DateTime<Utc>,
) -> Inventory {
    let mut report = Inventory::new(roots.len());
    for object in objects {
        report.observe(roots, object, older_than);
    }
    report
}

/// Non-destructive inventory of the canonical prefix against the current DB and store.
pub async fn inventory(
    db: &mut PgConnection,
    store: &dyn ObjectStore,
    older_than: DateTime<Utc>,
) -> Result<Inventory> {
    let roots = mark(db, store).await?;
    let prefix = Path::from(PREFIX);
    let mut objects = store.list(Some(&prefix));
    let mut report = Inventory::new(roots.len());
    while let Some(object) = objects.try_next().await.context("list CAS objects")? {
        report.observe(&roots, object, older_than);
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use sqlx::types::chrono::TimeZone;

    #[test]
    fn marks_children_and_classifies_only_old_unreferenced_canonical_objects() {
        let manifest = "a".repeat(64);
        let child = "b".repeat(64);
        let orphan = "c".repeat(64);
        let fresh = "d".repeat(64);
        let mut marks = HashSet::from([manifest.clone()]);
        mark_children(
            &mut marks,
            &json!({"files": [{"path": "data/secret/1.in", "sha256": child}]}),
        )
        .unwrap();

        let at = |t| Utc.timestamp_opt(t, 0).unwrap();
        let object = |name: String, time| ObjectMeta {
            location: Path::from(name),
            last_modified: at(time),
            size: 16,
            e_tag: None,
            version: None,
        };
        let key = |hash: &str| format!("{PREFIX}{hash}");
        let report = plan(
            &marks,
            [
                object(key(&manifest), 100),
                object(key(&child), 100),
                object(key(&orphan), 100),
                object(key(&fresh), 200),
                object(format!("other/{orphan}"), 100),
                object(format!("{PREFIX}nested/{orphan}"), 100),
            ],
            at(200),
        );
        assert_eq!(report.marked_digests, 2);
        assert_eq!(report.candidate_bytes, 16);
        assert_eq!(report.candidates.len(), 1);
        assert_eq!(report.candidates[0].location.as_ref(), key(&orphan));
        assert!(mark_children(&mut marks, &json!({})).is_err());
    }
}
