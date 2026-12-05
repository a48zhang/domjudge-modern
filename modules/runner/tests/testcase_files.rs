use bytes::Bytes;
use domjudge_runner::{
    Blobs, Checker, CheckerMode, CompareOptions, FileSpec, Limits, Runner, Sandbox, TaskKind,
    TaskPayload,
};
use object_store::memory::InMemory;
use std::{
    env,
    io::{Cursor, Write},
    path::PathBuf,
    sync::Arc,
};
use zip::{ZipWriter, write::SimpleFileOptions};

const CONTESTANT: &str = r#"#!/bin/sh
set -eu
[ "$#" -eq 2 ]
[ "$1" = 'contestant ; space' ] && [ "$2" = '' ] || exit 1
IFS= read -r artifact < compiled.txt
IFS= read -r ordinary < normal.txt
if [ -f nested/case.txt ]; then
    IFS= read -r bonus < nested/case.txt
else
    bonus=absent
fi
printf '%s:%s:%s\n' "$artifact" "$ordinary" "$bonus"
"#;

const CHECKER: &str = r#"#!/bin/sh
set -eu
[ "$#" -eq 5 ]
[ "$4" = 'validator * space' ] && [ "$5" = '' ] || exit 1
[ ! -e compiled.txt ] && [ ! -e normal.txt ] && [ ! -e nested/case.txt ] || exit 1
IFS= read -r actual
IFS= read -r expected < "$2"
[ "$actual" = "$expected" ] && exit 42
exit 43
"#;

#[tokio::test]
#[ignore = "requires a dedicated judgehost with real isolate and cgroups v2"]
async fn case_files_overlay_compiled_and_staged_files_with_literal_argv() {
    assert_eq!(env::var("DOJ_RUN_ISOLATE_SMOKE").as_deref(), Ok("1"));
    let base: u32 = env::var("DOJ_BOX_ID_BASE").unwrap().parse().unwrap();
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
    let mut archive = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes, mode) in [
        ("program", CONTESTANT, 0o755),
        ("compiled.txt", "compiled\n", 0o644),
    ] {
        archive
            .start_file(name, SimpleFileOptions::default().unix_permissions(mode))
            .unwrap();
        archive.write_all(bytes.as_bytes()).unwrap();
    }
    let artifact = blobs
        .put(archive.finish().unwrap().into_inner().into())
        .await
        .unwrap();
    let ordinary = blobs.put(Bytes::from_static(b"normal\n")).await.unwrap();
    let overlay = blobs.put(Bytes::from_static(b"case\n")).await.unwrap();
    let validator = blobs
        .put(Bytes::from_static(CHECKER.as_bytes()))
        .await
        .unwrap();
    let input = blobs.put(Bytes::new()).await.unwrap();
    let limits = Limits {
        cpu_ms: 3000,
        wall_ms: 10000,
        memory_kib: 65536,
        output_kib: 16,
        processes: 8,
    };
    let file = |name: &str, sha256: String, executable| FileSpec {
        name: name.into(),
        sha256,
        executable,
    };
    let list = |args: &[&str]| {
        args.iter()
            .map(|arg| (*arg).into())
            .collect::<Vec<String>>()
    };
    let mut payload = TaskPayload {
        command: list(&["./program", "contestant ; space", ""]),
        runtime_profile: None,
        files: vec![file("normal.txt", ordinary, false)],
        judge_message_probes: vec![],
        testcase_files: ["compiled.txt", "normal.txt", "nested/case.txt"]
            .map(|name| file(name, overlay.clone(), false))
            .into(),
        limits: limits.clone(),
        artifact_name: None,
        compile_archive_sha256: None,
        artifact_archive_sha256: Some(artifact),
        input_sha256: Some(input),
        answer_sha256: None,
        checker: Some(Checker {
            command: list(&["./validator"]),
            build_command: None,
            mode: CheckerMode::Custom,
            max_passes: 1,
            args: list(&["validator * space", ""]),
            files: vec![file("validator", validator, true)],
            limits,
        }),
        compare: CompareOptions::default(),
    };
    for expected in [
        b"case:case:case\n".as_slice(),
        b"compiled:normal:absent\n".as_slice(),
    ] {
        payload.answer_sha256 = Some(blobs.put(Bytes::copy_from_slice(expected)).await.unwrap());
        let result = runner.execute(TaskKind::Testcase, &payload).await.unwrap();
        assert_eq!(result.verdict, "accepted", "{result:?}");
        println!(
            "TESTCASE_FILES {}",
            std::str::from_utf8(expected).unwrap().trim()
        );
        payload.testcase_files.clear();
    }
}
