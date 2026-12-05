mod archive;
mod blob;
mod execute;
mod isolate;

use serde::{Deserialize, Serialize};

pub use blob::Blobs;
pub use execute::Runner;
pub use isolate::{HostSandboxInitError, Sandbox};

#[derive(Clone, Debug, Deserialize)]
pub struct FileSpec {
    pub name: String,
    pub sha256: String,
    #[serde(default)]
    pub executable: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Limits {
    pub cpu_ms: u64,
    pub wall_ms: u64,
    pub memory_kib: u64,
    pub output_kib: usize,
    pub processes: u32,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckerMode {
    Custom,
    Interactive,
    MultiPass,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Checker {
    pub command: Vec<String>,
    pub build_command: Option<Vec<String>>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub files: Vec<FileSpec>,
    pub limits: Limits,
    pub mode: CheckerMode,
    #[serde(default = "default_passes")]
    pub max_passes: u32,
}

fn default_passes() -> u32 {
    2
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeProfile {
    Jvm,
}

#[derive(Clone, Debug, Deserialize)]
pub struct TaskPayload {
    pub command: Vec<String>,
    /// Selected by the judging scheduler for contestant runtime only.
    pub runtime_profile: Option<RuntimeProfile>,
    #[serde(default)]
    pub files: Vec<FileSpec>,
    /// Immutable inputs specific to this case; staged over the compiled working tree.
    #[serde(default)]
    pub testcase_files: Vec<FileSpec>,
    #[serde(default)]
    pub judge_message_probes: Vec<String>,
    pub limits: Limits,
    pub artifact_name: Option<String>,
    pub compile_archive_sha256: Option<String>,
    pub artifact_archive_sha256: Option<String>,
    pub input_sha256: Option<String>,
    pub answer_sha256: Option<String>,
    pub checker: Option<Checker>,
    #[serde(default)]
    pub compare: CompareOptions,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct CompareOptions {
    #[serde(default)]
    pub case_sensitive: bool,
    #[serde(default)]
    pub space_sensitive: bool,
    pub float_absolute: Option<f64>,
    pub float_relative: Option<f64>,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskKind {
    Compile,
    Testcase,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Outcome {
    pub verdict: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub internal_error_scope: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub internal_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub score: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub score_multiplier: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu_time_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wall_time_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mem_kb: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_diff_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub validator_log_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub judge_message_matches: Option<Vec<bool>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interaction_log_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compile_output: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artifact_key: Option<String>,
}
