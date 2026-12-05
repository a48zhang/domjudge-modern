use axum::{
    body::{to_bytes, Body},
    http::{Method, Request, StatusCode},
    Router,
};
use identity::{AuthContext, Role};
use object_store::{memory::InMemory, path::Path, ObjectStore};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use std::{fs, process::Command, sync::Arc};
use tower::ServiceExt;
use uuid::{uuid, Uuid};

const TEAM: Uuid = uuid!("10000000-0000-7000-8000-000000000003");
const CONTEST: Uuid = uuid!("10000000-0000-7000-8000-000000000004");
const PROBLEM: Uuid = uuid!("30000000-0000-7000-8000-000000000001");
const LANGUAGE: Uuid = uuid!("30000000-0000-7000-8000-000000000003");
const WORKER: Uuid = uuid!("20000000-0000-7000-8000-000000000001");
const WORKER_USER: Uuid = uuid!("10000000-0000-7000-8000-000000000001");

async fn request(app: &Router, method: Method, uri: &str, body: Vec<u8>) -> (StatusCode, Vec<u8>) {
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(uri)
                .header("content-type", "application/json")
                .extension(AuthContext {
                    user_id: Some(TEAM),
                    roles: vec![Role::Team],
                })
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    (
        resp.status(),
        to_bytes(resp.into_body(), 1024 * 1024)
            .await
            .unwrap()
            .to_vec(),
    )
}

fn key(hash: &str) -> Path {
    Path::from(format!("blobs/sha256/{hash}"))
}

#[tokio::test]
#[ignore = "requires a fresh migrated disposable PostgreSQL database and g++"]
async fn includes_overlay_only_judging_files_and_build_a_real_submission() {
    let db = PgPool::connect(&std::env::var("DJ_JUDGING_TEST_URL").unwrap())
        .await
        .unwrap();
    let seed = include_str!("leases.sql")
        .split_once("BEGIN;")
        .unwrap()
        .1
        .split_once("INSERT INTO submissions")
        .unwrap()
        .0;
    sqlx::raw_sql(seed).execute(&db).await.unwrap();
    sqlx::raw_sql(r#"
      INSERT INTO contests(id,external_id,name,lifecycle,start_time,start_time_enabled) VALUES('10000000-0000-7000-8000-000000000004','fixture','Fixture','started',now()-interval '1 minute',true);
      INSERT INTO teams(id,contest_id,user_id,external_id,name) VALUES('10000000-0000-7000-8000-000000000005','10000000-0000-7000-8000-000000000004','10000000-0000-7000-8000-000000000003','t','Team');
      INSERT INTO contest_problems(contest_id,problem_id,short_name) VALUES('10000000-0000-7000-8000-000000000004','30000000-0000-7000-8000-000000000001','A');
      UPDATE problem_versions SET validation_mode='custom', limits='{"compilation_time":41,"compilation_memory":768,"validation_time":7,"validation_memory":123,"validation_output":3}';
      UPDATE problem_versions SET testcases='[{"id":"case","input":{"sha256":"input"},"answer":{"sha256":"answer"}}]';
      UPDATE problems SET active_version_id='30000000-0000-7000-8000-000000000002';
    "#).execute(&db).await.unwrap();
    let store = Arc::new(InMemory::new());
    let mut files = Vec::new();
    for (path, bytes) in [
        ("include/default/lib/default.h", "#define OFFSET 2\n"),
        ("include/default/value.h", "#define VALUE 0\n"),
        ("include/cpp/value.h", "#define VALUE 40\n"),
        ("include/python3/value.h", "#define VALUE 99\n"),
        (
            "include/cpp/Main.cc",
            "#include <iostream>\nint answer();\nint main(){std::cout << answer() << '\\n';}\n",
        ),
    ] {
        let hash = hex::encode(Sha256::digest(bytes));
        store.put(&key(&hash), bytes.into()).await.unwrap();
        files.push(json!({"path":path,"sha256":hash,"executable":false}));
    }
    let bytes = b"case-only fixture\n";
    let sidecar = hex::encode(Sha256::digest(bytes));
    store
        .put(&key(&sidecar), bytes.to_vec().into())
        .await
        .unwrap();
    let checker = "#!/bin/sh\nexit 42\n";
    let checker_hash = hex::encode(Sha256::digest(checker));
    store
        .put(&key(&checker_hash), checker.into())
        .await
        .unwrap();
    store
        .put(&key("fixture"), json!({"files":files,"output_validators":[{"path":"output_validator/run","sha256":checker_hash,"executable":true}],"testcase_options":{"case":{
            "config":{"args":["case words","--literal;echo"],"output_validator_args":["--validator words"]},
            "files":[{"path":"case.files/nested/input.in","sha256":sidecar,"executable":false}]
        }}}).to_string().into())
        .await
        .unwrap();
    let app = domjudge_judging::router_with_store(db.clone(), store.clone());
    let original = [
        ("solution.cpp", b"#include <iostream>\n#include \"value.h\"\n#include \"lib/default.h\"\nint answer(){return VALUE + OFFSET;}\n".as_slice()),
        ("value.h", b"#define VALUE -10\n"),
    ];
    let mut submitted = Vec::new();
    for (name, bytes) in original {
        let (status, response) =
            request(&app, Method::POST, "/api/judging/source", bytes.to_vec()).await;
        assert_eq!(status, StatusCode::CREATED);
        let read: Value = serde_json::from_slice(&response).unwrap();
        submitted.push(json!({"name":name,"sha256":read["sha256"]}));
    }
    let (status, body) = request(
        &app,
        Method::POST,
        "/api/judging/submissions",
        json!({"contest_id":CONTEST,"problem_id":PROBLEM,"language_id":LANGUAGE,"files":submitted})
            .to_string()
            .into_bytes(),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "{}",
        String::from_utf8_lossy(&body)
    );
    let submission: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(submission["files_manifest"], json!(submitted));
    let source_base = format!(
        "/api/judging/submissions/{}/source",
        submission["id"].as_str().unwrap()
    );
    let original_hash = submitted[1]["sha256"].as_str().unwrap();
    assert_eq!(
        request(
            &app,
            Method::GET,
            &format!("{source_base}/{original_hash}"),
            vec![]
        )
        .await,
        (StatusCode::OK, original[1].1.to_vec())
    );
    let included_hash = files[2]["sha256"].as_str().unwrap();
    assert_eq!(
        request(
            &app,
            Method::GET,
            &format!("{source_base}/{included_hash}"),
            vec![]
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );

    // Claim the actual persisted compile job and build using its staged CAS
    // files and argv. Only this generated synthetic solution runs on the host.
    let (compile_id, lease_epoch, payload): (Uuid, i64, Value) =
        sqlx::query_as("SELECT id,lease_epoch,payload FROM claim_judge_task($1,$2)")
            .bind(WORKER)
            .bind(WORKER_USER)
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(
        payload["limits"],
        json!({
            "cpu_ms": 41000, "wall_ms": 82000, "memory_kib": 786432,
            "output_kib": 65536, "processes": 64
        })
    );
    let work = std::env::temp_dir().join(format!("dj-includes-{}", Uuid::now_v7()));
    fs::create_dir(&work).unwrap();
    for file in payload["files"].as_array().unwrap() {
        let local = work.join(file["name"].as_str().unwrap());
        fs::create_dir_all(local.parent().unwrap()).unwrap();
        let bytes = store
            .get(&key(file["sha256"].as_str().unwrap()))
            .await
            .unwrap()
            .bytes()
            .await
            .unwrap();
        fs::write(local, bytes).unwrap();
    }
    let mut args = payload["command"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap());
    let compile = Command::new(args.next().unwrap())
        .args(args)
        .current_dir(&work)
        .output()
        .unwrap();
    assert!(
        compile.status.success(),
        "{}",
        String::from_utf8_lossy(&compile.stderr)
    );
    let ran = Command::new(work.join("program"))
        .current_dir(&work)
        .output()
        .unwrap();
    let artifact = fs::read(work.join("program")).unwrap();
    fs::remove_dir_all(work).unwrap();
    assert!(ran.status.success());
    assert_eq!(ran.stdout, b"42\n");
    let artifact_hash = hex::encode(Sha256::digest(&artifact));
    store
        .put(&key(&artifact_hash), artifact.into())
        .await
        .unwrap();
    let completed: String = sqlx::query_scalar("SELECT complete_judge_task($1,$2,$3,$4,$5,$6,$7)")
        .bind(compile_id)
        .bind(WORKER)
        .bind(WORKER_USER)
        .bind(lease_epoch)
        .bind(json!({"verdict":"AC","artifact_key":artifact_hash}))
        .bind(Uuid::now_v7())
        .bind(Uuid::now_v7())
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(completed, "accepted");
    let (kind, payload): (String, Value) =
        sqlx::query_as("SELECT kind,payload FROM claim_judge_task($1,$2)")
            .bind(WORKER)
            .bind(WORKER_USER)
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(kind, "testcase");
    assert_eq!(
        payload["command"],
        json!(["./program", "case words", "--literal;echo"])
    );
    assert_eq!(payload["checker"]["args"], json!(["--validator words"]));
    assert_eq!(
        payload["testcase_files"],
        json!([{"name":"nested/input.in","sha256":sidecar,"executable":false}])
    );
    assert_eq!(
        payload["checker"]["limits"],
        json!({
            "cpu_ms": 7000, "wall_ms": 21000, "memory_kib": 125952,
            "output_kib": 3072, "processes": 16
        })
    );
}
