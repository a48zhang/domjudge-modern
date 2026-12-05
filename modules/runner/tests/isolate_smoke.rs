use domjudge_runner::{
    Blobs, Checker, CheckerMode, CompareOptions, FileSpec, Limits, Runner, Sandbox, TaskKind,
    TaskPayload,
};
use object_store::memory::InMemory;
use std::{path::PathBuf, sync::Arc};

#[tokio::test]
#[ignore = "requires a provisioned ioi/isolate host with cgroups v2 and g++"]
async fn compiles_once_and_runs_a_normal_test_in_another_box() {
    let binary = PathBuf::from(std::env::var("DOJ_ISOLATE").unwrap_or_else(|_| "isolate".into()));
    let base = std::env::var("DOJ_BOX_ID_BASE")
        .unwrap_or_else(|_| "20".into())
        .parse()
        .unwrap();
    compile_and_run(binary, base).await;
}

#[tokio::test]
async fn trusted_fixture_exercises_runner_transport_and_object_artifact() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("fixture-isolate");
    // Only a trusted test double for normal fixtures. This script is not a sandbox.
    let script = r#"#!/usr/bin/python3
import pathlib, shutil, subprocess, sys
args = sys.argv[1:]
base = pathlib.Path(__file__).resolve().parent / next(a.split('=')[1] for a in args if a.startswith('--box-id='))
if '--init' in args:
    (base / 'box').mkdir(parents=True, exist_ok=True)
    print(base)
elif '--cleanup' in args:
    shutil.rmtree(base)
else:
    result = subprocess.run(args[args.index('--')+1:], cwd=base / 'box')
    meta = pathlib.Path(args[args.index('--meta')+1])
    meta.write_text('time:0.030\ntime-wall:0.040\ncg-mem:1024\nexitcode:'+str(result.returncode)+'\n'+('status:RE\n' if result.returncode else ''))
    sys.exit(bool(result.returncode))
"#;
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    compile_and_run(path.clone(), 0).await;
    checker_modes(path.clone()).await;
    compile_archive_and_run(path).await;
}

async fn compile_and_run(binary: PathBuf, base: u32) {
    let root = tempfile::tempdir().unwrap();
    let blobs = Blobs::new(
        Arc::new(InMemory::new()),
        "blobs".into(),
        root.path().into(),
        1024 * 1024,
    );
    let sandbox = Sandbox::new(binary, false, None);
    let compilation = Runner {
        blobs: blobs.clone(),
        sandbox: sandbox.clone(),
        contestant_box: base,
        checker_box: base + 1,
    };
    let testing = Runner {
        blobs: blobs.clone(),
        sandbox,
        contestant_box: base + 2,
        checker_box: base + 3,
    };

    let source = blobs.put(bytes::Bytes::from_static(b"#include <cstdio>\nint main(){int a=0,b=0; if(scanf(\"%d %d\",&a,&b)==2) printf(\"%d\\n\",a+b);}")).await.unwrap();
    let input = blobs
        .put(bytes::Bytes::from_static(b"12 30\n"))
        .await
        .unwrap();
    let answer = blobs.put(bytes::Bytes::from_static(b"42\n")).await.unwrap();
    let limits = Limits {
        cpu_ms: 4000,
        wall_ms: 10000,
        memory_kib: 262144,
        output_kib: 4096,
        processes: 16,
    };
    let p = TaskPayload {
        runtime_profile: None,
        command: ["/usr/bin/g++", "main.cpp", "-o", "program"]
            .map(String::from)
            .to_vec(),
        files: vec![FileSpec {
            name: "main.cpp".into(),
            sha256: source,
            executable: false,
        }],
        limits: limits.clone(),
        input_sha256: None,
        answer_sha256: None,
        checker: None,
        compile_archive_sha256: None,
        artifact_archive_sha256: None,
        judge_message_probes: vec![],
        testcase_files: vec![],
        artifact_name: Some("program".into()),
        compare: CompareOptions::default(),
    };
    let compiled = compilation.execute(TaskKind::Compile, &p).await.unwrap();
    assert_eq!(compiled.verdict, "accepted", "{compiled:?}");
    let p = TaskPayload {
        runtime_profile: None,
        command: vec!["./program".into()],
        files: vec![FileSpec {
            name: "program".into(),
            sha256: compiled.artifact_key.unwrap(),
            executable: true,
        }],
        limits,
        input_sha256: Some(input),
        answer_sha256: Some(answer),
        checker: None,
        compile_archive_sha256: None,
        artifact_archive_sha256: None,
        judge_message_probes: vec![],
        testcase_files: vec![],
        artifact_name: None,
        compare: CompareOptions::default(),
    };
    let tested = testing.execute(TaskKind::Testcase, &p).await.unwrap();
    assert_eq!(tested.verdict, "accepted", "{tested:?}");
    assert!(tested.mem_kb.unwrap() > 0);
}

async fn checker_modes(binary: PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let blobs = Blobs::new(
        Arc::new(InMemory::new()),
        "blobs".into(),
        root.path().into(),
        1024 * 1024,
    );
    let runner = Runner {
        sandbox: Sandbox::new(binary, false, None),
        blobs: blobs.clone(),
        contestant_box: 4,
        checker_box: 5,
    };
    let input = blobs.put(bytes::Bytes::from_static(b"42")).await.unwrap();
    let limits = Limits {
        cpu_ms: 2000,
        wall_ms: 5000,
        memory_kib: 262144,
        output_kib: 256,
        processes: 4,
    };
    let mut p = TaskPayload {
        runtime_profile: None,
        command: [
            "/usr/bin/python3",
            "-c",
            "import sys; print(sys.stdin.readline().strip(), flush=True)",
        ]
        .map(String::from)
        .to_vec(),
        files: Vec::new(),
        input_sha256: Some(input.clone()),
        answer_sha256: Some(input),
        checker: None,
        compile_archive_sha256: None,
        artifact_archive_sha256: None,
        judge_message_probes: vec![],
        testcase_files: vec![],
        artifact_name: None,
        limits: limits.clone(),
        compare: CompareOptions::default(),
    };
    let checker_cpp=blobs.put(bytes::Bytes::from_static(
        b"#include <fstream>\n#include <iostream>\nint main(int n,char** v){if(n<4)return 1;std::ifstream ans(v[2]);int a=0,b=0;std::cin>>a;ans>>b;std::cerr<<\"fixture-checker-log\";return a==b?42:43;}")).await.unwrap();
    p.checker = Some(Checker {
        command: vec!["./checker".into()],
        build_command: Some(
            [
                "/usr/bin/g++",
                "./.validator-assets/check.cpp",
                "-o",
                "./checker",
            ]
            .map(String::from)
            .to_vec(),
        ),
        args: vec![],
        files: vec![FileSpec {
            name: ".validator-assets/check.cpp".into(),
            sha256: checker_cpp,
            executable: false,
        }],
        limits: limits.clone(),
        mode: CheckerMode::Custom,
        max_passes: 1,
    });
    let custom = runner.execute(TaskKind::Testcase, &p).await.unwrap();
    assert_eq!(custom.verdict, "accepted");
    assert!(custom.interaction_log_key.is_none());
    let log = blobs.get(&custom.validator_log_key.unwrap()).await.unwrap();
    assert!(String::from_utf8_lossy(&log).contains("fixture-checker-log"));
    // The validator asks a question and scores the flushed reply, then closes its side of the pipe.
    let interactive = "import sys; print(42, flush=True); sys.exit(42 if sys.stdin.readline().strip()=='42' else 43)";
    p.checker = Some(Checker {
        command: ["/usr/bin/python3", "-c", interactive]
            .map(String::from)
            .to_vec(),
        build_command: None,
        args: Vec::new(),
        files: Vec::new(),
        limits: limits.clone(),
        mode: CheckerMode::Interactive,
        max_passes: 1,
    });
    let interactive = runner.execute(TaskKind::Testcase, &p).await.unwrap();
    assert_eq!(interactive.verdict, "accepted");
    assert!(interactive.output_diff_key.is_none());
    let log = blobs
        .get(&interactive.interaction_log_key.unwrap())
        .await
        .unwrap();
    assert!(String::from_utf8_lossy(&log).contains("validator → contestant (tail)"));
    // The first check commits its next input through the feedback directory.
    let multi = "import pathlib,sys; s=sys.stdin.readline().strip(); d=pathlib.Path(sys.argv[3]); (d/'nextpass.in').write_text('43') if s=='42' else (d/'score_multiplier.txt').write_text('0.75'); sys.exit(42 if s in ('42','43') else 43)";
    p.checker = Some(Checker {
        command: ["/usr/bin/python3", "-c", multi].map(String::from).to_vec(),
        build_command: None,
        args: Vec::new(),
        files: Vec::new(),
        limits,
        mode: CheckerMode::MultiPass,
        max_passes: 2,
    });
    let outcome = runner.execute(TaskKind::Testcase, &p).await.unwrap();
    assert_eq!(outcome.verdict, "accepted");
    assert_eq!(outcome.cpu_time_ms, Some(60));
    assert_eq!(outcome.score_multiplier, Some(0.75));
    p.checker = None;
    p.answer_sha256 = Some(
        blobs
            .put(bytes::Bytes::from_static(b"expected only"))
            .await
            .unwrap(),
    );
    let default = runner.execute(TaskKind::Testcase, &p).await.unwrap();
    assert_eq!(default.verdict, "wrong-answer");
    assert!(default.validator_log_key.is_none());
    assert!(default.interaction_log_key.is_none());
    let log = blobs.get(&default.output_diff_key.unwrap()).await.unwrap();
    let log = String::from_utf8_lossy(&log);
    assert!(log.contains("First raw difference"));
    assert!(log.contains("expected only"));
    assert!(log.contains("contestant output"));
}

async fn compile_archive_and_run(binary: PathBuf) {
    use std::io::{Cursor, Write};
    use zip::{ZipWriter, write::SimpleFileOptions};
    let root = tempfile::tempdir().unwrap();
    let blobs = Blobs::new(
        Arc::new(InMemory::new()),
        "blobs".into(),
        root.path().into(),
        2 * 1024 * 1024,
    );
    let mut archive = ZipWriter::new(Cursor::new(Vec::new()));
    let executable = SimpleFileOptions::default().unix_permissions(0o755);
    archive.start_file("build", executable).unwrap();
    archive
        .write_all(b"#!/bin/sh\ncp compiler-template run && chmod 755 run\n")
        .unwrap();
    archive
        .start_file("compiler-template", SimpleFileOptions::default())
        .unwrap();
    archive.write_all(b"#!/bin/sh\ndest=\"$1\"\nprintf '#!/bin/sh\\ncat relative-data\\n' > \"$dest\" && chmod 755 \"$dest\" && cp \"$3\" relative-data\n").unwrap();
    let digest = blobs
        .put(archive.finish().unwrap().into_inner().into())
        .await
        .unwrap();
    let text = blobs.put(bytes::Bytes::from_static(b"42\n")).await.unwrap();
    let sandbox = Sandbox::new(binary, false, None);
    let compile = Runner {
        sandbox: sandbox.clone(),
        blobs: blobs.clone(),
        contestant_box: 30,
        checker_box: 31,
    };
    let execute = Runner {
        sandbox,
        blobs,
        contestant_box: 32,
        checker_box: 33,
    };
    let limits = Limits {
        cpu_ms: 4000,
        wall_ms: 8000,
        memory_kib: 65536,
        output_kib: 1024,
        processes: 16,
    };
    let p = TaskPayload {
        runtime_profile: None,
        command: ["./.domjudge-compile/run", "program", "65536", "input.txt"]
            .map(String::from)
            .to_vec(),
        files: vec![FileSpec {
            name: "input.txt".into(),
            sha256: text.clone(),
            executable: false,
        }],
        limits: limits.clone(),
        compile_archive_sha256: Some(digest),
        artifact_archive_sha256: None,
        judge_message_probes: vec![],
        testcase_files: vec![],
        artifact_name: Some("program".into()),
        input_sha256: None,
        answer_sha256: None,
        checker: None,
        compare: CompareOptions::default(),
    };
    let built = compile.execute(TaskKind::Compile, &p).await.unwrap();
    assert_eq!(built.verdict, "accepted", "{built:?}");
    let p = TaskPayload {
        runtime_profile: None,
        command: vec!["./program".into()],
        files: vec![],
        limits,
        compile_archive_sha256: None,
        artifact_archive_sha256: built.artifact_key,
        judge_message_probes: vec![],
        testcase_files: vec![],
        artifact_name: None,
        input_sha256: Some(text.clone()),
        answer_sha256: Some(text),
        checker: None,
        compare: CompareOptions::default(),
    };
    let result = execute.execute(TaskKind::Testcase, &p).await.unwrap();
    assert_eq!(result.verdict, "accepted", "{result:?}");
}
