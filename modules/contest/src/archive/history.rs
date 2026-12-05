//! Decode canonical CCS history and embedded source bytes without resolving local IDs.
use super::{decode_shadow_archive, INVALID};
use crate::Error;
use axum::http::StatusCode;
use chrono::{DateTime, Utc};
use serde::{de::DeserializeOwned, Deserialize};
use serde_json::{Number, Value};
use std::collections::BTreeMap;
use std::{future::Future, pin::Pin, sync::Arc};
use uuid::Uuid;

/// All map keys and cross-object references are original, contest-scoped CCS IDs.
#[derive(Debug, Default)]
pub struct History {
    pub submissions: BTreeMap<String, Entry<Submission>>,
    pub judgements: BTreeMap<String, Entry<Judgement>>,
    pub runs: BTreeMap<String, Entry<Run>>,
    pub clarifications: BTreeMap<String, Entry<Clarification>>,
    /// The effective source judgement ID (including a pending effective judgement) per submission.
    pub effective: BTreeMap<String, String>,
    /// Original language metadata for deterministic mapping into the local catalog.
    pub languages: BTreeMap<String, Entry<Language>>,
}

/// Keep the canonical object alongside its typed projection for history readback.
#[derive(Debug)]
pub struct Entry<T> {
    pub value: T,
    pub source: Value,
}

impl<T> std::ops::Deref for Entry<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.value
    }
}

#[derive(Debug, Deserialize)]
pub struct Language {
    pub name: String,
}

#[derive(Debug, Deserialize)]
pub struct Submission {
    pub team_id: String,
    pub problem_id: String,
    pub language_id: String,
    pub time: DateTime<Utc>,
    pub contest_time: Option<String>,
    pub entry_point: Option<String>,
    /// Missing or null means no source attachment advertised; [] advertises no files.
    pub files: Option<Vec<SourceRef>>,
}

#[derive(Debug, Deserialize)]
pub struct SourceRef {
    /// The producer's literal href; this may be a relative ZIP member or absolute URL.
    pub href: Option<String>,
    /// Optional original filename hint for a locally packaged source ZIP.
    pub filename: Option<String>,
    pub mime: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct Judgement {
    pub submission_id: String,
    /// Missing or null type means a pending judgement; never inferred from run results.
    pub judgement_type_id: Option<String>,
    pub start_time: DateTime<Utc>,
    pub start_contest_time: Option<String>,
    pub end_time: Option<DateTime<Utc>>,
    pub end_contest_time: Option<String>,
    pub score: Option<Number>,
    /// Optional DOMjudge extension. Canonical strict feed does not carry it.
    pub valid: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct Run {
    pub judgement_id: String,
    pub ordinal: u32,
    pub judgement_type_id: String,
    pub time: DateTime<Utc>,
    pub contest_time: Option<String>,
    /// CCS seconds kept as a JSON number rather than rounded to internal milliseconds.
    pub run_time: Number,
}

#[derive(Debug, Deserialize)]
pub struct Clarification {
    pub from_team_id: Option<String>,
    pub to_team_id: Option<String>,
    pub reply_to_id: Option<String>,
    pub problem_id: Option<String>,
    pub text: String,
    pub time: DateTime<Utc>,
    pub contest_time: Option<String>,
}

#[derive(Deserialize)]
struct Frame<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    id: Option<String>,
    data: Option<Value>,
}

#[derive(Debug)]
pub struct Package {
    pub source_contest_id: String,
    pub history: History,
    pub embedded: BTreeMap<String, Vec<(String, Vec<u8>)>>,
}

pub type WriteError = (StatusCode, &'static str);
pub type StageFuture<'a> = Pin<Box<dyn Future<Output = Result<Value, WriteError>> + Send + 'a>>;

pub trait Sink: Send + Sync {
    fn stage_sources<'a>(&'a self, source: BTreeMap<String, SourceFiles>) -> StageFuture<'a>;

    fn source_files<'a>(
        &'a self,
        contest_id: Uuid,
        source_contest_id: &'a str,
        external_submission_id: &'a str,
        budget: usize,
    ) -> SourceReadFuture<'a>;

    fn source_bundles<'a>(
        &'a self,
        contest_id: Uuid,
        source_contest_id: &'a str,
        external_submission_ids: &'a [String],
        budget: usize,
    ) -> BundleReadFuture<'a>;
}

pub type SourceFiles = Vec<(String, Vec<u8>)>;
pub type SourceBundles = Vec<(String, SourceFiles)>;
pub type BundleReadFuture<'a> =
    Pin<Box<dyn Future<Output = Result<SourceBundles, WriteError>> + Send + 'a>>;
pub type SourceReadFuture<'a> =
    Pin<Box<dyn Future<Output = Result<SourceFiles, WriteError>> + Send + 'a>>;

#[derive(Clone)]
pub struct Writer(pub Arc<dyn Sink>);

fn source_objects<T>(entries: &BTreeMap<String, Entry<T>>) -> BTreeMap<&str, &Value> {
    entries
        .iter()
        .map(|(id, entry)| (id.as_str(), &entry.source))
        .collect()
}

impl History {
    pub(super) fn write_batch(&self, staged_files: Value) -> Value {
        serde_json::json!({
            "languages": source_objects(&self.languages),
            "submissions": source_objects(&self.submissions),
            "judgements": source_objects(&self.judgements),
            "runs": source_objects(&self.runs),
            "clarifications": source_objects(&self.clarifications),
            "effective":self.effective,
            "files":staged_files,
        })
    }
}

/// Decode once at the archive boundary. No filesystem or remote read is performed.
pub fn decode(bytes: &[u8]) -> Result<Package, (StatusCode, &'static str)> {
    let archive = decode_shadow_archive(bytes).map_err(|Error(status, code)| (status, code))?;
    let history = decode_feed(&archive.event_feed).map_err(|Error(status, code)| (status, code))?;
    let embedded = super::history_sources::extract(bytes, &history)
        .map_err(|Error(status, code)| (status, code))?;
    Ok(Package {
        source_contest_id: archive.source_contest_id,
        history,
        embedded,
    })
}

fn update<T: DeserializeOwned>(
    items: &mut BTreeMap<String, Entry<T>>,
    frame: Frame<'_>,
) -> Result<(), Error> {
    let id = frame.id.ok_or(INVALID)?;
    match frame.data {
        // Canonical CCS upserts replace the object in full; null is a deletion.
        Some(raw) => {
            let value = T::deserialize(&raw).map_err(|_| INVALID)?;
            items.insert(id, Entry { value, source: raw });
        }
        None => {
            items.remove(&id);
        }
    }
    Ok(())
}

pub(crate) fn decode_feed(feed: &str) -> Result<History, Error> {
    let mut history = History::default();
    for line in feed.lines().filter(|line| !line.trim().is_empty()) {
        let frame: Frame<'_> = serde_json::from_str(line).map_err(|_| INVALID)?;
        match frame.kind {
            "languages" => update(&mut history.languages, frame)?,
            "submissions" => update(&mut history.submissions, frame)?,
            "judgements" => update(&mut history.judgements, frame)?,
            "runs" => update(&mut history.runs, frame)?,
            "clarifications" => update(&mut history.clarifications, frame)?,
            _ => {}
        }
    }
    // Explicit validity, if supplied, takes precedence over the native start-time rule.
    // Equal times have no native tie contract; original IDs make that case deterministic.
    let mut latest = BTreeMap::<&str, (bool, DateTime<Utc>, &str)>::new();
    for (id, judgement) in &history.judgements {
        if judgement.valid == Some(false) {
            continue;
        }
        let candidate = (
            judgement.valid == Some(true),
            judgement.start_time,
            id.as_str(),
        );
        let chosen = latest.entry(&judgement.submission_id).or_insert(candidate);
        *chosen = (*chosen).max(candidate);
    }
    history.effective = latest
        .into_iter()
        .map(|(submission, (_, _, judgement))| (submission.to_owned(), judgement.to_owned()))
        .collect();
    Ok(history)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::{Cursor, Write};

    #[test]
    fn decodes_portable_zip_and_keeps_latest_objects_and_source_refs() {
        let time = "2026-12-01T14:01:03.123Z";
        let submission = "src:301";
        let opaque_team = "019ac512-2360-7890-83b0-01a448c3aab3";
        let data = json!({
            "id":submission, "team_id":opaque_team, "problem_id":"problem/a",
            "language_id":"cpp:17", "time":time, "contest_time":"0:01:03.123",
            "entry_point":null, "source_extension":{"note":"portable"},
            "files":[{"href":"https://archive.invalid/submissions/src:301/submission.zip",
                      "filename":"submission.zip"},{"href":"local/tree/submission.zip"}]
        });
        let mut before = data.clone();
        before["entry_point"] = json!("superseded");
        let feed = [
            json!({"type":"contest","id":null,"data":{"id":"old-cup"}}),
            json!({"type":"submissions","id":submission,"data":before}),
            json!({"type":"submissions","id":submission,"data":data}),
            json!({"type":"clarifications","id":"Q:1","data":{"text":"Question","from_team_id":opaque_team,"problem_id":"problem/a","time":time}}),
            json!({"type":"clarifications","id":"A:1","data":{"text":"","to_team_id":opaque_team,"reply_to_id":"Q:1","time":time}}),
            json!({"type":"clarifications","id":"removed","data":{"text":"gone","time":time}}),
            json!({"type":"clarifications","id":"removed","data":null}),
        ]
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n\n");
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, body) in [
            ("api.json", r#"{"version":"2022-07"}"#),
            ("contest.json", r#"{"id":"old-cup"}"#),
            ("event-feed.ndjson", &feed),
        ] {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(body.as_bytes()).unwrap();
        }
        let package = decode(&zip.finish().unwrap().into_inner()).unwrap();
        assert_eq!(package.source_contest_id, "old-cup");
        let result = package.history;
        let entry = &result.submissions[submission];
        assert_eq!(entry.team_id, opaque_team);
        assert_eq!(entry.problem_id, "problem/a");
        assert_eq!(entry.language_id, "cpp:17");
        assert_eq!(entry.source["source_extension"]["note"], "portable");
        assert!(entry.entry_point.is_none());
        let files = entry.files.as_ref().unwrap();
        assert_eq!(
            files[0].href.as_deref(),
            Some("https://archive.invalid/submissions/src:301/submission.zip")
        );
        assert_eq!(files[0].filename.as_deref(), Some("submission.zip"));
        assert_eq!(files[1].href.as_deref(), Some("local/tree/submission.zip"));
        assert_eq!(result.clarifications["A:1"].text, "");
        assert_eq!(
            result.clarifications["A:1"].reply_to_id.as_deref(),
            Some("Q:1")
        );
        assert_eq!(
            result.clarifications["A:1"].to_team_id.as_deref(),
            Some(opaque_team)
        );
        assert!(!result.clarifications.contains_key("removed"));
    }

    #[test]
    fn effective_uses_start_time_and_explicit_validity_not_run_verdict() {
        let feed = r#"
{"type":"judgements","id":"j:2","data":{"submission_id":"s:1","judgement_type_id":"WA","start_time":"2026-12-01T14:15:00.123Z","end_time":"2026-12-01T14:15:01.123Z"}}
{"type":"runs","id":"run:a","data":{"judgement_id":"j:2","ordinal":7,"judgement_type_id":"AC","time":"2026-12-01T14:15:00.456Z","contest_time":"0:15:00.456","run_time":0.000042}}
{"type":"judgements","id":"j:1","data":{"submission_id":"s:1","judgement_type_id":"AC","start_time":"2026-12-01T14:12:00Z"}}
{"type":"judgements","id":"new-pending","data":{"submission_id":"s:2","start_time":"2026-12-01T14:16:00Z"}}
{"type":"judgements","id":"old-valid","data":{"submission_id":"s:2","judgement_type_id":"AC","start_time":"2026-12-01T14:14:00Z","valid":true}}
{"type":"judgements","id":"discarded","data":{"submission_id":"s:1","judgement_type_id":"AC","start_time":"2026-12-01T15:00:00Z","valid":false}}
{"type":"judgements","id":"pending","data":{"submission_id":"s:3","judgement_type_id":null,"start_time":"2026-12-01T14:15:00Z"}}
"#;
        let result = decode_feed(feed).unwrap();
        assert_eq!(result.effective["s:1"], "j:2");
        assert_eq!(result.effective["s:2"], "old-valid");
        assert_eq!(result.effective["s:3"], "pending");
        assert!(result.judgements["pending"].judgement_type_id.is_none());
        let effective = &result.judgements[&result.effective["s:1"]];
        assert_eq!(effective.judgement_type_id.as_deref(), Some("WA"));
        assert_eq!(effective.start_time.timestamp_subsec_millis(), 123);
        let run = &result.runs["run:a"];
        assert_eq!(run.ordinal, 7);
        assert_eq!(run.judgement_id, "j:2");
        assert_eq!(run.judgement_type_id, "AC");
        assert_eq!(run.contest_time.as_deref(), Some("0:15:00.456"));
        assert_eq!(run.run_time, json!(0.000042).as_number().unwrap().clone());
    }
}
