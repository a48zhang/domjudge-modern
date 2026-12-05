use bytes::Bytes;
use domjudge_runner::{
    Blobs, Checker, CheckerMode, CompareOptions, FileSpec, Limits, Runner, Sandbox, TaskKind,
    TaskPayload,
};
use object_store::memory::InMemory;
use std::{env, path::PathBuf, sync::Arc};

#[tokio::test]
#[ignore = "requires isolate 2.7, cgroups v2 and the trusted original DOMjudge 9.0.2 compare ELF"]
async fn original_stock_comparator_uses_legacy_numeric_semantics_in_checker_box() {
    assert_eq!(env::var("DOJ_RUN_ISOLATE_SMOKE").as_deref(), Ok("1"));
    let executable = env::var_os("DJ_STOCK_COMPARE_ELF")
        .expect("supply only an ELF built from the trusted pinned DOMjudge 9.0.2 compare.cc");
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
    let binary = std::fs::read(executable).unwrap();
    assert!(binary.starts_with(b"\x7fELF"), "expected a Linux ELF");
    let hash = blobs.put(binary.into()).await.unwrap();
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
        judge_message_probes: vec![],
        testcase_files: vec![],
        limits: limits.clone(),
        artifact_name: None,
        compile_archive_sha256: None,
        artifact_archive_sha256: None,
        input_sha256: Some(blobs.put(Bytes::new()).await.unwrap()),
        answer_sha256: None,
        checker: Some(Checker {
            mode: CheckerMode::Custom,
            command: vec!["./.validator-assets/run".into()],
            files: vec![FileSpec {
                name: ".validator-assets/run".into(),
                sha256: hash,
                executable: true,
            }],
            build_command: None,
            args: vec!["float_absolute_tolerance".into(), String::new()],
            limits,
            max_passes: 1,
        }),
        // A configured checker must determine the decision, even with default Rust flags.
        compare: CompareOptions::default(),
    };

    for (case, contestant, answer, tolerance, expected) in [
        ("infinity-spelling", "+inf", "infinity\n", "0", "accepted"),
        ("nan-payload", "nan(1)", "nan\n", "0", "accepted"),
        (
            "integer-boundary",
            "9007199254740992",
            "9007199254740993\n",
            "0",
            "wrong-answer",
        ),
        ("ordinary-in-range", "0.996", "1\n", "0.01", "accepted"),
        (
            "ordinary-out-of-range",
            "1.02",
            "1\n",
            "0.01",
            "wrong-answer",
        ),
    ] {
        payload.command[2] = format!("printf '%s\\n' '{contestant}'");
        payload.answer_sha256 = Some(
            blobs
                .put(Bytes::from_static(answer.as_bytes()))
                .await
                .unwrap(),
        );
        payload.checker.as_mut().unwrap().args[1] = tolerance.into();
        let outcome = runner.execute(TaskKind::Testcase, &payload).await.unwrap();
        assert_eq!(outcome.verdict, expected, "{case}: {outcome:?}");
        if expected == "wrong-answer" {
            let log = blobs
                .get(outcome.validator_log_key.as_deref().unwrap())
                .await
                .unwrap();
            assert!(
                std::str::from_utf8(&log)
                    .unwrap()
                    .contains("Too large difference.")
            );
        }
        println!("STOCK_COMPARE {case} {expected}");
    }
}
