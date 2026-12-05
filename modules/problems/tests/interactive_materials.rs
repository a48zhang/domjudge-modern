use axum::{
    Extension, Router,
    body::{Body, Bytes, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use domjudge_problems::api::router_with_store;
use identity::{AuthContext, Role};
use object_store::memory::InMemory;
use serde_json::{Value, json};
use sqlx::postgres::PgPoolOptions;
use std::{
    io::{Cursor, Read, Write},
    sync::Arc,
};
use tower::ServiceExt;
use uuid::Uuid;
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

const TRANSCRIPT: &[u8] = b"< public question\n> public response\n";
const PUBLIC_INPUT: &[u8] = b"downloadable sample\n";
const PUBLIC_ANSWER: &[u8] = b"downloadable answer\n";

async fn send(
    app: &Router,
    method: Method,
    url: &str,
    kind: &str,
    body: impl Into<Body>,
    expect: StatusCode,
) -> Bytes {
    let response = app.clone().oneshot(
        Request::builder()
            .method(method)
            .uri(url)
            .header("content-type", kind)
            .body(body.into())
            .unwrap(),
    ).await.unwrap();
    let code = response.status();
    let body = to_bytes(response.into_body(), 2_000_000).await.unwrap();
    assert_eq!(code, expect, "{url}: {}", String::from_utf8_lossy(&body));
    body
}

#[tokio::test]
#[ignore = "requires an isolated DJ_PG_URL for the problem API"]
async fn interactive_sample_downloads_publish_only_explicit_material() {
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .connect(&std::env::var("DJ_PG_URL").unwrap()).await.unwrap();
    let schema = format!("p_{}", Uuid::now_v7().simple());
    sqlx::raw_sql(&format!("CREATE SCHEMA {schema}; SET search_path TO {schema};"))
        .execute(&pool).await.unwrap();
    sqlx::raw_sql(concat!(
        include_str!("../../../migrations/0000_events.sql"),
        include_str!("../../../migrations/0002_problems.sql"),
        include_str!("../../../migrations/0003_contest.sql"),
    ))
        .execute(&pool).await.unwrap();
    let public = router_with_store(pool.clone(), Arc::new(InMemory::new()));
    let jury = public.clone().layer(Extension(AuthContext {
        user_id: Some(Uuid::now_v7()),
        roles: vec![Role::Jury],
    }));
    let new = send(&jury, Method::POST, "/api/problems", "application/json",
                   json!({"external_id":"interactive","name":"Interactive","visibility":"public"}).to_string(),
                   StatusCode::CREATED).await;
    let problem: Value = serde_json::from_slice(&new).unwrap();
    let path = format!("/api/problems/{}", problem["id"].as_str().unwrap());

    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in [
        ("problem.yaml", b"name: Interactive\nvalidation: custom interactive\n".as_slice()),
        ("output_validators/judge/run", b"#!/bin/sh\nexit 42\n"),
        ("data/sample/a.in", b"judge-only input a"),
        ("data/sample/a.ans", b"judge-only answer a"),
        ("data/sample/a.interaction", TRANSCRIPT),
        ("data/sample/a.in.download", PUBLIC_INPUT),
        ("data/sample/a.ans.download", PUBLIC_ANSWER),
        ("data/sample/b.in", b"judge-only input b"),
        ("data/sample/b.ans", b"judge-only answer b"),
        ("data/sample/c.interaction", b"< transcript with no judge pair\n"),
        ("data/secret/z.in", b"private input"),
        ("data/secret/z.ans", b"private answer"),
        ("data/secret/z.interaction", b"< private transcript\n"),
    ] {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(bytes).unwrap();
    }
    let created = send(&jury, Method::POST, &format!("{path}/versions"), "application/zip",
                       zip.finish().unwrap().into_inner(), StatusCode::CREATED).await;
    let version: Value = serde_json::from_slice(&created).unwrap();
    send(&jury, Method::PUT, &format!("{path}/active-version"), "application/json",
         json!({"version_id":version["id"]}).to_string(), StatusCode::OK).await;
    let materials: Value = serde_json::from_slice(&send(
        &public, Method::GET, &format!("{path}/materials"), "", Body::empty(), StatusCode::OK
    ).await).unwrap();
    assert_eq!(materials["samples"], json!([]));

    let transcripts = materials["sample_interactions"].as_array().unwrap();
    assert_eq!(transcripts.iter().map(|x| x["path"].as_str().unwrap()).collect::<Vec<_>>(),
               ["data/sample/a.interaction", "data/sample/c.interaction"]);
    let fetch = |blob: &Value| format!("{path}/materials/{}", blob["sha256"].as_str().unwrap());
    assert_eq!(&send(&public, Method::GET, &fetch(&transcripts[0]), "", Body::empty(), StatusCode::OK).await[..], TRANSCRIPT);
    let downloads = materials["sample_downloads"].as_array().unwrap();
    assert_eq!(downloads.len(), 2);
    for test in version["testcases"].as_array().unwrap() {
        for kind in ["input", "answer"] {
            send(&public, Method::GET, &fetch(&test[kind]), "", Body::empty(), StatusCode::NOT_FOUND).await;
        }
    }

    let samples = send(&public, Method::GET, &format!("{path}/samples.zip"), "",
                       Body::empty(), StatusCode::OK).await;
    let mut archive = ZipArchive::new(Cursor::new(samples)).unwrap();
    assert_eq!(archive.len(), 4);
    for (name, expected) in [
        ("a.in", PUBLIC_INPUT),
        ("a.ans", PUBLIC_ANSWER),
        ("a.interaction", TRANSCRIPT),
        ("c.interaction", b"< transcript with no judge pair\n"),
    ] {
        let mut actual = Vec::new();
        archive.by_name(name).unwrap().read_to_end(&mut actual).unwrap();
        assert_eq!(actual, expected);
    }
    let staff_package = send(&jury, Method::GET, &format!("{path}/versions/{}/package.zip",
                             version["id"].as_str().unwrap()), "", Body::empty(), StatusCode::OK).await;
    let mut original = ZipArchive::new(Cursor::new(staff_package)).unwrap();
    let mut judge_input = String::new();
    original.by_name("data/sample/a.in").unwrap().read_to_string(&mut judge_input).unwrap();
    assert_eq!(judge_input, "judge-only input a");
    sqlx::raw_sql(&format!("DROP SCHEMA {schema} CASCADE;")).execute(&pool).await.unwrap();
}

#[tokio::test]
#[ignore = "requires an isolated DJ_PG_URL for the problem API"]
async fn batch_sample_downloads_honor_modern_overrides_only() {
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .connect(&std::env::var("DJ_PG_URL").unwrap())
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
    let public = router_with_store(pool.clone(), Arc::new(InMemory::new()));
    let jury = public.clone().layer(Extension(AuthContext {
        user_id: Some(Uuid::now_v7()),
        roles: vec![Role::Jury],
    }));
    let new = send(
        &jury,
        Method::POST,
        "/api/problems",
        "application/json",
        json!({"external_id":"batch","name":"Batch","visibility":"public"}).to_string(),
        StatusCode::CREATED,
    )
    .await;
    let problem: Value = serde_json::from_slice(&new).unwrap();
    let path = format!("/api/problems/{}", problem["id"].as_str().unwrap());

    for modern in [true, false] {
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        let metadata: &[u8] = if modern {
            b"problem_format_version: 2025-09\nname: Batch\n"
        } else {
            b"name: Batch\n"
        };
        for (name, bytes) in [
            ("problem.yaml", metadata),
            ("data/sample/a.in", b"1\n"),
            ("data/sample/a.ans", b"2\n"),
            ("data/sample/a.in.download", b"3\n"),
            ("data/sample/a.in.statement", b"3\n"),
            ("data/sample/a.out", b"6\n"),
            ("data/sample/b.in", b"4\n"),
            ("data/sample/b.ans", b"8\n"),
            ("data/sample/b.ans.statement", b"80\n"),
            ("data/sample/b.ans.download", b"80\n"),
            ("data/secret/z.in", b"11\n"),
            ("data/secret/z.ans", b"22\n"),
        ] {
            writer
                .start_file(name, SimpleFileOptions::default())
                .unwrap();
            writer.write_all(bytes).unwrap();
        }
        let created = send(
            &jury,
            Method::POST,
            &format!("{path}/versions"),
            "application/zip",
            writer.finish().unwrap().into_inner(),
            StatusCode::CREATED,
        )
        .await;
        let version: Value = serde_json::from_slice(&created).unwrap();
        send(
            &jury,
            Method::PUT,
            &format!("{path}/active-version"),
            "application/json",
            json!({"version_id":version["id"]}).to_string(),
            StatusCode::OK,
        )
        .await;
        let materials: Value = serde_json::from_slice(
            &send(
                &public,
                Method::GET,
                &format!("{path}/materials"),
                "",
                Body::empty(),
                StatusCode::OK,
            )
            .await,
        )
        .unwrap();
        let download =
            |blob: &Value| format!("{path}/materials/{}", blob["sha256"].as_str().unwrap());
        let files = materials["samples"].as_array().unwrap();
        assert_eq!(files.len(), 2);
        let zipped = send(
            &public,
            Method::GET,
            &format!("{path}/samples.zip"),
            "",
            Body::empty(),
            StatusCode::OK,
        )
        .await;
        let mut samples = ZipArchive::new(Cursor::new(zipped)).unwrap();
        assert_eq!(samples.len(), 4);
        let expected: [&[u8]; 4] = if modern {
            [b"3\n", b"6\n", b"4\n", b"80\n"]
        } else {
            [b"1\n", b"2\n", b"4\n", b"8\n"]
        };
        for (i, side, name, expected) in [
            (0, "input", "a.in", expected[0]),
            (0, "answer", "a.ans", expected[1]),
            (1, "input", "b.in", expected[2]),
            (1, "answer", "b.ans", expected[3]),
        ] {
            let blob = &files[i][side];
            assert_eq!(blob["path"], format!("data/sample/{name}"));
            let individually = send(
                &public,
                Method::GET,
                &download(blob),
                "",
                Body::empty(),
                StatusCode::OK,
            )
            .await;
            assert_eq!(&individually[..], expected);
            let mut member = Vec::new();
            samples
                .by_name(name)
                .unwrap()
                .read_to_end(&mut member)
                .unwrap();
            assert_eq!(member, expected);
        }
        if modern {
            // The old judging input is still pinned by the version but is no
            // longer selected by the public sample material projection.
            let judging_input = &version["testcases"]
                .as_array()
                .unwrap()
                .iter()
                .find(|case| case["id"] == "data/sample/a")
                .unwrap()["input"];
            send(
                &public,
                Method::GET,
                &download(judging_input),
                "",
                Body::empty(),
                StatusCode::NOT_FOUND,
            )
            .await;
            let raw = send(
                &jury,
                Method::GET,
                &format!(
                    "{path}/versions/{}/package.zip",
                    version["id"].as_str().unwrap()
                ),
                "",
                Body::empty(),
                StatusCode::OK,
            )
            .await;
            let mut raw = ZipArchive::new(Cursor::new(raw)).unwrap();
            for (member, expected) in [
                ("data/sample/a.in", "1\n"),
                ("data/sample/a.in.download", "3\n"),
            ] {
                let mut actual = String::new();
                raw.by_name(member)
                    .unwrap()
                    .read_to_string(&mut actual)
                    .unwrap();
                assert_eq!(actual, expected);
            }
        }
    }
    sqlx::raw_sql(&format!("DROP SCHEMA {schema} CASCADE;"))
        .execute(&pool)
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "requires migrated disposable DJ_PG_URL"]
async fn assigned_private_problem_materials_follow_the_contest_catalog() {
    let pool = PgPoolOptions::new()
        .connect(&std::env::var("DJ_PG_URL").unwrap())
        .await
        .unwrap();
    let api = router_with_store(pool.clone(), Arc::new(InMemory::new()))
        .merge(contest::router(pool.clone()));
    let jury = api.clone().layer(Extension(AuthContext {
        user_id: Some(Uuid::now_v7()),
        roles: vec![Role::Jury],
    }));
    let team_id = Uuid::now_v7();
    let team = api.clone().layer(Extension(AuthContext {
        user_id: Some(team_id),
        roles: vec![Role::Team],
    }));
    let contest = Uuid::now_v7();
    let other_contest = Uuid::now_v7();
    for id in [contest, other_contest] {
        sqlx::query(
            "INSERT INTO contests(id,external_id,name,lifecycle,start_time,start_time_enabled)
             VALUES($1,$1::text,'Fixture','active',now()+interval '1 hour',true)",
        )
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO teams(id,contest_id,user_id,external_id,name) VALUES($1,$2,$3,'team','Fixture Team')")
            .bind(Uuid::now_v7()).bind(id).bind(team_id).execute(&pool).await.unwrap();
    }
    let new: Value = serde_json::from_slice(
        &send(
            &jury, Method::POST, "/api/problems", "application/json",
            json!({"external_id":contest.to_string(),"name":"Scoped materials","visibility":"private"}).to_string(),
            StatusCode::CREATED,
        ).await,
    ).unwrap();
    let problem: Uuid = new["id"].as_str().unwrap().parse().unwrap();
    let base = format!("/api/problems/{problem}");
    sqlx::query("INSERT INTO contest_problems(contest_id,problem_id,short_name) VALUES($1,$2,'A')")
        .bind(contest)
        .bind(problem)
        .execute(&pool)
        .await
        .unwrap();

    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in [
        ("problem.yaml", b"name: Scoped materials\n".as_slice()),
        ("problem_statement/problem.en.pdf", b"%PDF-1.4\nfixture"),
        ("attachments/appendix.pdf", b"%PDF-1.4\nappendix"),
        ("data/sample/a.in", b"1\n"),
        ("data/sample/a.ans", b"2\n"),
        ("data/secret/z.in", b"3\n"),
        ("data/secret/z.ans", b"4\n"),
    ] {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(data).unwrap();
    }
    let version: Value = serde_json::from_slice(
        &send(
            &jury,
            Method::POST,
            &format!("{base}/versions"),
            "application/zip",
            zip.finish().unwrap().into_inner(),
            StatusCode::CREATED,
        )
        .await,
    )
    .unwrap();
    send(
        &jury,
        Method::PUT,
        &format!("{base}/active-version"),
        "application/json",
        json!({"version_id":version["id"]}).to_string(),
        StatusCode::OK,
    )
    .await;
    let scoped = |contest: Uuid| format!("{base}/materials?contest_id={contest}");
    send(
        &team,
        Method::GET,
        &scoped(contest),
        "",
        Body::empty(),
        StatusCode::NOT_FOUND,
    )
    .await;
    sqlx::query("UPDATE contests SET start_time=now()-interval '1 minute' WHERE id=ANY($1)")
        .bind(&[contest, other_contest][..])
        .execute(&pool)
        .await
        .unwrap();

    // Neither globally private metadata nor the wrong contest grants material access.
    for (app, path) in [
        (&api, scoped(contest)),
        (&team, format!("{base}/materials")),
        (&team, scoped(other_contest)),
    ] {
        send(
            app,
            Method::GET,
            &path,
            "",
            Body::empty(),
            StatusCode::NOT_FOUND,
        )
        .await;
    }
    let m: Value = serde_json::from_slice(
        &send(
            &team,
            Method::GET,
            &scoped(contest),
            "",
            Body::empty(),
            StatusCode::OK,
        )
        .await,
    )
    .unwrap();
    let download = |value: &Value| {
        format!(
            "{base}/materials/{}?contest_id={contest}",
            value["sha256"].as_str().unwrap()
        )
    };
    let statement = download(&m["statements"][0]);
    let response = team
        .clone()
        .oneshot(Request::get(statement.as_str()).body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "private, no-store");
    assert_eq!(
        &to_bytes(response.into_body(), 2_000_000).await.unwrap()[..],
        b"%PDF-1.4\nfixture"
    );
    let hidden = version["testcases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|test| test["sample"] == false)
        .unwrap();
    send(
        &team,
        Method::GET,
        &download(&hidden["input"]),
        "",
        Body::empty(),
        StatusCode::NOT_FOUND,
    )
    .await;
    let bytes = send(
        &team,
        Method::GET,
        &format!("{base}/samples.zip?contest_id={contest}"),
        "",
        Body::empty(),
        StatusCode::OK,
    )
    .await;
    let sample_zip = ZipArchive::new(Cursor::new(bytes)).unwrap();
    assert_eq!(
        sample_zip.file_names().collect::<Vec<_>>(),
        ["a.in", "a.ans"]
    );

    let public_materials = format!("{}&public_only=true", scoped(contest));
    let public_catalog = format!("/api/contests/{contest}/problems?public_only=true");
    let public_statement = format!("{statement}&public_only=true");
    for path in [&public_materials, &public_catalog, &public_statement] {
        send(
            &jury,
            Method::GET,
            path,
            "",
            Body::empty(),
            StatusCode::NOT_FOUND,
        )
        .await;
    }
    sqlx::query("UPDATE contests SET public=true,start_time=now()+interval '1 hour' WHERE id=$1")
        .bind(contest)
        .execute(&pool)
        .await
        .unwrap();
    let listed: Value = serde_json::from_slice(
        &send(
            &jury,
            Method::GET,
            "/api/contests?public_only=true",
            "",
            Body::empty(),
            StatusCode::OK,
        )
        .await,
    )
    .unwrap();
    assert!(listed
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["id"] == contest.to_string()));
    assert!(!listed
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["id"] == other_contest.to_string()));
    for path in [&public_materials, &public_catalog, &public_statement] {
        send(
            &jury,
            Method::GET,
            path,
            "",
            Body::empty(),
            StatusCode::NOT_FOUND,
        )
        .await;
    }
    sqlx::query("UPDATE contests SET start_time=now()-interval '1 minute' WHERE id=$1")
        .bind(contest)
        .execute(&pool)
        .await
        .unwrap();
    let catalog: Value = serde_json::from_slice(
        &send(
            &jury,
            Method::GET,
            &public_catalog,
            "",
            Body::empty(),
            StatusCode::OK,
        )
        .await,
    )
    .unwrap();
    assert_eq!(catalog.as_array().unwrap().len(), 1);
    assert_eq!(catalog[0]["id"], problem.to_string());
    send(
        &jury,
        Method::GET,
        &public_materials,
        "",
        Body::empty(),
        StatusCode::OK,
    )
    .await;
    let response = api
        .clone()
        .oneshot(Request::get(public_statement).body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CONTENT_TYPE], "application/pdf");
    assert_eq!(
        response.headers()[header::CACHE_CONTROL],
        "public, max-age=0, s-maxage=5"
    );
    assert_eq!(
        &to_bytes(response.into_body(), 2_000_000).await.unwrap()[..],
        b"%PDF-1.4\nfixture"
    );
    let attachment = format!("{}&public_only=true", download(&m["attachments"][0]));
    let response = api
        .clone()
        .oneshot(Request::get(attachment).body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "private, no-store");
    let public_zip = send(
        &jury,
        Method::GET,
        &format!("{base}/samples.zip?contest_id={contest}&public_only=true"),
        "",
        Body::empty(),
        StatusCode::OK,
    )
    .await;
    assert_eq!(
        ZipArchive::new(Cursor::new(public_zip))
            .unwrap()
            .file_names()
            .collect::<Vec<_>>(),
        ["a.in", "a.ans"]
    );
}
