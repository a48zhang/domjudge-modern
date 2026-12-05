use crate::{
    Blobs, Checker, CheckerMode, CompareOptions, Limits, Outcome, Sandbox, TaskKind, TaskPayload,
    archive::{self, TOOLCHAIN_DIR},
    blob::basename,
    isolate::{Session, Stats, bridge, drain, feed},
};
use anyhow::{Context, Result, ensure};
use bytes::Bytes;
use std::{path::Path, time::Instant};
use tokio::{fs, io::AsyncReadExt};

const DIAGNOSTIC_BYTES: usize = 64 * 1024;
const VALIDATION_OUTPUT_ERROR: &str = "validator exceeded aggregate output limit";

/// Count the bytes of retained regular feedback files after each validator invocation.
/// In multi-pass mode this includes nextpass.in before consumption and any persistent
/// files once in the current directory snapshot. Pipes are counted as bytes read;
/// diagnostic excerpt limits do not influence this check.
async fn validator_output_exceeded(dir: &Path, stream_bytes: usize, limit: usize) -> Result<bool> {
    let Some(mut remaining) = limit.checked_sub(stream_bytes) else {
        return Ok(true);
    };
    // Do not follow directory or file symlinks created by the validator.
    if !fs::symlink_metadata(dir).await?.is_dir() {
        return Ok(false);
    }
    let mut directories = vec![fs::read_dir(dir).await?];
    while let Some(entries) = directories.last_mut() {
        let Some(entry) = entries.next_entry().await? else {
            directories.pop();
            continue;
        };
        let kind = entry.file_type().await?;
        if kind.is_dir() {
            directories.push(fs::read_dir(entry.path()).await?);
        } else if kind.is_file() {
            let len = entry.metadata().await?.len();
            if len > remaining as u64 {
                return Ok(true);
            }
            remaining -= len as usize;
        }
    }
    Ok(false)
}

#[derive(Clone)]
pub struct Runner {
    pub sandbox: Sandbox,
    pub blobs: Blobs,
    pub contestant_box: u32,
    pub checker_box: u32,
}

impl Runner {
    pub async fn execute(&self, kind: TaskKind, p: &TaskPayload) -> Result<Outcome> {
        match kind {
            TaskKind::Compile => self.compile(p).await,
            TaskKind::Testcase => self.testcase(p).await,
        }
    }

    async fn compile(&self, p: &TaskPayload) -> Result<Outcome> {
        let box_ = self.sandbox.create(self.contestant_box).await?;
        self.blobs.stage(&box_.work, &p.files).await?;
        if let Some(hash) = p.compile_archive_sha256.as_deref() {
            let target = box_.work.join(TOOLCHAIN_DIR);
            fs::create_dir(&target).await?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&target, std::fs::Permissions::from_mode(0o777)).await?;
            }
            archive::unpack(self.blobs.get(hash).await?, target.clone(), true).await?;
            if fs::try_exists(target.join("build")).await? {
                // Constant shell source selects the archive directory; no submission text is interpolated.
                let build: Vec<String> = [
                    "/bin/sh",
                    "-c",
                    "cd \"$1\" && exec ./build",
                    "build",
                    TOOLCHAIN_DIR,
                ]
                .into_iter()
                .map(str::to_owned)
                .collect();
                let (stats, stdout, stderr) = run(&box_, &build, &p.limits, &[]).await?;
                if stats.failure.is_some() {
                    box_.cleanup().await?;
                    return Ok(Outcome {
                        verdict: "internal-error",
                        internal_error: Some("compiler archive build failed".into()),
                        compile_output: Some(format!(
                            "{}{}",
                            String::from_utf8_lossy(&stdout),
                            String::from_utf8_lossy(&stderr)
                        )),
                        ..Outcome::default()
                    });
                }
            }
            ensure!(
                fs::symlink_metadata(target.join("run")).await?.is_file(),
                "compiler archive has no regular run entry"
            );
        }
        let (stats, stdout, stderr) = run(&box_, &p.command, &p.limits, &[]).await?;
        let mut result = stats_outcome(
            &stats,
            match stats.failure {
                None => "accepted",
                Some("internal-error") => "internal-error",
                Some(_) => "compiler-error",
            },
        );
        result.compile_output = Some(format!(
            "{}{}",
            String::from_utf8_lossy(&stdout),
            String::from_utf8_lossy(&stderr)
        ));
        if result.verdict == "accepted"
            && let Some(name) = &p.artifact_name
        {
            let path = box_.work.join(basename(name)?);
            let single = read_regular(&path, p.limits.output_kib).await?;
            let artifact = if p.compile_archive_sha256.is_some() {
                archive::package(box_.work.clone()).await?
            } else {
                single
            };
            result.artifact_key = Some(self.blobs.put(artifact).await?);
        }
        box_.cleanup().await?;
        Ok(result)
    }

    async fn testcase(&self, p: &TaskPayload) -> Result<Outcome> {
        let input = self
            .blobs
            .get(p.input_sha256.as_deref().context("missing input_sha256")?)
            .await?;
        let answer = self
            .blobs
            .get(
                p.answer_sha256
                    .as_deref()
                    .context("missing answer_sha256")?,
            )
            .await?;
        match &p.checker {
            Some(c) if matches!(c.mode, CheckerMode::Interactive) => {
                self.interactive(p, c, input, answer).await
            }
            Some(c) => self.custom(p, c, input, answer).await,
            None => {
                let (stats, stdout, _) = self.contestant(p, &p.limits, &input).await?;
                let verdict = stats.failure.unwrap_or_else(|| {
                    if compare(&stdout, &answer, &p.compare) {
                        "accepted"
                    } else {
                        "wrong-answer"
                    }
                });
                let mut result = stats_outcome(&stats, verdict);
                if verdict != "internal-error" && !p.judge_message_probes.is_empty() {
                    result.judge_message_matches = Some(vec![false; p.judge_message_probes.len()]);
                }
                if verdict == "wrong-answer" {
                    result.output_diff_key = self
                        .store_diagnostic(compare_report(&answer, &stdout))
                        .await?;
                }
                Ok(result)
            }
        }
    }

    async fn stage_contestant(&self, box_: &Session, p: &TaskPayload) -> Result<()> {
        self.blobs.stage(&box_.work, &p.files).await?;
        if let Some(hash) = p.artifact_archive_sha256.as_deref() {
            archive::unpack(self.blobs.get(hash).await?, box_.work.clone(), false).await?;
        }
        self.blobs
            .stage_testcase_files(&box_.work, &p.testcase_files)
            .await
    }

    async fn contestant(
        &self,
        p: &TaskPayload,
        limits: &Limits,
        input: &[u8],
    ) -> Result<(Stats, Vec<u8>, Vec<u8>)> {
        let box_ = self
            .sandbox
            .create(self.contestant_box)
            .await?
            .with_runtime_profile(p.runtime_profile);
        self.stage_contestant(&box_, p).await?;
        let outcome = run(&box_, &p.command, limits, input).await?;
        box_.cleanup().await?;
        Ok(outcome)
    }

    async fn checker(&self, c: &Checker, answer: &Bytes) -> Result<Session> {
        let box_ = self.sandbox.create(self.checker_box).await?;
        self.blobs.stage(&box_.work, &c.files).await?;
        if let Some(command) = &c.build_command {
            let validator_dir = box_.work.join(".validator-assets");
            #[cfg(unix)]
            if fs::try_exists(&validator_dir).await? {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&validator_dir, std::fs::Permissions::from_mode(0o777)).await?;
            }
            let (stats, stdout, stderr) = run(&box_, command, &c.limits, &[]).await?;
            ensure!(
                stats.failure.is_none(),
                "output validator failed to compile: {}{}",
                String::from_utf8_lossy(&stdout),
                String::from_utf8_lossy(&stderr)
            );
        }
        fs::create_dir(box_.work.join(".domjudge")).await?;
        fs::create_dir(box_.work.join(".domjudge/feedback")).await?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(
                box_.work.join(".domjudge/feedback"),
                std::fs::Permissions::from_mode(0o777),
            )
            .await?;
        }
        fs::write(box_.work.join(".domjudge/answer"), answer).await?;
        Ok(box_)
    }

    async fn custom(
        &self,
        p: &TaskPayload,
        c: &Checker,
        mut input: Bytes,
        answer: Bytes,
    ) -> Result<Outcome> {
        let multi = matches!(c.mode, CheckerMode::MultiPass);
        let pass_limit = if multi { c.max_passes } else { 1 };
        ensure!(pass_limit > 0, "multi-pass checker has no run passes");
        let checker = self.checker(c, &answer).await?;
        let checker_cmd = checker_argv(c);
        let next_path = checker.work.join(".domjudge/feedback/nextpass.in");
        let (mut cpu, mut wall, mut mem) = (0u64, 0u64, 0u64);
        let mut verdict = "internal-error";
        let mut diagnostic = None;
        let mut validator_log = String::new();
        let feedback = checker.work.join(".domjudge/feedback");
        let mut quota_exceeded = false;
        for pass in 1..=pass_limit {
            let mut limits = p.limits.clone();
            limits.cpu_ms = p.limits.cpu_ms.saturating_sub(cpu);
            if limits.cpu_ms == 0 {
                verdict = "timelimit";
                break;
            }
            let (stats, output, _) = self.contestant(p, &limits, &input).await?;
            cpu += stats.cpu_ms;
            wall += stats.wall_ms;
            mem = mem.max(stats.mem_kib);
            if let Some(failure) = stats.failure {
                verdict = failure;
                break;
            }
            fs::write(checker.work.join(".domjudge/input"), &input).await?;
            let (checked, checker_out, checker_err, stream_bytes) =
                run_counted(&checker, &checker_cmd, &c.limits, &output, true).await?;
            quota_exceeded = checked.failure != Some("internal-error")
                && validator_output_exceeded(&feedback, stream_bytes, cap(&c.limits)?).await?;
            if (!checker_out.is_empty() || !checker_err.is_empty())
                && validator_log.len() < DIAGNOSTIC_BYTES
            {
                validator_log.push_str(&format!("Pass {pass}:\n"));
                append_excerpt(&mut validator_log, "validator stdout", &checker_out);
                append_excerpt(&mut validator_log, "validator stderr", &checker_err);
            }
            if quota_exceeded {
                verdict = "internal-error";
                diagnostic = Some(VALIDATION_OUTPUT_ERROR.into());
                break;
            }
            verdict = checker_result(&checked);
            if verdict == "internal-error" {
                diagnostic = validator_diagnostic(&checked);
            }
            if !multi {
                break;
            }
            match fs::symlink_metadata(&next_path).await {
                Ok(_) if checked.exit != 42 && checked.failure != Some("internal-error") => {
                    verdict = "internal-error";
                    diagnostic = Some("validator wrote nextpass.in but did not return 42".into());
                    break;
                }
                _ if verdict != "accepted" => break,
                Ok(_) if pass == pass_limit => {
                    verdict = "internal-error";
                    diagnostic = Some(
                        "validator requested a next pass beyond the configured limit".to_owned(),
                    );
                    break;
                }
                Ok(_) => {
                    input = read_regular(&next_path, c.limits.output_kib).await?;
                    fs::remove_file(&next_path).await?;
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
                Err(e) => return Err(e.into()),
            }
        }
        let mut result = Outcome {
            verdict,
            internal_error_scope: diagnostic.as_ref().map(|_| "problem"),
            internal_error: diagnostic,
            cpu_time_ms: Some(cpu),
            wall_time_ms: Some(wall),
            mem_kb: Some(mem),
            ..Outcome::default()
        };
        if quota_exceeded {
            result.validator_log_key = self.store_diagnostic(validator_log).await?;
        } else {
            self.read_feedback(
                &feedback,
                &mut result,
                validator_log,
                &p.judge_message_probes,
            )
            .await?;
        }
        checker.cleanup().await?;
        Ok(result)
    }

    async fn interactive(
        &self,
        p: &TaskPayload,
        c: &Checker,
        input: Bytes,
        answer: Bytes,
    ) -> Result<Outcome> {
        let contestant = self
            .sandbox
            .create(self.contestant_box)
            .await?
            .with_runtime_profile(p.runtime_profile);
        self.stage_contestant(&contestant, p).await?;
        let checker = self.checker(c, &answer).await?;
        fs::write(checker.work.join(".domjudge/input"), &input).await?;
        let metadata = tempfile::tempdir()?;
        let contestant_meta = metadata.path().join("contestant");
        let checker_meta = metadata.path().join("checker");
        let mut program = contestant.spawn(&p.command, &p.limits, &contestant_meta)?;
        let mut validator = checker.spawn_validator(&checker_argv(c), &c.limits, &checker_meta)?;

        let a2b = bridge(
            program.stdout.take().context("contestant stdout")?,
            validator.stdin.take().context("validator stdin")?,
            cap(&p.limits)?,
        );
        let b2a = bridge(
            validator.stdout.take().context("validator stdout")?,
            program.stdin.take().context("contestant stdin")?,
            cap(&c.limits)?,
        );
        let aerr = drain(program.stderr.take().context("contestant stderr")?, 8192);
        let berr = drain(validator.stderr.take().context("validator stderr")?, 8192);
        let wait_a = async { Ok::<_, anyhow::Error>((program.wait().await?, Instant::now())) };
        let wait_b = async { Ok::<_, anyhow::Error>((validator.wait().await?, Instant::now())) };
        let (
            (a, a_over, _),
            (b, b_over, validator_stdout_bytes),
            (_, _, _),
            (validator_stderr, _, validator_stderr_bytes),
            (a_status, a_at),
            (b_status, b_at),
        ) = tokio::try_join!(a2b, b2a, aerr, berr, wait_a, wait_b)?;
        let pstats = Stats::read(&contestant_meta, a_status, a_over).await?;
        let cstats = Stats::read(&checker_meta, b_status, b_over).await?;
        let checked = checker_result(&cstats);
        let feedback = checker.work.join(".domjudge/feedback");
        let quota_exceeded = cstats.failure != Some("internal-error")
            && validator_output_exceeded(
                &feedback,
                validator_stdout_bytes.saturating_add(validator_stderr_bytes),
                cap(&c.limits)?,
            )
            .await?;
        let verdict = if quota_exceeded {
            "internal-error"
        } else if checked == "wrong-answer" && b_at <= a_at {
            checked
        } else {
            pstats.failure.unwrap_or(checked)
        };
        let mut result = stats_outcome(&pstats, verdict);
        if quota_exceeded {
            result.internal_error = Some(VALIDATION_OUTPUT_ERROR.into());
            result.internal_error_scope = Some("problem");
        } else if verdict == "internal-error" && pstats.failure.is_none() {
            result.internal_error = validator_diagnostic(&cstats);
            result.internal_error_scope = result.internal_error.as_ref().map(|_| "problem");
        }
        let mut interaction = String::new();
        append_excerpt(&mut interaction, "contestant → validator (tail)", &a);
        append_excerpt(&mut interaction, "validator → contestant (tail)", &b);
        result.interaction_log_key = self.store_diagnostic(interaction).await?;
        let mut validator_log = String::new();
        append_excerpt(&mut validator_log, "validator stderr", &validator_stderr);
        if quota_exceeded {
            result.validator_log_key = self.store_diagnostic(validator_log).await?;
        } else {
            self.read_feedback(
                &feedback,
                &mut result,
                validator_log,
                &p.judge_message_probes,
            )
            .await?;
        }
        contestant.cleanup().await?;
        checker.cleanup().await?;
        Ok(result)
    }

    async fn store_diagnostic(&self, mut log: String) -> Result<Option<String>> {
        if log.is_empty() {
            return Ok(None);
        }
        if log.len() > DIAGNOSTIC_BYTES {
            const NOTE: &str = "\n[… diagnostic truncated …]";
            let mut cut = DIAGNOSTIC_BYTES - NOTE.len();
            while !log.is_char_boundary(cut) {
                cut -= 1;
            }
            log.truncate(cut);
            log.push_str(NOTE);
        }
        Ok(Some(self.blobs.put(log.into()).await?))
    }

    async fn read_feedback(
        &self,
        dir: &Path,
        result: &mut Outcome,
        mut validator_log: String,
        probes: &[String],
    ) -> Result<()> {
        if result.verdict == "accepted" {
            let scores = async {
                let score = parse_score(optional_feedback(dir, "score.txt", 1).await?, false)?;
                let multiplier = parse_score(
                    optional_feedback(dir, "score_multiplier.txt", 1).await?,
                    true,
                )?;
                ensure!(
                    score.is_none() || multiplier.is_none(),
                    "validator supplied both score and multiplier"
                );
                Ok::<_, anyhow::Error>((score, multiplier))
            }
            .await;
            match scores {
                Ok((score, multiplier)) => {
                    result.score = score;
                    result.score_multiplier = multiplier;
                }
                Err(e) => {
                    result.verdict = "internal-error";
                    result.internal_error_scope = Some("problem");
                    result.internal_error = Some(format!("invalid validator score: {e}"));
                }
            }
        }
        let probes = if result.verdict == "internal-error" {
            &[]
        } else {
            probes
        };
        match read_judge_message(&dir.join("judgemessage.txt"), probes).await {
            Ok((excerpt, matches)) => {
                append_excerpt(&mut validator_log, "validator message", &excerpt);
                result.judge_message_matches = matches;
            }
            Err(err) if probes.is_empty() => return Err(err),
            Err(_) => {} // Missing evidence does not change a completed verdict.
        }
        result.validator_log_key = self.store_diagnostic(validator_log).await?;
        Ok(())
    }
}

fn append_excerpt(dest: &mut String, heading: &str, data: &[u8]) {
    const PART: usize = 8 * 1024;
    if data.is_empty() || dest.len() >= DIAGNOSTIC_BYTES {
        return;
    }
    dest.push_str(heading);
    dest.push_str(":\n");
    dest.push_str(&String::from_utf8_lossy(&data[..data.len().min(PART)]));
    if data.len() > PART {
        dest.push_str("\n[… excerpt truncated …]");
    }
    dest.push('\n');
}

fn compare_report(expected: &[u8], actual: &[u8]) -> String {
    let offset = expected
        .iter()
        .zip(actual)
        .position(|(a, b)| a != b)
        .unwrap_or(expected.len().min(actual.len()));
    let line = expected[..offset]
        .iter()
        .filter(|&&byte| byte == b'\n')
        .count()
        + 1;
    let start = offset.saturating_sub(256);
    let mut log = format!(
        "First raw difference: byte {offset} (zero-based), expected line {line}.\nExpected {} bytes; contestant produced {} bytes.\n",
        expected.len(),
        actual.len()
    );
    append_excerpt(&mut log, "expected", &expected[start..]);
    append_excerpt(&mut log, "contestant output", &actual[start..]);
    log
}

// The final regular file is the only evidence. The historical diagnostic
// excerpt comes from this same open file; stdout and stderr are separate.
async fn read_judge_message(
    path: &Path,
    probes: &[String],
) -> Result<(Vec<u8>, Option<Vec<bool>>)> {
    let mut matches = (!probes.is_empty()).then(|| vec![false; probes.len()]);
    match fs::symlink_metadata(path).await {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return Ok((Vec::new(), matches)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((Vec::new(), matches)),
        Err(e) => return Err(e.into()),
    }
    let mut file = fs::File::open(path).await?;
    let mut excerpt = Vec::new();
    (&mut file).take(8193).read_to_end(&mut excerpt).await?;
    if let Some(matches) = &mut matches {
        let overlap = probes
            .iter()
            .map(String::len)
            .max()
            .unwrap_or(0)
            .saturating_sub(1);
        let mut pending = excerpt.clone();
        let mut buf = vec![0; 8192];
        loop {
            for (probe, found) in probes.iter().zip(matches.iter_mut()) {
                *found |= probe.is_empty()
                    || (!*found
                        && pending
                            .windows(probe.len())
                            .any(|part| part == probe.as_bytes()));
            }
            if matches.iter().all(|found| *found) {
                break;
            }
            let discard = pending.len().saturating_sub(overlap);
            pending.drain(..discard);
            let n = match file.read(&mut buf).await {
                Ok(n) => n,
                Err(_) => return Ok((excerpt, None)),
            };
            if n == 0 {
                break;
            }
            pending.extend_from_slice(&buf[..n]);
        }
    }
    Ok((excerpt, matches))
}

async fn optional_feedback(dir: &Path, name: &str, kib: usize) -> Result<Option<Bytes>> {
    let path = dir.join(name);
    match fs::symlink_metadata(&path).await {
        Ok(_) => Ok(Some(read_regular(&path, kib).await?)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn parse_score(bytes: Option<Bytes>, multiplier: bool) -> Result<Option<f64>> {
    let Some(bytes) = bytes else { return Ok(None) };
    let score = std::str::from_utf8(&bytes)?.trim().parse::<f64>()?;
    ensure!(
        score.is_finite() && score >= 0.0 && (!multiplier || score <= 1.0),
        "score out of range"
    );
    Ok(Some(score))
}

fn cap(l: &Limits) -> Result<usize> {
    l.output_kib
        .checked_mul(1024)
        .context("output limit overflow")
}

async fn read_regular(path: &Path, kib: usize) -> Result<Bytes> {
    let metadata = fs::symlink_metadata(path).await?;
    ensure!(
        metadata.is_file() && metadata.len() <= kib as u64 * 1024,
        "sandbox artifact is not a regular file within the configured limit"
    );
    Ok(fs::read(path).await?.into())
}

fn checker_argv(c: &Checker) -> Vec<String> {
    let mut cmd = c.command.clone();
    cmd.extend([".domjudge/input", ".domjudge/answer", ".domjudge/feedback"].map(String::from));
    cmd.extend(c.args.iter().cloned());
    cmd
}

async fn run(
    box_: &Session,
    argv: &[String],
    l: &Limits,
    input: &[u8],
) -> Result<(Stats, Vec<u8>, Vec<u8>)> {
    let (stats, output, errors, _) = run_counted(box_, argv, l, input, false).await?;
    Ok((stats, output, errors))
}

async fn run_counted(
    box_: &Session,
    argv: &[String],
    l: &Limits,
    input: &[u8],
    validator: bool,
) -> Result<(Stats, Vec<u8>, Vec<u8>, usize)> {
    let temp = tempfile::tempdir()?;
    let metadata = temp.path().join("meta");
    let mut child = if validator {
        box_.spawn_validator(argv, l, &metadata)?
    } else {
        box_.spawn(argv, l, &metadata)?
    };
    let stdin = child.stdin.take().context("stdin pipe")?;
    let stdout = child.stdout.take().context("stdout pipe")?;
    let stderr = child.stderr.take().context("stderr pipe")?;
    let wait = async { Ok::<_, anyhow::Error>(child.wait().await?) };
    let (_, (out, overflow, stdout_bytes), (err, _, stderr_bytes), status) = tokio::try_join!(
        feed(stdin, input),
        drain(stdout, cap(l)?),
        drain(stderr, cap(l)?),
        wait
    )?;
    Ok((
        Stats::read(&metadata, status, overflow).await?,
        out,
        err,
        stdout_bytes.saturating_add(stderr_bytes),
    ))
}

fn checker_result(s: &Stats) -> &'static str {
    match (s.failure, s.exit) {
        (None | Some("run-error"), 42) => "accepted",
        (None | Some("run-error"), 43) => "wrong-answer",
        _ => "internal-error",
    }
}

fn validator_diagnostic(s: &Stats) -> Option<String> {
    match (s.failure, s.exit) {
        (None | Some("run-error"), code) if !matches!(code, 42 | 43) => {
            Some(format!("unsupported validator exit code {code}"))
        }
        (Some("timelimit" | "memory-limit" | "output-limit"), _) => {
            Some(format!("validator exceeded limits: {}", s.failure.unwrap()))
        }
        _ => None,
    }
}

fn stats_outcome(stats: &Stats, verdict: &'static str) -> Outcome {
    Outcome {
        verdict,
        cpu_time_ms: Some(stats.cpu_ms),
        wall_time_ms: Some(stats.wall_ms),
        mem_kb: Some(stats.mem_kib),
        ..Outcome::default()
    }
}

// DOMjudge's C-locale isspace and ICPC 2025-09 both include vertical tab.
fn compare_whitespace(byte: &u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

fn compare(output: &[u8], expected: &[u8], options: &CompareOptions) -> bool {
    let equal_token = |a: &[u8], b: &[u8]| {
        if (options.case_sensitive && a == b)
            || (!options.case_sensitive && a.eq_ignore_ascii_case(b))
        {
            return true;
        }
        if options.float_absolute.is_none() && options.float_relative.is_none() {
            return false;
        }
        let parse = |s| {
            std::str::from_utf8(s)
                .ok()?
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
        };
        match (parse(a), parse(b)) {
            (Some(actual), Some(reference)) => {
                let delta = (actual - reference).abs();
                options.float_absolute.is_some_and(|eps| delta <= eps)
                    || options
                        .float_relative
                        .is_some_and(|eps| delta <= eps * reference.abs())
            }
            _ => false,
        }
    };
    if options.space_sensitive {
        if options.float_absolute.is_none() && options.float_relative.is_none() {
            return equal_token(output, expected);
        }
        let split_runs = |is_space: bool| {
            move |p: &[u8]| p.first().is_some_and(|c| compare_whitespace(c) == is_space)
        };
        let mut actual = output.chunk_by(|a, b| compare_whitespace(a) == compare_whitespace(b));
        let mut reference =
            expected.chunk_by(|a, b| compare_whitespace(a) == compare_whitespace(b));
        loop {
            match (actual.next(), reference.next()) {
                (None, None) => return true,
                (Some(a), Some(b)) if split_runs(true)(a) && split_runs(true)(b) && a == b => {}
                (Some(a), Some(b))
                    if split_runs(false)(a) && split_runs(false)(b) && equal_token(a, b) => {}
                _ => return false,
            }
        }
    }
    let actual = output.split(compare_whitespace).filter(|x| !x.is_empty());
    let reference = expected.split(compare_whitespace).filter(|x| !x.is_empty());
    let mut paired = actual.zip(reference);
    paired.all(|(a, b)| equal_token(a, b))
        && output
            .split(compare_whitespace)
            .filter(|x| !x.is_empty())
            .count()
            == expected
                .split(compare_whitespace)
                .filter(|x| !x.is_empty())
                .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn judge_message_probes_match_raw_bytes_across_the_excerpt_boundary() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("judgemessage.txt");
        let probes = ["CaseNeedle", "caseneedle", ""].map(String::from);
        let (_, missing) = read_judge_message(&path, &probes).await.unwrap();
        assert_eq!(missing, Some(vec![false, false, false]));
        let mut raw = vec![0xff; 8191];
        raw.extend_from_slice(b"CaseNeedle");
        fs::write(&path, &raw).await.unwrap();
        let (excerpt, matches) = read_judge_message(&path, &probes).await.unwrap();
        assert_eq!(excerpt, raw[..8193]);
        assert_eq!(matches, Some(vec![true, false, true]));
        let (same_excerpt, no_probes) = read_judge_message(&path, &[]).await.unwrap();
        assert_eq!(same_excerpt, excerpt);
        assert_eq!(no_probes, None);
    }

    #[test]
    fn compare_uses_all_six_contest_whitespace_bytes() {
        let default = CompareOptions::default();
        for separator in [b' ', b'\t', b'\n', b'\r', 0x0b, 0x0c] {
            assert!(compare(
                &[separator, b'A', separator, b'B', separator],
                b"a b",
                &default
            ));
        }
        assert!(!compare(b"alpha\x0bbeta", b"alphabeta", &default));

        let strict_numeric = CompareOptions {
            space_sensitive: true,
            float_absolute: Some(0.01),
            ..CompareOptions::default()
        };
        assert!(compare(b"a\x0b0.996", b"a\x0b1", &strict_numeric));
        assert!(!compare(b"a\x0b0.996", b"a\t1", &strict_numeric));
    }

    #[test]
    fn compare_counts_tokens_and_honors_numeric_tolerance() {
        let opts = CompareOptions {
            float_absolute: Some(0.01),
            ..CompareOptions::default()
        };
        assert!(compare(b"Result   0.996\n", b"result 1", &opts));
        assert!(!compare(b"result 0.97", b"result 1", &opts));
        assert!(!compare(b"result 1 extra", b"result 1", &opts));
        let strict = CompareOptions {
            space_sensitive: true,
            ..opts
        };
        assert!(compare(b"result 0.996\n", b"result 1\n", &strict));
        assert!(!compare(b"result 0.996 ", b"result 1\n", &strict));
    }
}
