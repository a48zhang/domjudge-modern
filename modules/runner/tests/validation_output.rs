use bytes::Bytes;
use domjudge_runner::{
    Blobs, Checker, CheckerMode, CompareOptions, FileSpec, Limits, Runner, Sandbox, TaskKind,
    TaskPayload,
};
use object_store::memory::InMemory;
use std::{env, path::PathBuf, sync::Arc};

// Each channel stays below 32 KiB; the stderr size exceeds the interactive
// excerpt buffer, and stdout exceeds the transcript tail.
const CHECKER: &str = r#"#!/bin/sh
set -eu
if [ "$4" = interactive ]; then
    printf '%12287s\n' prompt
fi
IFS= read -r reply
[ "$reply" = 42 ]
if [ "$4" = batch ]; then
    printf '%12288s' out
fi
printf '%12288s' err >&2
printf '%s' 0.5 > "$3/score.txt"
printf '%s' 'team comment!!!' > "$3/teammessage.txt"
printf "%${5}s" feedback > "$3/judgemessage.txt"
exit 42
"#;

#[tokio::test]
#[ignore = "requires a dedicated judgehost with real isolate and cgroups v2"]
async fn aggregate_validator_output_applies_to_batch_and_interactive() {
    assert_eq!(env::var("DOJ_RUN_ISOLATE_SMOKE").as_deref(), Ok("1"));
    let base = env::var("DOJ_BOX_ID_BASE")
        .expect("reserve two unused isolate box IDs")
        .parse::<u32>()
        .unwrap();
    let cache = tempfile::tempdir().unwrap();
    let blobs = Blobs::new(
        Arc::new(InMemory::new()),
        "fixture".into(),
        cache.path().into(),
        1024 * 1024,
    );
    let runner = Runner {
        sandbox: Sandbox::new(
            PathBuf::from(env::var("DOJ_ISOLATE").unwrap_or_else(|_| "isolate".into())),
            false,
            None,
        ),
        blobs: blobs.clone(),
        contestant_box: base,
        checker_box: base + 1,
    };
    let checker = blobs
        .put(Bytes::from_static(CHECKER.as_bytes()))
        .await
        .unwrap();
    let input = blobs.put(Bytes::from_static(b"value:20\n")).await.unwrap();
    let answer = blobs.put(Bytes::from_static(b"42\n")).await.unwrap();
    let limits = Limits {
        cpu_ms: 3_000,
        wall_ms: 10_000,
        memory_kib: 64 * 1024,
        output_kib: 16,
        processes: 8,
    };
    let mut payload = TaskPayload {
        command: vec!["/bin/sh".into(), "-c".into(), String::new()],
        runtime_profile: None,
        files: vec![],
        limits: limits.clone(),
        judge_message_probes: vec![],
        testcase_files: vec![],
        artifact_name: None,
        compile_archive_sha256: None,
        artifact_archive_sha256: None,
        input_sha256: Some(input),
        answer_sha256: Some(answer),
        checker: Some(Checker {
            command: vec!["./validator".into()],
            build_command: None,
            args: vec![String::new(), String::new()],
            files: vec![FileSpec {
                name: "validator".into(),
                sha256: checker,
                executable: true,
            }],
            limits: Limits {
                output_kib: 32,
                ..limits
            },
            mode: CheckerMode::Custom,
            max_passes: 1,
        }),
        compare: CompareOptions::default(),
    };
    // stdout/stderr 12 KiB each, score plus message 18 B; the boundary
    // cases produce exactly 32 KiB and exactly 32 KiB + 1 respectively.
    for mode in [CheckerMode::Custom, CheckerMode::Interactive] {
        let interactive = matches!(mode, CheckerMode::Interactive);
        let mode_name = if interactive { "interactive" } else { "batch" };
        let command = if interactive {
            "IFS= read -r prompt; printf '42\n'"
        } else {
            "printf '42\n'"
        };
        payload.command[2] = command.into();
        let checker = payload.checker.as_mut().unwrap();
        checker.mode = mode;
        checker.args[0] = mode_name.into();
        for (file_size, verdict) in [(8174, "accepted"), (8175, "internal-error")] {
            payload.checker.as_mut().unwrap().args[1] = file_size.to_string();
            let outcome = runner.execute(TaskKind::Testcase, &payload).await.unwrap();
            assert_eq!(outcome.verdict, verdict, "{outcome:?}");
            if verdict == "accepted" {
                assert_eq!(outcome.score, Some(0.5));
            } else {
                assert_eq!(outcome.internal_error_scope, Some("problem"));
                assert_eq!(
                    outcome.internal_error.as_deref(),
                    Some("validator exceeded aggregate output limit")
                );
                assert_eq!(outcome.score, None);
            }
            println!("VALIDATION_OUTPUT {mode_name} feedback={file_size} {verdict}");
        }
    }
}
