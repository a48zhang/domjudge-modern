use bytes::Bytes;
use domjudge_runner::{
    Blobs, Checker, CheckerMode, CompareOptions, FileSpec, Limits, Runner, Sandbox, TaskKind,
    TaskPayload,
};
use object_store::memory::InMemory;
use std::{env, path::PathBuf, sync::Arc};

// A registered legacy DOMjudge runjury: positional stdin/stdout validator ABI,
// not a legacy judgehost wrapper or an entry that launches the contestant.
const RUNJURY: &str = r#"#!/bin/sh
set -eu
[ "$4" = registry-runjury-v1 ]
IFS= read -r prompt < "$1"
IFS= read -r expected < "$2"
printf '%s\n' "$prompt"
IFS= read -r reply
if [ "$reply" = "$expected" ]; then
    printf 'registry accepted: %s\n' "$reply" > "$3/judgemessage.txt"
    exit 42
fi
printf 'registry rejected: %s\n' "$reply" > "$3/judgemessage.txt"
exit 43
"#;

#[tokio::test]
#[ignore = "requires a dedicated judgehost with real isolate and cgroups v2"]
async fn registry_runjury_can_accept_and_reject_through_two_isolate_boxes() {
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
    let runjury = blobs.put(Bytes::from_static(RUNJURY.as_bytes())).await.unwrap();
    let input = blobs.put(Bytes::from_static(b"value:20\n")).await.unwrap();
    let answer = blobs.put(Bytes::from_static(b"42\n")).await.unwrap();
    let limits = Limits {
        cpu_ms: 3_000,
        wall_ms: 10_000,
        memory_kib: 64 * 1024,
        output_kib: 16,
        processes: 8,
    };
    // Exact asset path and checker mode emitted by the registry-only
    // special_run normalization and the judging scheduler.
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
            command: vec!["./.validator-assets/run".into()],
            build_command: None,
            args: vec!["registry-runjury-v1".into()],
            files: vec![FileSpec {
                name: ".validator-assets/run".into(),
                sha256: runjury,
                executable: true,
            }],
            limits,
            mode: CheckerMode::Interactive,
            max_passes: 1,
        }),
        compare: CompareOptions::default(),
    };
    for (offset, response, verdict, feedback) in [
        (22, "42", "accepted", "registry accepted: 42"),
        (23, "43", "wrong-answer", "registry rejected: 43"),
    ] {
        payload.command[2] = format!(
            "IFS= read -r prompt; [ \"$prompt\" = value:20 ] || exit 1; printf '%s\\n' \"$((${{prompt#value:}} + {offset}))\""
        );
        let outcome = runner.execute(TaskKind::Testcase, &payload).await.unwrap();
        assert_eq!(outcome.verdict, verdict, "{outcome:?}");
        let trace = blobs.get(outcome.interaction_log_key.as_deref().unwrap()).await.unwrap();
        let trace = std::str::from_utf8(&trace).unwrap();
        assert!(trace.contains(response) && trace.contains("value:20"), "{trace}");
        let feedback_log = blobs.get(outcome.validator_log_key.as_deref().unwrap()).await.unwrap();
        assert!(std::str::from_utf8(&feedback_log).unwrap().contains(feedback));
        println!("LEGACY_RUNJURY_ISOLATE {verdict}: {feedback}");
    }
}
