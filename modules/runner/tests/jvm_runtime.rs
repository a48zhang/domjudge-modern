use bytes::Bytes;
use domjudge_runner::{
    Blobs, CompareOptions, FileSpec, Limits, Runner, RuntimeProfile, Sandbox, TaskKind, TaskPayload,
};
use object_store::memory::InMemory;
use std::{env, path::PathBuf, sync::Arc};

const JAVA: &str = r#"
import java.lang.management.ManagementFactory;
import java.util.Scanner;

public class Main {
    public static void main(String[] args) {
        var names = ManagementFactory.getGarbageCollectorMXBeans().stream()
            .map(bean -> bean.getName()).toList();
        if (!"-XX:+UseSerialGC".equals(System.getenv("JAVA_TOOL_OPTIONS"))
            || Runtime.getRuntime().availableProcessors() != 1
            || !names.contains("Copy") || !names.contains("MarkSweepCompact")) {
            throw new IllegalStateException("JVM execution profile not active");
        }
        try (var input = new Scanner(System.in)) {
            System.out.println(input.nextInt() + input.nextInt());
        }
    }
}
"#;

const KOTLIN: &str = r#"
import java.lang.management.ManagementFactory
import java.util.Scanner

fun main(args: Array<String>) {
    val names = ManagementFactory.getGarbageCollectorMXBeans().map { it.name }
    check(System.getenv("JAVA_TOOL_OPTIONS") == "-XX:+UseSerialGC")
    check(Runtime.getRuntime().availableProcessors() == 1)
    check("Copy" in names && "MarkSweepCompact" in names)
    Scanner(System.`in`).use { println(it.nextInt() + it.nextInt()) }
}
"#;

#[tokio::test]
#[ignore = "requires a dedicated isolate judgehost and legacy JVM toolchain archives"]
async fn java_and_kotlin_compile_then_run_with_single_core_serial_gc() {
    assert_eq!(env::var("DOJ_RUN_ISOLATE_SMOKE").as_deref(), Ok("1"));
    let base = env::var("DOJ_BOX_ID_BASE")
        .expect("reserve four unused isolate box IDs")
        .parse::<u32>()
        .unwrap();
    let sandbox = Sandbox::new(
        PathBuf::from(env::var("DOJ_ISOLATE").unwrap_or_else(|_| "isolate".into())),
        false,
        None,
    )
    .with_jvm_cpu(env::var("DOJ_JVM_CPU").ok().map(|s| s.parse().unwrap()));
    let cache = tempfile::tempdir().unwrap();
    let blobs = Blobs::new(
        Arc::new(InMemory::new()),
        "fixture".into(),
        cache.path().into(),
        16 * 1024 * 1024,
    );
    let compile = Runner {
        sandbox: sandbox.clone(),
        blobs: blobs.clone(),
        contestant_box: base,
        checker_box: base + 1,
    };
    let run = Runner {
        sandbox,
        blobs: blobs.clone(),
        contestant_box: base + 2,
        checker_box: base + 3,
    };
    let input = blobs.put(Bytes::from_static(b"12 30\n")).await.unwrap();
    let answer = blobs.put(Bytes::from_static(b"42\n")).await.unwrap();
    let limits = Limits {
        cpu_ms: 30_000,
        wall_ms: 45_000,
        memory_kib: 768 * 1024,
        output_kib: 8192,
        processes: 64,
    };
    for (name, source, entry, toolchain_var) in [
        ("Main.java", JAVA, "Main", "DOJ_JAVA_TOOLCHAIN_ZIP"),
        ("Main.kt", KOTLIN, "MainKt", "DOJ_KOTLIN_TOOLCHAIN_ZIP"),
    ] {
        let source = blobs.put(Bytes::from_static(source.as_bytes())).await.unwrap();
        let archive = std::fs::read(env::var(toolchain_var).expect(toolchain_var)).unwrap();
        let digest = blobs.put(archive.into()).await.unwrap();
        let task = TaskPayload {
            command: vec![
                "/usr/bin/env".into(),
                format!("ENTRY_POINT={entry}"),
                "./.domjudge-compile/run".into(),
                "program".into(),
                "524288".into(),
                name.into(),
            ],
            runtime_profile: None,
            files: vec![FileSpec {
                name: name.into(),
                sha256: source,
                executable: false,
            }],
            limits: Limits {
                // Software CPU emulation needs a larger budget to start the Kotlin compiler.
                cpu_ms: 180_000,
                wall_ms: 240_000,
                ..limits.clone()
            },
            judge_message_probes: vec![],
            testcase_files: vec![],
            artifact_name: Some("program".into()),
            compile_archive_sha256: Some(digest),
            artifact_archive_sha256: None,
            input_sha256: None,
            answer_sha256: None,
            checker: None,
            compare: CompareOptions::default(),
        };
        let compiled = compile.execute(TaskKind::Compile, &task).await.unwrap();
        assert_eq!(compiled.verdict, "accepted", "{name} compile {compiled:?}");
        let tested = run
            .execute(
                TaskKind::Testcase,
                &TaskPayload {
                    command: vec!["./program".into()],
                    runtime_profile: Some(RuntimeProfile::Jvm),
                    files: vec![],
                    limits: limits.clone(),
                    judge_message_probes: vec![],
                    testcase_files: vec![],
                    artifact_name: None,
                    compile_archive_sha256: None,
                    artifact_archive_sha256: compiled.artifact_key,
                    input_sha256: Some(input.clone()),
                    answer_sha256: Some(answer.clone()),
                    checker: None,
                    compare: CompareOptions::default(),
                },
            )
            .await
            .unwrap();
        assert_eq!(tested.verdict, "accepted", "{name} run {tested:?}");
        assert!(tested.mem_kb.unwrap_or(0) > 0, "{name} cgroup metadata");
        println!("JVM_ISOLATE_ACCEPTED {name} CPU=1 SerialGC");
    }
}
