use crate::{Limits, RuntimeProfile};
use anyhow::{Context, Result, ensure};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::{ExitStatus, Stdio},
};
use tokio::{
    fs,
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::{Child, ChildStdin, Command},
};

/// An isolate box could not be initialized before any task code ran.
#[derive(Debug)]
pub struct HostSandboxInitError(anyhow::Error);

impl std::fmt::Display for HostSandboxInitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "initialize judgehost sandbox: {}", self.0)
    }
}

impl std::error::Error for HostSandboxInitError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.0.as_ref())
    }
}

#[derive(Clone)]
pub struct Sandbox {
    binary: PathBuf,
    cg_timing: bool,
    cpuset: Option<String>,
    jvm_cpu: Option<u32>,
}

impl Sandbox {
    pub fn new(binary: PathBuf, cg_timing: bool, cpuset: Option<String>) -> Self {
        Self {
            binary,
            cg_timing,
            cpuset,
            jvm_cpu: None,
        }
    }

    pub fn with_jvm_cpu(mut self, cpu: Option<u32>) -> Self {
        self.jvm_cpu = cpu;
        self
    }

    pub(crate) async fn create(&self, id: u32) -> Result<Session> {
        self.initialize(id)
            .await
            .map_err(|cause| HostSandboxInitError(cause).into())
    }

    async fn initialize(&self, id: u32) -> Result<Session> {
        let output = self
            .command(id)
            .arg("--init")
            .output()
            .await
            .context("start isolate")?;
        ensure!(
            output.status.success(),
            "isolate init {id}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let root = PathBuf::from(String::from_utf8(output.stdout)?.trim());
        ensure!(
            root.is_absolute(),
            "isolate did not return an absolute box path"
        );
        let session = Session {
            sandbox: self.clone(),
            id,
            work: root.join("box"),
            closed: false,
            runtime_profile: None,
        };
        ensure!(
            fs::metadata(&session.work).await?.is_dir(),
            "isolate working directory was not created"
        );
        Ok(session)
    }

    fn command(&self, id: u32) -> Command {
        self.command_with_affinity(id, self.cpuset.as_deref())
    }

    fn command_with_affinity(&self, id: u32, cpus: Option<&str>) -> Command {
        let mut command = if let Some(cpus) = cpus {
            let mut taskset = Command::new("taskset");
            taskset.arg("-c").arg(cpus).arg(&self.binary);
            taskset
        } else {
            Command::new(&self.binary)
        };
        command.arg("--cg").arg(format!("--box-id={id}"));
        command
    }

    fn runtime_command(&self, id: u32, profile: Option<RuntimeProfile>) -> Result<Command> {
        match profile {
            None => Ok(self.command(id)),
            Some(RuntimeProfile::Jvm) => {
                let first_cpu = |list: &str| {
                    list.trim().split([',', '-']).next()?.parse::<u32>().ok()
                };
                let cpu = if let Some(cpu) = self.jvm_cpu {
                    cpu
                } else if let Some(mask) = &self.cpuset {
                    first_cpu(mask).context("DOJ_CPUSET must begin with a CPU ID for JVM tasks")?
                } else {
                    let status = std::fs::read_to_string("/proc/self/status")?;
                    status
                        .lines()
                        .find_map(|line| line.strip_prefix("Cpus_allowed_list:").and_then(first_cpu))
                        .context("no CPU allowed for the JVM task")?
                };
                let mut command = self.command_with_affinity(id, Some(&cpu.to_string()));
                command.arg("--env=JAVA_TOOL_OPTIONS=-XX:+UseSerialGC");
                Ok(command)
            }
        }
    }
}

pub(crate) struct Session {
    sandbox: Sandbox,
    id: u32,
    pub work: PathBuf,
    closed: bool,
    runtime_profile: Option<RuntimeProfile>,
}

impl Session {
    pub(crate) fn with_runtime_profile(mut self, runtime_profile: Option<RuntimeProfile>) -> Self {
        self.runtime_profile = runtime_profile;
        self
    }

    pub async fn cleanup(mut self) -> Result<()> {
        let result = self
            .sandbox
            .command(self.id)
            .arg("--cleanup")
            .output()
            .await?;
        ensure!(
            result.status.success(),
            "isolate cleanup {}: {}",
            self.id,
            String::from_utf8_lossy(&result.stderr)
        );
        self.closed = true;
        Ok(())
    }

    pub fn spawn(&self, argv: &[String], limits: &Limits, metadata: &Path) -> Result<Child> {
        self.spawn_inner(argv, limits, metadata, false)
    }

    pub(crate) fn spawn_validator(&self, argv: &[String], limits: &Limits, metadata: &Path) -> Result<Child> {
        self.spawn_inner(argv, limits, metadata, true)
    }

    fn spawn_inner(
        &self,
        argv: &[String],
        limits: &Limits,
        metadata: &Path,
        quiet: bool,
    ) -> Result<Child> {
        ensure!(
            !argv.is_empty()
                && limits.cpu_ms > 0
                && limits.wall_ms >= limits.cpu_ms
                && limits.memory_kib > 0
                && limits.processes > 0
                && limits.output_kib > 0,
            "invalid sandbox task limits"
        );
        let mut command = self.sandbox.runtime_command(self.id, self.runtime_profile)?;
        if self.sandbox.cg_timing {
            command.arg("--cg-timing");
        }
        // Isolate writes normal termination status to its own stderr otherwise,
        // which shares the captured pipe with the validator. Meta remains intact.
        if quiet {
            command.arg("--silent");
        }
        Ok(command
            .arg(format!("--time={:.3}", limits.cpu_ms as f64 / 1000.0))
            .arg(format!("--wall-time={:.3}", limits.wall_ms as f64 / 1000.0))
            .arg(format!("--cg-mem={}", limits.memory_kib))
            .arg(format!("--fsize={}", limits.output_kib))
            .arg(format!("--processes={}", limits.processes))
            .arg("--env=PATH=/usr/local/bin:/usr/bin:/bin")
            .arg("--env=HOME=/box")
            .arg("--meta")
            .arg(metadata)
            .arg("--run")
            .arg("--")
            .args(argv)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if !self.closed {
            let _ = std::process::Command::new(&self.sandbox.binary)
                .arg("--cg")
                .arg(format!("--box-id={}", self.id))
                .arg("--cleanup")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}

#[derive(Default, Debug)]
pub(crate) struct Stats {
    pub cpu_ms: u64,
    pub wall_ms: u64,
    pub mem_kib: u64,
    pub exit: i32,
    pub failure: Option<&'static str>,
}

impl Stats {
    pub async fn read(path: &Path, status: ExitStatus, overflow: bool) -> Result<Self> {
        let raw = fs::read_to_string(path)
            .await
            .context("read isolate meta")?;
        let fields: HashMap<_, _> = raw.lines().filter_map(|l| l.split_once(':')).collect();
        let status_code = fields.get("status").copied().unwrap_or("");
        let signal = fields
            .get("exitsig")
            .and_then(|n| n.parse::<u32>().ok())
            .unwrap_or(0);
        let failure = if status_code == "XX" || !matches!(status.code(), Some(0 | 1)) {
            Some("internal-error")
        } else if fields.get("cg-oom-killed") == Some(&"1") {
            Some("memory-limit")
        } else if overflow || signal == 25 {
            Some("output-limit")
        } else {
            match status_code {
                "" => None,
                "TO" => Some("timelimit"),
                "RE" | "SG" => Some("run-error"),
                _ => Some("internal-error"),
            }
        };
        let ms = |key| {
            fields
                .get(key)
                .and_then(|n| n.parse::<f64>().ok())
                .map_or(0, |val| (val * 1000.0).round() as u64)
        };
        Ok(Self {
            cpu_ms: ms("time"),
            wall_ms: ms("time-wall"),
            mem_kib: fields
                .get("cg-mem")
                .or_else(|| fields.get("max-rss"))
                .and_then(|x| x.parse().ok())
                .unwrap_or(0),
            exit: fields
                .get("exitcode")
                .and_then(|x| x.parse().ok())
                .unwrap_or(0),
            failure,
        })
    }
}

pub(crate) async fn drain(
    mut input: impl AsyncRead + Unpin,
    cap: usize,
) -> Result<(Vec<u8>, bool, usize)> {
    let mut captured = Vec::new();
    let mut total = 0usize;
    let mut overflow = false;
    // Keep scratch storage off the async state embedded by joined pipe readers.
    let mut chunk = vec![0u8; 16 * 1024];
    loop {
        let n = input.read(&mut chunk).await?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n);
        let keep = n.min(cap.saturating_sub(captured.len()));
        captured.extend_from_slice(&chunk[..keep]);
        if keep < n {
            overflow = true;
        }
    }
    Ok((captured, overflow, total))
}

pub(crate) async fn feed(mut output: ChildStdin, data: &[u8]) -> Result<()> {
    match output.write_all(data).await {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        Err(e) => Err(e.into()),
    }
}

pub(crate) async fn bridge(
    input: impl AsyncRead + Unpin,
    output: ChildStdin,
    cap: usize,
) -> Result<(Vec<u8>, bool, usize)> {
    use std::collections::VecDeque;
    let (mut input, mut output) = (input, Some(output));
    let mut tail = VecDeque::new();
    let mut sent = 0usize;
    let mut total = 0usize;
    let mut overflow = false;
    let mut buf = vec![0u8; 16 * 1024];
    loop {
        let n = input.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n);
        let remaining = cap.saturating_sub(sent);
        if n > remaining {
            overflow = true;
        }
        let segment = &buf[..n.min(remaining)];
        sent += segment.len();
        for b in &buf[..n] {
            if tail.len() == 4096 {
                tail.pop_front();
            }
            tail.push_back(*b);
        }
        if let Some(w) = &mut output {
            if let Err(e) = w.write_all(segment).await {
                if e.kind() != std::io::ErrorKind::BrokenPipe {
                    return Err(e.into());
                }
                output.take();
            }
        }
        if overflow {
            output.take();
        }
    }
    Ok((tail.into_iter().collect(), overflow, total))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jvm_runtime_pins_one_cpu_and_enables_serial_gc_without_changing_other_tasks() {
        let sandbox = Sandbox::new("isolate".into(), false, Some("4-7,10".into()));
        let args = |command: Command| {
            command
                .as_std()
                .get_args()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            args(sandbox.runtime_command(9, None).unwrap()),
            ["-c", "4-7,10", "isolate", "--cg", "--box-id=9"]
        );
        assert_eq!(
            args(sandbox.runtime_command(9, Some(RuntimeProfile::Jvm)).unwrap()),
            [
                "-c",
                "4",
                "isolate",
                "--cg",
                "--box-id=9",
                "--env=JAVA_TOOL_OPTIONS=-XX:+UseSerialGC",
            ]
        );
        let configured = sandbox.with_jvm_cpu(Some(10));
        assert_eq!(
            args(configured.runtime_command(9, Some(RuntimeProfile::Jvm)).unwrap())[1],
            "10"
        );
    }
}
