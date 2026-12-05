use axum::{
    body::{to_bytes, Body},
    http::{Method, Request, StatusCode},
    Extension, Router,
};
use domjudge_problems::api::router_with_store;
use identity::{AuthContext, Role};
use object_store::{memory::InMemory, path::Path, ObjectStore};
use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;
use std::{
    io::{Cursor, Write},
    sync::Arc,
};
use tower::ServiceExt;
use uuid::Uuid;
use zip::{write::SimpleFileOptions, ZipArchive, ZipWriter};

fn package(secret: &str) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (path, bytes) in [
        ("problem.yaml", b"name: Example\n".as_slice()),
        ("problem_statement/a.md", b"Example"),
        ("data/sample/a.in", b"sample in"),
        ("data/sample/a.ans", b"sample ans"),
        ("data/secret/a.in", secret.as_bytes()),
        ("data/secret/a.ans", b"secret answer"),
    ] {
        zip.start_file(path, SimpleFileOptions::default()).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

async fn send(
    app: &Router,
    method: Method,
    path: &str,
    content_type: &str,
    body: impl Into<Body>,
) -> (StatusCode, axum::body::Bytes) {
    let r = app
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header("content-type", content_type)
                .body(body.into())
                .unwrap(),
        )
        .await
        .unwrap();
    (
        r.status(),
        to_bytes(r.into_body(), 2_000_000).await.unwrap(),
    )
}

async fn send_json(
    app: &Router,
    method: Method,
    path: &str,
    body: Value,
    expect: StatusCode,
) -> Value {
    let (status, body) = send(app, method, path, "application/json", body.to_string()).await;
    assert_eq!(status, expect, "{}", String::from_utf8_lossy(&body));
    serde_json::from_slice(&body).unwrap()
}

#[tokio::test]
#[ignore = "requires DJ_PG_URL pointing to a development PostgreSQL instance"]
async fn uploads_immutable_versions_and_exposes_only_active_samples() {
    let url = std::env::var("DJ_PG_URL").unwrap();
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .connect(&url)
        .await
        .unwrap();
    let schema = format!("p_{}", Uuid::now_v7().simple());
    sqlx::raw_sql(&format!(
        "CREATE SCHEMA {schema}; SET search_path TO {schema};"
    ))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::raw_sql(concat!(
        include_str!("../../../migrations/0000_events.sql"),
        include_str!("../../../migrations/0002_problems.sql"),
        include_str!("../../../migrations/0003_contest.sql"),
    ))
    .execute(&pool)
    .await
    .unwrap();
    let store = Arc::new(InMemory::new());
    let app = router_with_store(pool.clone(), store.clone());
    let staff = app.clone().layer(Extension(AuthContext {
        user_id: Some(Uuid::now_v7()),
        roles: vec![Role::Jury],
    }));
    let created = send_json(
        &staff,
        Method::POST,
        "/api/problems",
        json!({"name":"Example","external_id":"A","visibility":"public"}),
        StatusCode::CREATED,
    )
    .await;
    let path = format!("/api/problems/{}", created["id"].as_str().unwrap());
    let versions = format!("{path}/versions");
    let mut results: Vec<Value> = Vec::new();
    for secret in ["initial secret", "new secret", "initial secret"] {
        let (status, body) = send(
            &staff,
            Method::POST,
            &versions,
            "application/zip",
            package(secret),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::CREATED,
            "{}",
            String::from_utf8_lossy(&body)
        );
        results.push(serde_json::from_slice(&body).unwrap());
    }
    assert_eq!(results[0]["id"], results[2]["id"]);
    assert_ne!(results[0]["id"], results[1]["id"]);
    assert_ne!(
        results[0]["testcases"][1]["input"]["key"],
        results[1]["testcases"][1]["input"]["key"]
    );
    send_json(
        &staff,
        Method::PUT,
        &format!("{path}/active-version"),
        json!({"version_id":results[1]["id"]}),
        StatusCode::OK,
    )
    .await;
    let m = send_json(
        &app,
        Method::GET,
        &format!("{path}/materials"),
        Value::Null,
        StatusCode::OK,
    )
    .await;
    assert_eq!(m["samples"].as_array().unwrap().len(), 1);
    let secret_hash = results[1]["testcases"][1]["input"]["sha256"]
        .as_str()
        .unwrap();
    assert_eq!(
        send(
            &app,
            Method::GET,
            &format!("{path}/materials/{secret_hash}"),
            "",
            Body::empty()
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    let (status, body) = send(
        &app,
        Method::GET,
        &format!("{path}/samples.zip"),
        "",
        Body::empty(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let archive = ZipArchive::new(Cursor::new(body)).unwrap();
    assert_eq!(
        archive.file_names().collect::<Vec<_>>(),
        vec!["a.in", "a.ans"]
    );
    let version = results[1]["id"].as_str().unwrap();
    let export = format!("{path}/versions/{version}/package.zip");
    assert_eq!(
        send(&app, Method::GET, &export, "", Body::empty()).await.0,
        StatusCode::FORBIDDEN
    );
    let (status, body) = send(&staff, Method::GET, &export, "", Body::empty()).await;
    assert_eq!(status, StatusCode::OK);
    let exported = ZipArchive::new(Cursor::new(body)).unwrap();
    assert!(exported.file_names().any(|n| n == "data/secret/a.in"));
    let mut compiler_zip = ZipWriter::new(Cursor::new(Vec::new()));
    compiler_zip
        .start_file("run", SimpleFileOptions::default().unix_permissions(0o755))
        .unwrap();
    compiler_zip.write_all(b"#!/bin/sh\n").unwrap();
    let (status, body) = send(
        &staff,
        Method::POST,
        "/api/problems/executables?name=TestCC&type=compile",
        "application/zip",
        compiler_zip.finish().unwrap().into_inner(),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "{}",
        String::from_utf8_lossy(&body)
    );
    let compiler: Value = serde_json::from_slice(&body).unwrap();
    let mut language = json!({"name":"C++","extensions":["cc","cpp"],"entry_point_required":false,
        "time_factor":1.25,"compile_exec_hash":compiler["sha256"],"allow_submit":true,
        "memory_limit_mib":256,"output_limit_mib":32});
    let created_language = send_json(
        &staff,
        Method::POST,
        "/api/problems/languages",
        language.clone(),
        StatusCode::CREATED,
    )
    .await;
    assert_eq!(created_language["time_factor"], 1.25);
    let lpath = format!(
        "/api/problems/languages/{}",
        created_language["id"].as_str().unwrap()
    );
    language["allow_submit"] = false.into();
    let _ = send_json(&staff, Method::PUT, &lpath, language, StatusCode::OK).await;
    let public = send_json(
        &app,
        Method::GET,
        "/api/problems/languages",
        Value::Null,
        StatusCode::OK,
    )
    .await;
    assert_eq!(public, json!([]));
    // An ordinary legacy INI resolves the named, typed comparator at import.
    let legacy_package = |ini: &str, bundled: bool, yaml: Option<&str>| {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        let mut files = vec![
            ("domjudge-problem.ini", ini.as_bytes()),
            ("data/sample/a.in", b"sample in".as_slice()),
            ("data/sample/a.ans", b"sample ans".as_slice()),
        ];
        if bundled {
            files.push(("output_validators/local/run", b"#!/bin/sh\nexit 43\n"));
        }
        if let Some(yaml) = yaml {
            files.push(("problem.yaml", yaml.as_bytes()));
        }
        for (name, bytes) in files {
            zip.start_file(name, SimpleFileOptions::default().unix_permissions(0o755))
                .unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap().into_inner()
    };
    let comparator = |run: &[u8]| {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        for (name, bytes) in [("run", run), ("lib/auxiliary", b"auxiliary data")] {
            zip.start_file(name, SimpleFileOptions::default().unix_permissions(0o644))
                .unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap().into_inner()
    };
    let versions = format!("{path}/versions");
    let import = |ini: &'static str, bundled, yaml| {
        send(
            &staff,
            Method::POST,
            &versions,
            "application/zip",
            legacy_package(ini, bundled, yaml),
        )
    };
    let registry = "/api/problems/executables?name=Named&type=output_validator";
    let ini = "name=Legacy\nspecial_compare=Named\n";
    let (code, body) = import(ini, false, None).await;
    assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(String::from_utf8_lossy(&body).contains("Named' is not registered"));
    let run = b"#!/bin/sh\ncmp -s - \"$2\" && exit 42\nexit 43\n";
    let (code, registry_response) = send(
        &staff,
        Method::POST,
        registry,
        "application/zip",
        comparator(run),
    )
    .await;
    assert_eq!(code, StatusCode::CREATED);
    let registered: Value = serde_json::from_slice(&registry_response).unwrap();
    let (code, body) = import(ini, false, None).await;
    assert_eq!(
        code,
        StatusCode::CREATED,
        "{}",
        String::from_utf8_lossy(&body)
    );
    let legacy: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(legacy["validation_mode"], "custom");
    let manifest_key = Path::from(format!(
        "blobs/sha256/{}",
        legacy["manifest_hash"].as_str().unwrap()
    ));
    let manifest: Value = serde_json::from_slice(
        &store
            .get(&manifest_key)
            .await
            .unwrap()
            .bytes()
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(manifest["legacy_compare_archive"], registered["sha256"]);
    let assets = manifest["output_validators"].as_array().unwrap();
    let script = assets
        .iter()
        .find(|v| v["path"] == "output_validators/legacy_compare/run")
        .unwrap();
    assert_eq!(
        store
            .get(&Path::from(script["key"].as_str().unwrap()))
            .await
            .unwrap()
            .bytes()
            .await
            .unwrap()
            .as_ref(),
        run
    );
    assert_eq!(script["executable"], true);
    assert!(assets
        .iter()
        .any(|v| v["path"] == "output_validators/legacy_compare/auxiliary"));
    let package_path = format!("{versions}/{}/package.zip", legacy["id"].as_str().unwrap());
    let (code, body) = send(&staff, Method::GET, &package_path, "", Body::empty()).await;
    assert_eq!(code, StatusCode::OK);
    let original = ZipArchive::new(Cursor::new(body)).unwrap();
    assert_eq!(original.file_names().count(), 3);
    assert!(original.file_names().any(|n| n == "domjudge-problem.ini"));

    assert_eq!(
        send(
            &staff,
            Method::POST,
            registry,
            "application/zip",
            comparator(b"#!/bin/sh\nexit 43\n")
        )
        .await
        .0,
        StatusCode::CREATED
    );
    let (code, body) = import(ini, false, None).await;
    assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(String::from_utf8_lossy(&body).contains("multiple output validator archives"));
    assert_eq!(import(ini, true, None).await.0, StatusCode::CREATED); // bundled supersedes Named
    const RUN_INI: &str = "name=Legacy\nspecial_run=custom_wrapper\n";
    const INTERACTIVE_YAML: &str =
        "name: Legacy\nvalidation: custom interactive\nvalidator_flags: '--fixture'\n";
    let (code, body) = import(RUN_INI, false, Some(INTERACTIVE_YAML)).await;
    assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(String::from_utf8_lossy(&body).contains("not registered as a run executable"));
    let (code, registration) = send(
        &staff,
        Method::POST,
        "/api/problems/executables?name=custom_wrapper&type=run",
        "application/zip",
        comparator(b"#!/bin/sh\nexit 42\n"),
    )
    .await;
    assert_eq!(code, StatusCode::CREATED);
    let registered_run: Value = serde_json::from_slice(&registration).unwrap();
    let (code, body) = import(RUN_INI, false, None).await;
    assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(String::from_utf8_lossy(&body).contains("custom_wrapper' uses an unsupported"));
    let (code, body) = import(RUN_INI, false, Some(INTERACTIVE_YAML)).await;
    assert_eq!(
        code,
        StatusCode::CREATED,
        "{}",
        String::from_utf8_lossy(&body)
    );
    let interactive: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(interactive["validation_mode"], "interactive");
    let manifest = |version: &Value| {
        let key = Path::from(format!(
            "blobs/sha256/{}",
            version["manifest_hash"].as_str().unwrap()
        ));
        let store = store.clone();
        async move {
            serde_json::from_slice::<Value>(&store.get(&key).await.unwrap().bytes().await.unwrap())
                .unwrap()
        }
    };
    let interactive = manifest(&interactive).await;
    assert_eq!(interactive["legacy_run_archive"], registered_run["sha256"]);
    assert_eq!(
        interactive["output_validators"][1]["path"],
        "output_validators/legacy_run/run"
    );
    assert_eq!(interactive["output_validators"][1]["executable"], true);
    assert_eq!(interactive["validator_flags"], json!(["--fixture"]));
    if let Ok(archive) = std::env::var("DJ_STOCK_RUN_ZIP") {
        // Genuine 9.0.2 sql/files/defaultdata/run.zip, uploaded under an alias
        // to prove that the behavior is selected from member bytes, not name.
        let (code, registration) = send(
            &staff,
            Method::POST,
            "/api/problems/executables?name=stock_alias&type=run",
            "application/zip",
            std::fs::read(archive).unwrap(),
        )
        .await;
        assert_eq!(code, StatusCode::CREATED);
        let registration: Value = serde_json::from_slice(&registration).unwrap();
        let (code, body) = import("name=Legacy\nspecial_run=stock_alias\n", false, None).await;
        assert_eq!(
            code,
            StatusCode::CREATED,
            "{}",
            String::from_utf8_lossy(&body)
        );
        let batch: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(batch["validation_mode"], "default");
        let batch = manifest(&batch).await;
        assert_eq!(batch["legacy_run_archive"], registration["sha256"]);
        assert_eq!(batch["output_validators"], json!([]));
        let (code, body) = import(
            "name=Legacy\nspecial_run=stock_alias\n",
            false,
            Some(INTERACTIVE_YAML),
        )
        .await;
        assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(String::from_utf8_lossy(&body).contains("is a batch wrapper"));
        println!("LEGACY_STOCK_RUN_MEMBER_BYTES_VERIFIED");
    }
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&pool)
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "requires a fresh migrated DJ_PG_URL and a DJ_STOCK_COMPARE_ARCHIVE built from DOMjudge 9.0.2"]
async fn stock_compare_is_pinned_only_for_legacy_numeric_packages() {
    use domjudge_problems::api::router_with_store_and_legacy_compare;
    use domjudge_problems::logic::{blob_key, sha256};

    let pool = PgPoolOptions::new()
        .max_connections(2)
        .connect(&std::env::var("DJ_PG_URL").unwrap())
        .await
        .unwrap();
    let artifact = std::fs::read(std::env::var("DJ_STOCK_COMPARE_ARCHIVE").unwrap()).unwrap();
    let hash = sha256(&artifact);
    let store = Arc::new(InMemory::new());
    let app = router_with_store_and_legacy_compare(pool, store.clone(), Some(hash.clone())).layer(
        Extension(AuthContext {
            user_id: Some(Uuid::now_v7()),
            roles: vec![Role::Admin],
        }),
    );
    let problem = send_json(
        &app,
        Method::POST,
        "/api/problems",
        json!({"external_id":"stock-number","name":"Stock number","visibility":"private"}),
        StatusCode::CREATED,
    )
    .await;
    let endpoint = format!("/api/problems/{}/versions", problem["id"].as_str().unwrap());
    let make = |version: &str, flags: &str| {
        let yaml = format!("{version}name: Number\n{flags}");
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        for (name, bytes) in [
            ("problem.yaml", yaml.as_bytes()),
            ("data/secret/one.in", b"0\n"),
            ("data/secret/one.ans", b"9007199254740992\n"),
        ] {
            zip.start_file(name, SimpleFileOptions::default()).unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap().into_inner()
    };
    let numeric = "validator_flags: [float_absolute_tolerance, '0']\n";
    let (status, body) = send(
        &app,
        Method::POST,
        &endpoint,
        "application/zip",
        make("", numeric),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(String::from_utf8_lossy(&body).contains("stock comparator archive is not registered"));

    let (status, _) = send(
        &app,
        Method::POST,
        "/api/problems/executables?name=original-stock&type=output_validator",
        "application/zip",
        artifact,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    for (format, flags, native) in [
        ("", numeric, true),
        ("problem_format_version: legacy-icpc\n", numeric, true),
        ("problem_format_version: 2025-09\n", numeric, false),
        ("", "validator_flags: [case_sensitive]\n", false),
    ] {
        let (status, body) = send(
            &app,
            Method::POST,
            &endpoint,
            "application/zip",
            make(format, flags),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::CREATED,
            "{}",
            String::from_utf8_lossy(&body)
        );
        let version: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            version["validation_mode"],
            if native { "custom" } else { "default" }
        );
        let contents = store
            .get(&Path::from(blob_key(
                version["manifest_hash"].as_str().unwrap(),
            )))
            .await
            .unwrap()
            .bytes()
            .await
            .unwrap();
        let manifest: Value = serde_json::from_slice(&contents).unwrap();
        if native {
            assert_eq!(manifest["legacy_compare_archive"], hash);
            assert_eq!(
                manifest["output_validators"][0]["path"],
                "output_validators/legacy_compare/run"
            );
            assert_eq!(manifest["output_validators"][0]["executable"], true);
            assert_eq!(manifest["output_validators"].as_array().unwrap().len(), 1);
        } else {
            assert!(manifest.get("legacy_compare_archive").is_none());
            assert_eq!(manifest["output_validators"], json!([]));
        }
    }
}

#[tokio::test]
#[ignore = "requires migrated disposable DJ_PG_URL"]
async fn activation_notifies_each_linked_contest_with_current_problem_data() {
    use futures_util::StreamExt;
    use std::time::Duration;

    let pool = PgPoolOptions::new()
        .connect(&std::env::var("DJ_PG_URL").unwrap())
        .await
        .unwrap();
    let api = router_with_store(pool.clone(), Arc::new(InMemory::new()))
        .merge(contest::router(pool.clone()));
    let staff = api.layer(Extension(AuthContext {
        user_id: Some(Uuid::now_v7()),
        roles: vec![Role::Jury],
    }));
    let [problem, old, new, a, b, unrelated] = std::array::from_fn(|_| Uuid::now_v7());
    for id in [a, b, unrelated] {
        sqlx::query("INSERT INTO contests(id,external_id,name) VALUES($1,$1::text,'Fixture')")
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
    }
    sqlx::query("INSERT INTO problems(id,external_id,name) VALUES($1,$1::text,'Problem')")
        .bind(problem)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO problem_versions(id,problem_id,manifest_hash,limits,validation_mode,testcases)
         VALUES ($1,$3,'old','{\"time_limit\":1}','default','[]'),
                ($2,$3,'new','{\"time_limit\":3}','default','[{},{}]')",
    )
    .bind(old)
    .bind(new)
    .bind(problem)
    .execute(&pool)
    .await
    .unwrap();

    let activate = format!("/api/problems/{problem}/active-version");
    send_json(
        &staff,
        Method::PUT,
        &activate,
        json!({"version_id":old}),
        StatusCode::OK,
    )
    .await;
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM events WHERE entity_id=$1")
            .bind(problem)
            .fetch_one(&pool)
            .await
            .unwrap(),
        0
    );
    sqlx::query("INSERT INTO contest_problems(contest_id,problem_id,short_name) VALUES ($1,$3,'A'),($2,$3,'B')")
        .bind(a).bind(b).bind(problem).execute(&pool).await.unwrap();

    let baseline = Uuid::now_v7();
    let other_baseline = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO events(id,contest_id,entity_type,entity_id,op,payload)
         VALUES ($1,$3,'contests',$3,'update','{}'),($2,$4,'contests',$4,'update','{}')",
    )
    .bind(baseline)
    .bind(other_baseline)
    .bind(a)
    .bind(b)
    .execute(&pool)
    .await
    .unwrap();
    send_json(
        &staff,
        Method::PUT,
        &activate,
        json!({"version_id":new}),
        StatusCode::OK,
    )
    .await;
    send_json(
        &staff,
        Method::PUT,
        &activate,
        json!({"version_id":new}),
        StatusCode::OK,
    )
    .await;

    let events: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT id,contest_id FROM events WHERE id>$1 AND entity_id=$2 AND entity_type='problems' AND op='update' ORDER BY contest_id",
    )
    .bind(baseline)
    .bind(problem)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(events.iter().map(|e| e.1).collect::<Vec<_>>(), [a, b]);
    for (event, cid) in events {
        let baseline = if cid == a { baseline } else { other_baseline };
        assert_eq!(event.get_version_num(), 7);
        let r = staff
            .clone()
            .oneshot(
                Request::get(format!(
                    "/api/ccs/contests/{cid}/event-feed?since_token={baseline}&strict=true"
                ))
                .body(Body::empty())
                .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let mut body = r.into_body().into_data_stream();
        let chunk = tokio::time::timeout(Duration::from_secs(3), body.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let update: Value = serde_json::from_slice(&chunk).unwrap();
        assert_eq!(update["type"], "problems");
        assert_eq!(update["id"], problem.to_string());
        assert_eq!(update["token"], event.to_string());
        assert_eq!(update["data"]["time_limit"], 3);
        assert_eq!(update["data"]["test_data_count"], 2);
    }
}
