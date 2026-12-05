use bytes::Bytes;
use domjudge_runner::{
    Blobs, Checker, CheckerMode, CompareOptions, FileSpec, Limits, Runner, Sandbox, TaskKind,
    TaskPayload,
};
use object_store::memory::InMemory;
use std::{env, path::PathBuf, sync::Arc};

fn program(source: &str) -> Vec<String> {
    ["/usr/bin/python3", "-c", source]
        .map(String::from)
        .to_vec()
}

fn checker(mode: CheckerMode, source: &str, limits: &Limits, passes: u32) -> Checker {
    Checker {
        command: program(source),
        build_command: None,
        args: Vec::new(),
        files: Vec::new(),
        limits: limits.clone(),
        mode,
        max_passes: passes,
    }
}

#[tokio::test]
#[ignore = "explicit judgehost acceptance; requires ioi/isolate, cgroups v2 and /usr/bin/python3"]
async fn real_isolate_handles_contest_limits_and_checker_protocols() {
    assert_eq!(
        env::var("DOJ_RUN_ISOLATE_SMOKE").as_deref(),
        Ok("1"),
        "set DOJ_RUN_ISOLATE_SMOKE=1 on the dedicated judgehost"
    );
    let base = env::var("DOJ_BOX_ID_BASE")
        .expect("reserve unused isolate box IDs")
        .parse::<u32>()
        .expect("numeric isolate box ID");
    let sandbox = Sandbox::new(
        PathBuf::from(env::var("DOJ_ISOLATE").unwrap_or_else(|_| "isolate".into())),
        env::var("DOJ_ISOLATE_CG_TIMING").as_deref() == Ok("1"),
        env::var("DOJ_CPUSET").ok(),
    );

    let cache = tempfile::tempdir().unwrap();
    let blobs = Blobs::new(
        Arc::new(InMemory::new()),
        "fixture".into(),
        cache.path().into(),
        1024 * 1024,
    );
    let runner = Runner {
        blobs: blobs.clone(),
        sandbox,
        contestant_box: base,
        checker_box: base.checked_add(1).expect("checker box ID"),
    };
    let input = blobs.put(Bytes::from_static(b"20\n")).await.unwrap();
    let answer = blobs.put(Bytes::from_static(b"42\n")).await.unwrap();
    let limits = Limits {
        cpu_ms: 3000,
        wall_ms: 10000,
        memory_kib: 131072,
        output_kib: 256,
        processes: 4,
    };
    let mut payload = TaskPayload {
        runtime_profile: None,
        command: program("while True: pass"),
        files: Vec::new(),
        limits: Limits {
            cpu_ms: 250,
            wall_ms: 3000,
            ..limits.clone()
        },
        judge_message_probes: vec![],
        testcase_files: vec![],
        artifact_name: None,
        compile_archive_sha256: None,
        artifact_archive_sha256: None,
        input_sha256: Some(input),
        answer_sha256: Some(answer),
        checker: None,
        compare: CompareOptions::default(),
    };

    let overtime = runner
        .execute(TaskKind::Testcase, &payload)
        .await
        .expect("time limit verdict");
    assert_eq!(overtime.verdict, "timelimit", "{overtime:?}");
    assert!(overtime.cpu_time_ms.unwrap_or(0) >= 200, "{overtime:?}");

    // A bounded, written allocation well above the fixture's memory allowance.
    payload.command = program("data = bytearray(96 * 1024 * 1024); data[0] = 1; print(data[-1])");
    payload.limits = Limits {
        memory_kib: 32768,
        ..limits.clone()
    };
    let memory = runner
        .execute(TaskKind::Testcase, &payload)
        .await
        .expect("memory limit verdict");
    assert_eq!(memory.verdict, "memory-limit", "{memory:?}");

    payload.limits = limits.clone();
    payload.command = program("print(int(input()) + 25, flush=True)");
    payload.checker = Some(checker(
        CheckerMode::Interactive,
        "import sys; print(17, flush=True); sys.exit(42 if int(input()) == 42 else 43)",
        &limits,
        1,
    ));
    let interactive = runner
        .execute(TaskKind::Testcase, &payload)
        .await
        .expect("interactive verdict");
    assert_eq!(interactive.verdict, "accepted", "{interactive:?}");

    payload.command = program("print(int(input()) + 1)");
    payload.checker = Some(checker(
        CheckerMode::MultiPass,
        r#"
import pathlib, sys
feedback = pathlib.Path(sys.argv[3])
number = int(input())
mark = feedback / "pass_marker"
if not mark.exists() and number == 21:
    mark.write_text("pass 1")
    (feedback / "nextpass.in").write_text("41\n")
    sys.exit(42)
if mark.exists() and number == 42:
    (feedback / "score_multiplier.txt").write_text("0.5\n")
    sys.exit(42)
sys.exit(43)
"#,
        &limits,
        2,
    ));
    let multipass = runner
        .execute(TaskKind::Testcase, &payload)
        .await
        .expect("multi-pass verdict");
    assert_eq!(multipass.verdict, "accepted", "{multipass:?}");
    assert_eq!(multipass.score_multiplier, Some(0.5), "{multipass:?}");
}

#[tokio::test]
#[ignore = "explicit judgehost acceptance; requires ioi/isolate and cgroups v2"]
async fn multipass_rejects_a_next_pass_request_from_wrong_answer_validator() {
    assert_eq!(env::var("DOJ_RUN_ISOLATE_SMOKE").as_deref(), Ok("1"));
    let base = env::var("DOJ_BOX_ID_BASE").unwrap().parse::<u32>().unwrap();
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
    let limits = Limits {
        cpu_ms: 1000,
        wall_ms: 5000,
        memory_kib: 65536,
        output_kib: 16,
        processes: 4,
    };
    let input = blobs.put(Bytes::from_static(b"first\n")).await.unwrap();
    let mut payload = TaskPayload {
        runtime_profile: None,
        command: [
            "/bin/sh",
            "-c",
            "IFS= read -r text; printf '%s\\n' \"$text\"",
        ]
        .map(String::from)
        .into(),
        files: vec![],
        judge_message_probes: vec![],
        testcase_files: vec![],
        limits: limits.clone(),
        artifact_name: None,
        compile_archive_sha256: None,
        artifact_archive_sha256: None,
        input_sha256: Some(input.clone()),
        answer_sha256: Some(input),
        checker: Some(Checker {
            command: ["/bin/sh", "-c", "", "validator"].map(String::from).into(),
            build_command: None,
            args: vec![],
            files: vec![],
            limits,
            mode: CheckerMode::MultiPass,
            max_passes: 2,
        }),
        compare: CompareOptions::default(),
    };
    for (script, verdict, error_scope) in [
        (r#"exit 43"#, "wrong-answer", None),
        (
            r#"printf 'second\n' > "$3/nextpass.in"; exit 43"#,
            "internal-error",
            Some("problem"),
        ),
        (
            r#"IFS= read -r line; if [ "$line" = first ]; then
               printf 'second\n' > "$3/nextpass.in"; exit 42
           fi; [ "$line" = second ] && exit 42; exit 43"#,
            "accepted",
            None,
        ),
    ] {
        payload.checker.as_mut().unwrap().command[2] = script.into();
        let outcome = runner.execute(TaskKind::Testcase, &payload).await.unwrap();
        assert_eq!(outcome.verdict, verdict, "{outcome:?}");
        assert_eq!(outcome.internal_error_scope, error_scope, "{outcome:?}");
        println!("MULTIPASS_NEXT_REQUEST {verdict}");
    }
}

#[tokio::test]
#[ignore = "explicit judgehost acceptance; requires ioi/isolate and cgroups v2"]
async fn legacy_comparator_with_domjudge_abi() {
    assert_eq!(env::var("DOJ_RUN_ISOLATE_SMOKE").as_deref(), Ok("1"));
    let base: u32 = env::var("DOJ_BOX_ID_BASE").unwrap().parse().unwrap();
    let sandbox = Sandbox::new(
        PathBuf::from(env::var("DOJ_ISOLATE").unwrap_or_else(|_| "isolate".into())),
        env::var("DOJ_ISOLATE_CG_TIMING").as_deref() == Ok("1"),
        env::var("DOJ_CPUSET").ok(),
    );
    let cache = tempfile::tempdir().unwrap();
    let blobs = Blobs::new(
        Arc::new(InMemory::new()),
        "fixture".into(),
        cache.path().into(),
        1024 * 1024,
    );
    let runner = Runner {
        blobs: blobs.clone(),
        sandbox,
        contestant_box: base,
        checker_box: base + 1,
    };
    let limits = Limits {
        cpu_ms: 3000,
        wall_ms: 10000,
        memory_kib: 131072,
        output_kib: 256,
        processes: 4,
    };
    // Named legacy archives are materialized as executable comparator files.
    // This accepts a deliberate difference from the expected output using the
    // same input / answer / feedback / flags and stdin ABI as DOMjudge.
    let run = blobs
        .put(Bytes::from_static(
            br#"#!/bin/sh
read input < "$1"
read answer < "$2"
read contestant
[ "$input:$answer:$contestant:$4" = '20:42:17:allow-17' ] || exit 43
printf 'legacy comparator ran\n' > "$3/judgemessage.txt"
exit 42
"#,
        ))
        .await
        .unwrap();

    let payload = TaskPayload {
        runtime_profile: None,
        command: ["/bin/sh", "-c", "echo 17"].map(String::from).to_vec(),
        files: vec![],
        limits: limits.clone(),
        judge_message_probes: vec![],
        testcase_files: vec![],
        artifact_name: None,
        compile_archive_sha256: None,
        artifact_archive_sha256: None,
        input_sha256: Some(blobs.put(Bytes::from_static(b"20\n")).await.unwrap()),
        answer_sha256: Some(blobs.put(Bytes::from_static(b"42\n")).await.unwrap()),
        checker: Some(Checker {
            command: vec!["./.validator-assets/run".into()],
            build_command: None,
            args: vec!["allow-17".into()],
            files: vec![FileSpec {
                name: ".validator-assets/run".into(),
                sha256: run,
                executable: true,
            }],
            limits: limits.clone(),
            mode: CheckerMode::Custom,
            max_passes: 1,
        }),
        compare: CompareOptions::default(),
    };
    let legacy = runner
        .execute(TaskKind::Testcase, &payload)
        .await
        .expect("legacy comparator verdict");
    assert_eq!(legacy.verdict, "accepted", "{legacy:?}");
    println!("LEGACY_COMPARATOR_ISOLATE_ACCEPTED");
}
