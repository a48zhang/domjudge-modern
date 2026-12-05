use bytes::Bytes;
use domjudge_runner::{Blobs, CompareOptions, FileSpec, Limits, Runner, Sandbox, TaskKind, TaskPayload};
use object_store::memory::InMemory;
use std::{env, path::PathBuf, sync::Arc};

#[tokio::test]
#[ignore = "requires signed isolate 2.7, cgroups v2 and the trusted cpu-tree fixture"]
async fn cgroup_accounts_cpu_consumed_by_parallel_children() {
    assert_eq!(env::var("DOJ_RUN_ISOLATE_SMOKE").as_deref(), Ok("1"));
    let base = env::var("DOJ_BOX_ID_BASE").unwrap().parse::<u32>().unwrap();
    let source = std::fs::read(env::var("DOJ_CPU_TREE_PROGRAM").unwrap()).unwrap();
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
    let mut task = TaskPayload {
        command: vec!["./cpu-tree".into(), "1".into()],
        runtime_profile: None,
        files: vec![FileSpec {
            name: "cpu-tree".into(),
            sha256: blobs.put(source.into()).await.unwrap(),
            executable: true,
        }],
        limits: Limits {
            cpu_ms: 700,
            wall_ms: 3_000,
            memory_kib: 32 * 1024,
            output_kib: 16,
            processes: 8,
        },
        judge_message_probes: vec![],
        testcase_files: vec![],
        artifact_name: None,
        compile_archive_sha256: None,
        artifact_archive_sha256: None,
        input_sha256: Some(blobs.put(Bytes::new()).await.unwrap()),
        answer_sha256: Some(blobs.put(Bytes::from_static(b"done\n")).await.unwrap()),
        checker: None,
        compare: CompareOptions::default(),
    };
    let single = runner.execute(TaskKind::Testcase, &task).await.unwrap();
    assert_eq!(single.verdict, "accepted", "{single:?}");
    let single_cpu = single.cpu_time_ms.unwrap();
    assert!((450..700).contains(&single_cpu), "{single:?}");
    println!("CGROUP_SINGLE_CHILD_AC cpu_ms={single_cpu} wall_ms={}", single.wall_time_ms.unwrap());
    task.command[1] = "2".into();
    let pair = runner.execute(TaskKind::Testcase, &task).await.unwrap();
    assert_eq!(pair.verdict, "timelimit", "{pair:?}");
    let pair_cpu = pair.cpu_time_ms.unwrap();
    let pair_wall = pair.wall_time_ms.unwrap();
    assert!(pair_cpu >= 700 && pair_wall < 3_000, "{pair:?}");
    println!("CGROUP_TWO_CHILDREN_TLE cpu_ms={pair_cpu} wall_ms={pair_wall}");
}
