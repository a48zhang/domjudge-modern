use crate::reference_score::ReferenceRules;
pub use crate::reference_score::{
    CaseExpectation, CaseVerdict, GroupScoreExpectation, MessageExpectation, ScoreRange,
    UnverifiedExpectation, UnverifiedKind,
};
use bytes::Bytes;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{Cursor, Read},
    path::{Component, Path},
};

const MAX_EXPANDED: u64 = 512 * 1024 * 1024;
const MAX_FILES: usize = 20_000;
pub const BLOB_PREFIX: &str = "blobs/sha256/";

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid ZIP: {0}")]
    Zip(#[from] zip::result::ZipError),
    #[error("unreadable member: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid problem YAML: {0}")]
    Yaml(#[from] serde_yaml::Error),
    #[error("invalid problem package: {0}")]
    Invalid(String),
    #[error("unable to encode manifest: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone, Serialize, Deserialize, Eq, PartialEq, utoipa::ToSchema)]
pub struct Blob {
    pub path: String,
    pub key: String,
    pub sha256: String,
    pub size: usize,
    #[serde(default)]
    pub executable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Testcase {
    pub id: String,
    pub sample: bool,
    pub group: String,
    pub input: Blob,
    pub answer: Blob,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub name: String,
    pub version: Option<String>,
    pub scoring: bool,
    pub validation_mode: String,
    pub validator_flags: Vec<String>,
    pub limits: BTreeMap<String, serde_json::Value>,
    pub legacy: BTreeMap<String, String>,
    pub groups: BTreeMap<String, serde_json::Value>,
    pub testcases: Vec<Testcase>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub testcase_options: BTreeMap<String, TestcaseOptions>,
    pub statements: Vec<Blob>,
    pub attachments: Vec<Blob>,
    pub includes: Vec<Blob>,
    pub submissions: BTreeMap<String, Vec<Blob>>,
    #[serde(default)]
    pub reference_submissions: Vec<ReferenceSubmission>,
    pub output_validators: Vec<Blob>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub legacy_compare_archive: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub legacy_run_archive: Option<String>,
    pub input_validators: Vec<Blob>,
    pub files: Vec<Blob>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TestcaseOptions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<TestcaseArgs>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<Blob>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TestcaseArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_validator_args: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReferenceSubmission {
    pub path: String,
    pub files: Vec<Blob>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main_file: Option<String>,
    pub expected_verdicts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_score: Option<ScoreRange>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub testcase_expectations: Vec<CaseExpectation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub group_score_expectations: Vec<GroupScoreExpectation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub message_expectations: Vec<MessageExpectation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unverified_expectations: Vec<UnverifiedExpectation>,
}

pub struct Package {
    pub manifest: Manifest,
    pub manifest_hash: String,
    pub blobs: BTreeMap<String, Bytes>,
}

impl Package {
    pub fn is_testcase_patch(&self) -> bool {
        self.manifest
            .files
            .iter()
            .all(|f| f.path.starts_with("data/"))
    }

    /// DOMjudge tooling may specify the limit in contest problems.yaml while
    /// omitting it from the ZIP. An explicit package limit always wins.
    pub fn with_catalog_time_limit(mut self, seconds: f64) -> Result<Self, Error> {
        if self.manifest.limits.contains_key("time_limit") {
            return Ok(self);
        }
        let number = serde_json::Number::from_f64(seconds)
            .ok_or_else(|| invalid("catalog time limit must be finite"))?;
        self.manifest
            .limits
            .insert("time_limit".into(), serde_json::Value::Number(number));
        self.rehash_manifest()?;
        Ok(self)
    }

    /// The imported problem snapshot pins registry executable bytes without
    /// adding those files to the problem ZIP export inventory.
    pub(crate) fn pin_legacy_compare(
        &mut self,
        archive_hash: String,
        archive: &[u8],
    ) -> Result<(), Error> {
        self.pin_registry_validator(
            registry_files(archive, "special_compare")?,
            "legacy_compare",
        );
        self.manifest.legacy_compare_archive = Some(archive_hash);
        self.rehash_manifest()
    }

    pub(crate) fn needs_legacy_stock_compare(&self) -> bool {
        let m = &self.manifest;
        if m.validation_mode != "default"
            || !matches!(m.version.as_deref(), None | Some("legacy" | "legacy-icpc"))
            || !m.output_validators.is_empty()
        {
            return false;
        }
        let is_float_flag = |flag: &str| {
            matches!(
                flag,
                "float_tolerance" | "float_absolute_tolerance" | "float_relative_tolerance"
            )
        };
        let has_group_flag = |value: &serde_json::Value| {
            value
                .as_str()
                .is_some_and(|s| s.split_whitespace().any(is_float_flag))
                || value
                    .as_array()
                    .is_some_and(|items| items.iter().filter_map(|v| v.as_str()).any(is_float_flag))
        };
        m.validator_flags.iter().any(|s| is_float_flag(s))
            || m.groups.values().any(|v| {
                ["output_validator_args", "output_validator_flags"]
                    .iter()
                    .any(|key| v.get(key).is_some_and(has_group_flag))
            })
            || m.testcase_options
                .values()
                .filter_map(|v| v.config.as_ref())
                .filter_map(|v| v.output_validator_args.as_ref())
                .flatten()
                .any(|s| is_float_flag(s))
    }

    pub(crate) fn pin_legacy_stock_compare(
        &mut self,
        hash: String,
        archive: &[u8],
    ) -> Result<(), Error> {
        let files = registry_files(archive, "legacy stock comparator")?;
        if files.len() != 1 || !files.contains_key("run") {
            return Err(invalid(
                "legacy stock comparator requires the packaged run executable",
            ));
        }
        self.pin_registry_validator(files, "legacy_compare");
        self.manifest.legacy_compare_archive = Some(hash);
        self.manifest.validation_mode = "custom".into();
        self.rehash_manifest()
    }

    pub(crate) fn pin_legacy_run(
        &mut self,
        archive_hash: String,
        archive: &[u8],
    ) -> Result<(), Error> {
        let files = registry_files(archive, "special_run")?;
        let name = self.manifest.legacy["special_run"].as_str();
        if self.manifest.validation_mode == "interactive" {
            if is_stock_run(&files) {
                return Err(invalid(format!(
                    "special_run '{name}' is a batch wrapper, not an interactive validator"
                )));
            }
            self.pin_registry_validator(files, "legacy_run");
        } else if !is_stock_run(&files) {
            return Err(invalid(format!(
                "special_run '{name}' uses an unsupported legacy judgehost run wrapper"
            )));
        }
        // The stock wrapper only redirects streams. Modern ordinary execution
        // already does this; it must never run the archived wrapper.
        self.manifest.legacy_run_archive = Some(archive_hash);
        self.rehash_manifest()
    }

    fn pin_registry_validator(&mut self, files: ZipFiles, group: &str) {
        self.manifest.output_validators = files
            .into_iter()
            .map(|(name, (bytes, executable))| {
                push_blob(
                    &mut self.blobs,
                    format!("output_validators/{group}/{name}"),
                    bytes,
                    executable,
                )
            })
            .collect();
    }

    /// A bundled comparator supersedes the legacy name, just as in the
    /// DOMjudge 9.0.2 problem importer. Interactive bundles supersede run only.
    pub(crate) fn legacy_compare_name(&self) -> Option<&str> {
        self.manifest
            .legacy
            .get("special_compare")
            .filter(|_| {
                self.manifest.validation_mode != "interactive"
                    && self.manifest.output_validators.is_empty()
            })
            .map(String::as_str)
    }

    pub(crate) fn legacy_run_name(&self) -> Option<&str> {
        self.manifest
            .legacy
            .get("special_run")
            .filter(|_| {
                self.manifest.legacy_run_archive.is_none()
                    && (self.manifest.validation_mode != "interactive"
                        || self.manifest.output_validators.is_empty())
            })
            .map(String::as_str)
    }

    pub fn merge_testcases(mut self, mut base: Manifest) -> Result<Self, Error> {
        let patch = self.manifest;
        let mut cases: BTreeMap<_, _> = base
            .testcases
            .into_iter()
            .map(|case| (case.id.clone(), case))
            .collect();
        for case in patch.testcases {
            cases.insert(case.id.clone(), case);
        }
        base.testcases = cases.into_values().collect();
        let ids: Vec<_> = base.testcases.iter().map(|case| case.id.as_str()).collect();
        for reference in &mut base.reference_submissions {
            for expectation in &mut reference.testcase_expectations {
                expectation.refresh(&ids)?;
            }
            for expectation in &mut reference.message_expectations {
                expectation.refresh(&ids)?;
            }
        }
        base.groups.extend(patch.groups);
        let scored_groups = declared_scored_groups(base.scoring, &base.groups, &base.testcases);
        for reference in &mut base.reference_submissions {
            for expectation in &mut reference.group_score_expectations {
                expectation.refresh(&scored_groups)?;
            }
        }
        for (id, mut changed) in patch.testcase_options {
            if let Some(current) = base.testcase_options.get_mut(&id) {
                if changed.config.is_some() {
                    current.config = changed.config;
                }
                let mut assets: BTreeMap<_, _> = current
                    .files
                    .drain(..)
                    .map(|file| (file.path.clone(), file))
                    .collect();
                assets.extend(
                    changed
                        .files
                        .drain(..)
                        .map(|file| (file.path.clone(), file)),
                );
                current.files = assets.into_values().collect();
            } else {
                base.testcase_options.insert(id, changed);
            }
        }
        let mut files: BTreeMap<_, _> = base
            .files
            .into_iter()
            .map(|file| (file.path.clone(), file))
            .collect();
        for file in patch.files {
            files.insert(file.path.clone(), file);
        }
        base.files = files.into_values().collect();

        self.manifest = base;
        self.rehash_manifest()?;
        Ok(self)
    }

    fn rehash_manifest(&mut self) -> Result<(), Error> {
        let raw = serde_json::to_vec(&self.manifest)?;
        self.blobs.remove(&blob_key(&self.manifest_hash));
        self.manifest_hash = sha256(&raw);
        self.blobs
            .insert(blob_key(&self.manifest_hash), Bytes::from(raw));
        Ok(())
    }
}

pub trait Parser {
    fn parse(&self, archive: &[u8]) -> Result<Package, Error>;
}

#[derive(Debug, Default)]
pub struct IcpcZip;

#[derive(Default, Deserialize)]
struct Metadata {
    name: Option<serde_yaml::Value>,
    problem_format_version: Option<String>,
    #[serde(rename = "type")]
    problem_type: Option<ProblemType>,
    validation: Option<String>,
    validator_flags: Option<serde_yaml::Value>,
    #[serde(default)]
    limits: BTreeMap<String, serde_json::Value>,
}

fn invalid(s: impl Into<String>) -> Error {
    Error::Invalid(s.into())
}

pub fn sha256(raw: &[u8]) -> String {
    hex::encode(Sha256::digest(raw))
}

/// Check the executable-package format at import; the runner owns the build/run contract.
pub fn validate_executable_archive(bytes: &[u8]) -> Result<(), Error> {
    let archive = zip::ZipArchive::new(Cursor::new(bytes))?;
    if archive
        .file_names()
        .any(|name| matches!(name, "run" | "build"))
    {
        Ok(())
    } else {
        Err(invalid("executable ZIP requires a root build or run file"))
    }
}

pub fn blob_key(hash: &str) -> String {
    format!("{BLOB_PREFIX}{hash}")
}

fn push_blob(
    blobs: &mut BTreeMap<String, Bytes>,
    path: String,
    raw: Vec<u8>,
    executable: bool,
) -> Blob {
    let sha256 = sha256(&raw);
    let key = blob_key(&sha256);
    let size = raw.len();
    blobs.entry(key.clone()).or_insert_with(|| Bytes::from(raw));
    Blob {
        path,
        key,
        sha256,
        size,
        executable,
    }
}

fn is_statement(path: &str) -> bool {
    let path = path.to_ascii_lowercase();
    let supported = [".pdf", ".html", ".md", ".tex", ".txt"]
        .iter()
        .any(|ext| path.ends_with(ext));
    if !supported {
        return false;
    }
    if path.starts_with("problem_statement/") || !path.contains('/') {
        return true;
    }
    // Current ICPC packages and BAPCtools put language-specific sources in
    // statement/. Only the primary problem.* files are standalone statements.
    path.strip_prefix("statement/")
        .is_some_and(|name| name.starts_with("problem.") && !name.contains('/'))
}

fn parse_ini(raw: &[u8]) -> BTreeMap<String, String> {
    let source = String::from_utf8_lossy(raw);
    let mut lines = source.lines();
    let mut out = BTreeMap::new();
    while let Some(line) = lines.next() {
        let line = line.trim();
        if line.starts_with(['#', ';', '[']) {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let v = v.trim();
        let value = if let Some(quote) = v.chars().next().filter(|q| matches!(q, '"' | '\'')) {
            let mut text = v[quote.len_utf8()..].to_owned();
            while !text.ends_with(quote) {
                let Some(next) = lines.next() else { break };
                text.push('\n');
                text.push_str(next);
            }
            if text.ends_with(quote) {
                text.pop();
            }
            text
        } else {
            v.to_owned()
        };
        out.insert(k.trim().to_owned(), value);
    }
    out
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ProblemType {
    Words(String),
    List(Vec<String>),
}

impl ProblemType {
    fn tokens(&self) -> Vec<&str> {
        match self {
            Self::Words(words) => words.split_whitespace().collect(),
            Self::List(values) => values.iter().map(String::as_str).collect(),
        }
    }
}

fn flags(v: Option<serde_yaml::Value>) -> Vec<String> {
    match v {
        Some(serde_yaml::Value::String(s)) => s.split_whitespace().map(str::to_owned).collect(),
        Some(serde_yaml::Value::Sequence(xs)) => xs
            .iter()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect(),
        _ => vec![],
    }
}

type ZipFiles = BTreeMap<String, (Vec<u8>, bool)>;

fn registry_files(archive: &[u8], property: &str) -> Result<ZipFiles, Error> {
    let mut files = BTreeMap::new();
    // DOMjudge 9.0.2 createImmutableExecutable uses basenames and forces
    // run/build executable even for ZIPs created on non-Unix platforms.
    for (path, (bytes, executable)) in read_zip(archive)? {
        let name = path.rsplit('/').next().unwrap();
        if name == "domjudge-executable.ini" {
            continue;
        }
        if files
            .insert(
                name.to_owned(),
                (bytes, executable || matches!(name, "run" | "build")),
            )
            .is_some()
        {
            return Err(invalid(format!(
                "{property} has duplicate executable member {name}"
            )));
        }
    }
    if !files.contains_key("build") && !files.contains_key("run") {
        return Err(invalid(format!("{property} requires a build or run file")));
    }
    Ok(files)
}

fn is_stock_run(files: &ZipFiles) -> bool {
    // DOMjudge 9.0.2 sql/files/defaultdata/run/{run,build}; the build
    // member is a no-op. Archive encoding and the registry name vary.
    const RUN: &str = "9c4b5b5aad7380ad8ea2b2a69d269a01e0b345d9c81cfc6f31c28ae7180065cf";
    const BUILD: &str = "8c237a83fe473dccd4aaf6bb6129ec1635b7ce248644c2a78cca8c3ee1ee86b1";
    files
        .get("run")
        .is_some_and(|(bytes, _)| sha256(bytes) == RUN)
        && files
            .iter()
            .all(|(name, (bytes, _))| name == "run" || (name == "build" && sha256(bytes) == BUILD))
}

fn in_case_files(mut path: &str, sidecar_roots: &BTreeSet<String>) -> bool {
    while let Some((dir, _)) = path.rsplit_once('/') {
        if sidecar_roots.contains(dir) {
            return true;
        }
        path = dir;
    }
    false
}

fn read_zip(archive: &[u8]) -> Result<ZipFiles, Error> {
    let mut zip = zip::ZipArchive::new(Cursor::new(archive))?;
    if zip.len() > MAX_FILES {
        return Err(invalid("too many ZIP entries"));
    }
    let mut raw_files = BTreeMap::new();
    let mut expanded = 0;
    for i in 0..zip.len() {
        let f = zip.by_index(i)?;
        if f.is_dir() {
            continue;
        }
        let name = f.name().to_owned();
        let path = Path::new(&name);
        if name.contains('\\') || !path.components().all(|c| matches!(c, Component::Normal(_))) {
            return Err(invalid(format!("invalid ZIP member path: {name}")));
        }
        if f.unix_mode()
            .is_some_and(|mode| mode & 0o170000 == 0o120000)
        {
            return Err(invalid(format!("symbolic link member: {name}")));
        }
        let executable = f.unix_mode().is_some_and(|mode| mode & 0o111 != 0);
        let room = MAX_EXPANDED - expanded;
        let mut data = Vec::new();
        f.take(room + 1).read_to_end(&mut data)?;
        expanded += data.len() as u64;
        if expanded > MAX_EXPANDED {
            return Err(invalid("expanded ZIP exceeds 512 MiB"));
        }
        if raw_files.insert(name.clone(), (data, executable)).is_some() {
            return Err(invalid(format!("duplicate ZIP member: {name}")));
        }
    }
    Ok(raw_files)
}

impl Parser for IcpcZip {
    fn parse(&self, archive: &[u8]) -> Result<Package, Error> {
        let raw_files = read_zip(archive)?;
        let mut roots: BTreeSet<&str> = raw_files
            .keys()
            .filter_map(|path| {
                for base in ["problem.yaml", "domjudge-problem.ini"] {
                    if path == base {
                        return Some("");
                    }
                    if let Some(root) = path.strip_suffix(base).filter(|r| r.ends_with('/')) {
                        return Some(root);
                    }
                }
                None
            })
            .collect();
        if roots.is_empty() {
            roots.extend(raw_files.keys().filter_map(|path| {
                if path.starts_with("data/sample/") || path.starts_with("data/secret/") {
                    return Some("");
                }
                path.find("/data/sample/")
                    .or_else(|| path.find("/data/secret/"))
                    .map(|i| &path[..=i])
            }));
        }
        let root = if roots.contains("") {
            String::new()
        } else if roots.len() == 1 {
            roots.iter().next().unwrap().to_string()
        } else {
            return Err(invalid(
                "expected one problem.yaml or domjudge-problem.ini root",
            ));
        };
        let meta: Metadata = raw_files
            .get(&format!("{root}problem.yaml"))
            .map(|(bytes, _)| serde_yaml::from_slice(bytes))
            .transpose()?
            .unwrap_or_default();
        let legacy = raw_files
            .get(&format!("{root}domjudge-problem.ini"))
            .map(|(s, _)| parse_ini(s))
            .unwrap_or_default();
        let name = meta
            .name
            .as_ref()
            .and_then(|v| {
                v.as_str().or_else(|| {
                    v.as_mapping().and_then(|m| {
                        m.get(serde_yaml::Value::String("en".into()))
                            .and_then(|v| v.as_str())
                            .or_else(|| m.values().find_map(|v| v.as_str()))
                    })
                })
            })
            .map(str::to_owned)
            .or_else(|| legacy.get("name").cloned())
            .or_else(|| {
                (!root.is_empty()).then(|| {
                    root.trim_end_matches('/')
                        .rsplit('/')
                        .next()
                        .unwrap()
                        .to_owned()
                })
            })
            .unwrap_or_else(|| "Untitled problem".into());
        let mut limits = meta.limits;
        if !limits.contains_key("time_limit") {
            let dotfile = raw_files
                .get(&format!("{root}.timelimit"))
                .and_then(|(bytes, _)| std::str::from_utf8(bytes).ok());
            if let Some(seconds) = legacy
                .get("timelimit")
                .map(String::as_str)
                .or(dotfile)
                .and_then(|text| text.trim().parse::<f64>().ok())
                .filter(|time| *time > 0.0)
                .and_then(serde_json::Number::from_f64)
            {
                limits.insert("time_limit".into(), serde_json::Value::Number(seconds));
            }
        }
        if !limits.contains_key("validation_passes") {
            if let Some(v) = legacy.get("pass_limit").and_then(|s| s.parse::<u64>().ok()) {
                limits.insert("validation_passes".into(), v.into());
            }
        }
        let type_tokens = meta
            .problem_type
            .as_ref()
            .map(ProblemType::tokens)
            .unwrap_or_default();
        if meta.problem_format_version.as_deref() == Some("2025-09") {
            if type_tokens.contains(&"file-output") {
                return Err(invalid("2025-09 file-output judging is unsupported"));
            }
            if type_tokens.contains(&"submit-answer") {
                return Err(invalid("2025-09 submit-answer judging is unsupported"));
            }
        }
        let words = meta.validation.as_deref().unwrap_or("default");
        let modes: BTreeSet<_> = words.split_whitespace().chain(type_tokens).collect();
        let multi_pass = modes.contains("multi-pass") || modes.contains("multipass");
        let interactive = modes.contains("interactive");
        if multi_pass && interactive {
            return Err(invalid(
                "combined interactive and multi-pass is unsupported",
            ));
        }
        let validation_mode = if multi_pass {
            limits.entry("validation_passes".into()).or_insert(2.into());
            "multi-pass"
        } else if interactive {
            "interactive"
        } else if words.split_whitespace().any(|s| s == "custom")
            || legacy.contains_key("special_compare")
        {
            "custom"
        } else {
            "default"
        }
        .to_owned();
        let sidecar_roots = raw_files
            .keys()
            .filter_map(|path| path.strip_prefix(&root)?.strip_suffix(".in"))
            .filter(|id| id.starts_with("data/sample/") || id.starts_with("data/secret/"))
            .map(|id| format!("{id}.files"))
            .collect::<BTreeSet<_>>();
        let mut blobs = BTreeMap::new();
        let mut files = BTreeMap::new();
        let mut groups = BTreeMap::new();
        for (path, (raw, executable)) in raw_files {
            let Some(path) = path.strip_prefix(&root) else {
                continue;
            };
            if path.starts_with("__MACOSX/") || path.rsplit('/').next() == Some(".DS_Store") {
                continue;
            }
            if path.starts_with("data/") && !in_case_files(path, &sidecar_roots) {
                if let Some(group) = path.strip_suffix("/test_group.yaml") {
                    groups.insert(group.to_owned(), serde_yaml::from_slice(&raw)?);
                } else if let Some(group) = path.strip_suffix("/testdata.yaml") {
                    if !groups.contains_key(group) {
                        groups.insert(group.to_owned(), serde_yaml::from_slice(&raw)?);
                    }
                }
            }
            files.insert(
                path.to_owned(),
                push_blob(&mut blobs, path.to_owned(), raw, executable),
            );
        }
        let mut testcases = Vec::new();
        let mut testcase_options = BTreeMap::new();
        for (path, input) in &files {
            let sample = path.starts_with("data/sample/");
            if (!sample && !path.starts_with("data/secret/")) || in_case_files(path, &sidecar_roots)
            {
                continue;
            }
            let Some(id) = path.strip_suffix(".in") else {
                continue;
            };
            let answer = files
                .get(&format!("{id}.ans"))
                .ok_or_else(|| invalid(format!("missing answer for {path}")))?
                .clone();
            let config = files
                .get(&format!("{id}.yaml"))
                .map(|blob| serde_yaml::from_slice::<TestcaseArgs>(&blobs[&blob.key]))
                .transpose()?;
            let prefix = format!("{id}.files/");
            let execution_files = files
                .range(prefix.clone()..)
                .take_while(|(path, _)| path.starts_with(&prefix))
                .map(|(_, blob)| blob.clone())
                .collect::<Vec<_>>();
            if config.is_some() || !execution_files.is_empty() {
                testcase_options.insert(
                    id.to_owned(),
                    TestcaseOptions {
                        config,
                        files: execution_files,
                    },
                );
            }
            let group = id.rsplit_once('/').map(|(g, _)| g).unwrap_or("").to_owned();
            testcases.push(Testcase {
                id: id.into(),
                sample,
                group,
                input: input.clone(),
                answer,
            });
        }
        if testcases.is_empty() {
            return Err(invalid("no paired data/sample or data/secret testcases"));
        }
        let with_prefixes = |prefixes: &[&str]| {
            files
                .values()
                .filter(|b| prefixes.iter().any(|p| b.path.starts_with(p)))
                .cloned()
                .collect::<Vec<_>>()
        };
        let mut submissions: BTreeMap<String, Vec<Blob>> = BTreeMap::new();
        for b in with_prefixes(&["submissions/"]) {
            if let Some((status, _)) = b
                .path
                .strip_prefix("submissions/")
                .and_then(|s| s.split_once('/'))
            {
                submissions.entry(status.into()).or_default().push(b);
            }
        }
        let modern_references = meta.problem_format_version.as_deref() == Some("2025-09");
        let reference_rules = modern_references
            .then(|| files.get("submissions/submissions.yaml"))
            .flatten()
            .map(|blob| ReferenceRules::parse(&blobs[&blob.key]))
            .transpose()?
            .unwrap_or_default();
        let scoring = modes.contains("scoring");
        let scored_groups = declared_scored_groups(scoring, &groups, &testcases);
        let reference_submissions = reference_submissions(
            &submissions,
            &blobs,
            &reference_rules,
            modern_references,
            &testcases,
            &scored_groups,
        )?;
        let manifest = Manifest {
            name,
            version: meta.problem_format_version,
            scoring,
            validation_mode,
            validator_flags: flags(meta.validator_flags),
            limits,
            legacy,
            groups,
            testcases,
            testcase_options,
            statements: files
                .values()
                .filter(|blob| is_statement(&blob.path))
                .cloned()
                .collect(),
            attachments: with_prefixes(&["attachments/"]),
            includes: with_prefixes(&["include/", "included_files/"]),
            reference_submissions,
            submissions,
            legacy_compare_archive: None,
            legacy_run_archive: None,
            output_validators: with_prefixes(&["output_validators/", "output_validator/"]),
            input_validators: with_prefixes(&["input_validators/", "input_validator/"]),
            files: files.values().cloned().collect(),
        };
        let raw = serde_json::to_vec(&manifest)?;
        let manifest_hash = sha256(&raw);
        blobs.insert(blob_key(&manifest_hash), Bytes::from(raw));
        Ok(Package {
            manifest,
            manifest_hash,
            blobs,
        })
    }
}

fn declared_scored_groups<'a>(
    scoring: bool,
    groups: &'a BTreeMap<String, serde_json::Value>,
    testcases: &[Testcase],
) -> Vec<&'a str> {
    if !scoring {
        return Vec::new();
    }
    // 2025-09 has the secret root and declared groups immediately under it.
    // Plain nested testcase directories and the unscored sample are not groups.
    let relevant =
        std::iter::once("data/secret").chain(groups.keys().map(String::as_str).filter(|group| {
            group
                .strip_prefix("data/secret/")
                .is_some_and(|name| !name.is_empty() && !name.contains('/'))
        }));
    relevant
        .filter(|group| {
            let prefix = format!("{group}/");
            testcases.iter().any(|case| case.id.starts_with(&prefix))
        })
        .collect()
}

// Modern predefined directories define per-case rules. Legacy directories
// and extension source markers retain their existing aggregate verdict contract.
fn reference_submissions(
    groups: &BTreeMap<String, Vec<Blob>>,
    blobs: &BTreeMap<String, Bytes>,
    reference_rules: &ReferenceRules,
    modern: bool,
    testcases: &[Testcase],
    scored_groups: &[&str],
) -> Result<Vec<ReferenceSubmission>, Error> {
    let mut grouped: BTreeMap<String, Vec<Blob>> = BTreeMap::new();
    for (category, files) in groups {
        let prefix = format!("submissions/{category}/");
        for file in files {
            if let Some(name) = file
                .path
                .strip_prefix(&prefix)
                .and_then(|p| p.split('/').next())
            {
                grouped
                    .entry(format!("{prefix}{name}"))
                    .or_default()
                    .push(file.clone());
            }
        }
    }
    let ids: Vec<_> = testcases.iter().map(|case| case.id.as_str()).collect();
    let mut out = Vec::new();
    for (path, files) in grouped {
        let category = path.split('/').nth(1).unwrap_or("");
        let predefined = if modern {
            CaseExpectation::predefined(category, &ids)
        } else {
            None
        };
        let legacy_category_verdict = if modern {
            None
        } else {
            match category {
                "accepted" => Some("CORRECT"),
                "wrong_answer" => Some("WRONG-ANSWER"),
                "time_limit_exceeded" => Some("TIMELIMIT"),
                "run_time_error" => Some("RUN-ERROR"),
                _ => None,
            }
        };
        let mut expected = BTreeSet::new();
        // A reference is allowed one annotation across all its source files.
        // A malformed duplicate remains in the original ZIP inventory but is
        // not enqueued as a reference solution.
        let mut annotation = None;
        let mut ambiguous = false;
        for file in files.iter().filter(|_| predefined.is_none()) {
            let Some(source) = blobs
                .get(&file.key)
                .and_then(|b| std::str::from_utf8(b).ok())
            else {
                continue;
            };
            let normalized = source.to_ascii_lowercase();
            // DOMjudge 9.0.2 treats EXPECTED_SCORE as a historical spelling
            // of EXPECTED_RESULTS. Both carry verdict strings, not scores.
            for marker in ["@expected_results@:", "@expected_score@:"] {
                for (start, label) in normalized.match_indices(marker) {
                    if annotation.is_some() {
                        ambiguous = true;
                        break;
                    }
                    annotation = Some(
                        source[start + label.len()..]
                            .lines()
                            .next()
                            .unwrap_or_default(),
                    );
                }
            }
            if ambiguous {
                break;
            }
        }
        if ambiguous {
            continue;
        }
        if let Some(v) = legacy_category_verdict {
            expected.insert(v.to_owned());
        } else if let Some(values) = annotation {
            for value in values.split(|c: char| c == ',' || c.is_whitespace()) {
                let value = value.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-');
                if !value.is_empty() {
                    expected.insert(value.to_ascii_uppercase());
                }
            }
        }
        let mut rules = reference_rules.expected(&path, &ids, scored_groups)?;
        if let Some(rule) = predefined {
            rules.cases.insert(0, rule);
        }
        if !expected.is_empty()
            || rules.language.is_some()
            || rules.main_file.is_some()
            || rules.score.is_some()
            || !rules.cases.is_empty()
            || !rules.group_scores.is_empty()
            || !rules.messages.is_empty()
        {
            out.push(ReferenceSubmission {
                path,
                files,
                language: rules.language,
                main_file: rules.main_file,
                expected_verdicts: expected.into_iter().collect(),
                expected_score: rules.score,
                testcase_expectations: rules.cases,
                group_score_expectations: rules.group_scores,
                message_expectations: rules.messages,
                unverified_expectations: Vec::new(),
            });
        }
    }
    Ok(out)
}
