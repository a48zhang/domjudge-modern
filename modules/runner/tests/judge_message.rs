use bytes::Bytes;
use domjudge_runner::{
    Blobs, Checker, CheckerMode, CompareOptions, FileSpec, Limits, Runner, Sandbox, TaskKind,
    TaskPayload,
};
use object_store::memory::InMemory;
use std::{env, path::PathBuf, sync::Arc};

const VALIDATOR: &str = r#"#!/bin/sh
set -eu
printf '%s\n' OnlyStdout
printf '%s\n' OnlyStderr >&2
IFS= read -r reply
[ "$reply" = 42 ]
case "$4" in
    missing) ;;
    multi)
        IFS= read -r pass < "$1"
        if [ "$pass" = first ]; then
            printf '%s\n' FirstPass > "$3/judgemessage.txt"
            printf '%s\n' second > "$3/nextpass.in"
        else
            printf '%8191s%s\n' " " CaseNeedle >> "$3/judgemessage.txt"
        fi
        ;;
    *) printf '%8191s%s\n' " " CaseNeedle > "$3/judgemessage.txt" ;;
esac
exit 42
"#;

#[tokio::test]
#[ignore = "requires a dedicated judgehost with real isolate and cgroups v2"]
async fn literal_judge_message_matches_use_only_final_feedback() {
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
    let validator = blobs
        .put(Bytes::from_static(VALIDATOR.as_bytes()))
        .await
        .unwrap();
    let input = blobs.put(Bytes::from_static(b"first\n")).await.unwrap();
    let answer = blobs.put(Bytes::from_static(b"42\n")).await.unwrap();
    let limits = Limits {
        cpu_ms: 3_000,
        wall_ms: 10_000,
        memory_kib: 64 * 1024,
        output_kib: 16,
        processes: 8,
    };
    let mut payload = TaskPayload {
        command: vec!["/bin/sh".into(), "-c".into(), "printf '42\n'".into()],
        runtime_profile: None,
        files: vec![],
        judge_message_probes: [
            "CaseNeedle",
            "caseneedle",
            "OnlyStdout",
            "OnlyStderr",
            "",
            "FirstPass",
        ]
        .map(String::from)
        .into(),
        testcase_files: vec![],
        limits: limits.clone(),
        artifact_name: None,
        compile_archive_sha256: None,
        artifact_archive_sha256: None,
        input_sha256: Some(input),
        answer_sha256: Some(answer),
        checker: Some(Checker {
            command: vec!["./validator".into()],
            build_command: None,
            args: vec![String::new()],
            files: vec![FileSpec {
                name: "validator".into(),
                sha256: validator,
                executable: true,
            }],
            limits,
            mode: CheckerMode::Custom,
            max_passes: 2,
        }),
        compare: CompareOptions::default(),
    };
    for (mode, argument, expected) in [
        (
            CheckerMode::Custom,
            "batch",
            [true, false, false, false, true, false],
        ),
        (
            CheckerMode::Interactive,
            "interactive",
            [true, false, false, false, true, false],
        ),
        (
            CheckerMode::MultiPass,
            "multi",
            [true, false, false, false, true, true],
        ),
        (CheckerMode::Custom, "missing", [false; 6]),
    ] {
        let checker = payload.checker.as_mut().unwrap();
        checker.mode = mode;
        checker.args[0] = argument.into();
        payload.command[2] = if argument == "interactive" {
            r#"IFS= read -r prompt; [ "$prompt" = OnlyStdout ]; printf '42\n'"#.into()
        } else {
            "printf '42\n'".into()
        };
        let result = runner.execute(TaskKind::Testcase, &payload).await.unwrap();
        assert_eq!(result.verdict, "accepted", "{result:?}");
        assert_eq!(
            result.judge_message_matches.as_deref(),
            Some(expected.as_slice())
        );
        println!("JUDGE_MESSAGE {argument} {expected:?}");
    }
}
