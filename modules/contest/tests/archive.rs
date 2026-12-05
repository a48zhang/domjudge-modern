use axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
    Extension, Router,
};
use identity::{AuthContext, Role};
use serde_json::Value;
use sqlx::postgres::PgPoolOptions;
use std::io::{Cursor, Read, Write};
use tower::ServiceExt;
use uuid::Uuid;
use zip::{write::SimpleFileOptions, ZipArchive, ZipWriter};

const GROUPS_TSV: &str = "groups\t1\nonsite\tOnsite\n";
// Same school display name, two separate institutional IDs.
const TEAMS_TSV: &str = concat!(
    "teams\t1\n",
    "team1\t42\tonsite\tOne\tExample University\tEU\tUSA\tINST-42\n",
    "team2\t43\tonsite\tTwo\tExample University\tEU\tUSA\tINST-43\n",
);

fn zip_fixture() -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, body) in [
        ("archive/contest.yaml", "id: regional\nname: Regional\nstart_time: 2026-12-06 T10:00:00+08:00\nduration: '5:00:00'\nscoreboard_freeze_duration: '1:00:00'\npenalty_time: 20\n"),
        ("archive/groups.tsv", GROUPS_TSV),
        ("archive/teams.tsv", TEAMS_TSV),
        ("archive/problems.yaml","- id: first-problem\n  label: A\n  rgb: '#112233'\n  points: 2\n- id: not-linked\n  label: B\n"),
        ("archive/accounts.yaml", "sensitive fixture not applied by archive setup import"),
        ("archive/submissions/not-exported/main.c", "sensitive fixture not exported by archive snapshot"),
    ] {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(body.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

async fn send(
    app: &Router,
    method: &str,
    path: &str,
    bytes: impl Into<Body>,
) -> (StatusCode, axum::body::Bytes) {
    let r = app
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header(
                    "content-type",
                    if path.ends_with(".tsv") {
                        "text/plain"
                    } else {
                        "application/zip"
                    },
                )
                .body(bytes.into())
                .unwrap(),
        )
        .await
        .unwrap();
    (
        r.status(),
        to_bytes(r.into_body(), 4_000_000).await.unwrap(),
    )
}

fn contents(zip: &mut ZipArchive<Cursor<axum::body::Bytes>>, key: &str) -> String {
    let mut text = String::new();
    zip.by_name(key).unwrap().read_to_string(&mut text).unwrap();
    text
}

async fn assert_native_roster(db: &sqlx::PgPool, contest: Uuid) {
    let rows: Vec<(String, String, String, String)> = sqlx::query_as(
        "SELECT t.external_id,t.source_id,g.external_id,o.external_id FROM teams t
         JOIN team_categories g ON g.id=t.category_id JOIN affiliations o ON o.id=t.affiliation_id
         WHERE t.contest_id=$1 ORDER BY t.external_id",
    )
    .bind(contest)
    .fetch_all(db)
    .await
    .unwrap();
    assert_eq!(
        rows,
        [
            (
                "team1".to_owned(),
                "42".to_owned(),
                "onsite".to_owned(),
                "INST-42".to_owned()
            ),
            (
                "team2".to_owned(),
                "43".to_owned(),
                "onsite".to_owned(),
                "INST-43".to_owned()
            ),
        ]
    );
}

#[tokio::test]
#[ignore = "requires isolated dev PostgreSQL address in DJ_PG_URL"]
async fn archive_setup_import_and_private_snapshot_export() {
    let db = PgPoolOptions::new()
        .max_connections(1)
        .connect(&std::env::var("DJ_PG_URL").unwrap())
        .await
        .unwrap();
    let schema = format!("contest_archive_{}", Uuid::now_v7().simple());
    sqlx::raw_sql(&format!(
        "CREATE SCHEMA {schema}; SET search_path TO {schema};"
    ))
    .execute(&db)
    .await
    .unwrap();
    for sql in [
        include_str!("../../../migrations/0000_events.sql"),
        include_str!("../../../migrations/0001_identity.sql"),
        include_str!("../../../migrations/0002_problems.sql"),
        include_str!("../../../migrations/0003_contest.sql"),
        include_str!("../../../migrations/0004_judging.sql"),
        include_str!("../../../migrations/0006_judging_run_times.sql"),
        include_str!("../../../migrations/0013_contest_deactivation.sql"),
        include_str!("../../../migrations/0015_clarification_direction.sql"),
        include_str!("../../../migrations/0016_clarification_external_id.sql"),
        include_str!("../../../migrations/0017_judging_external_history.sql"),
        include_str!("../../../migrations/0018_contest_archive_history.sql"),
        include_str!("../../../migrations/0019_contest_archive_clarifications.sql"),
        include_str!("../../../migrations/0020_judging_history_write.sql"),
        include_str!("../../../migrations/0021_contest_archive_clarifications_write.sql"),
        include_str!("../../../migrations/0022_contest_history_orchestration.sql"),
    ] {
        sqlx::raw_sql(sql).execute(&db).await.unwrap();
    }
    sqlx::query("INSERT INTO problems(id,external_id,name) VALUES($1,'first-problem','First')")
        .bind(Uuid::now_v7())
        .execute(&db)
        .await
        .unwrap();
    let app = contest::router(db.clone());
    let jury = app.clone().layer(Extension(AuthContext {
        user_id: Some(Uuid::now_v7()),
        roles: vec![Role::Jury],
    }));
    let team = app.clone().layer(Extension(AuthContext {
        user_id: Some(Uuid::now_v7()),
        roles: vec![Role::Team],
    }));
    let (status, bytes) = send(&jury, "POST", "/api/contests/archive", zip_fixture()).await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "{}",
        String::from_utf8_lossy(&bytes)
    );
    let response: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(response["teams"], 2);
    assert_eq!(response["organizations"], 2);
    assert_eq!(response["groups"], 1);
    assert_eq!(response["problems"], 1);
    assert_eq!(
        response["unlinked_problems"],
        serde_json::json!(["not-linked"])
    );
    assert_eq!(
        response["unapplied_entries"],
        serde_json::json!(["accounts.yaml", "submissions/not-exported/main.c"])
    );
    let id = response["contest_id"].as_str().unwrap();
    let path = format!("/api/contests/{id}/archive");
    assert_native_roster(&db, id.parse().unwrap()).await;
    let direct = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO contests(id,external_id,name) VALUES($1,'direct-roster','Direct roster')",
    )
    .bind(direct)
    .execute(&db)
    .await
    .unwrap();
    for (file, data, expected) in [("groups", GROUPS_TSV, 1), ("teams", TEAMS_TSV, 2)] {
        let (status, body) = send(
            &jury,
            "POST",
            &format!("/api/contests/{direct}/{file}.tsv"),
            data,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
        let imported: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(imported["imported"], expected);
    }
    assert_native_roster(&db, direct).await;
    assert_eq!(
        send(&team, "GET", &path, Body::empty()).await.0,
        StatusCode::FORBIDDEN
    );
    // Archive translation uses event creation time, with the ID as the tie-breaker.
    let older = Uuid::now_v7();
    let tied = Uuid::now_v7();
    let newer = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO events(id,contest_id,entity_type,entity_id,op,payload,created_at) VALUES
        ($1,$4,'teams',$4,'update','{}','2001-01-01T00:00:00Z'),
        ($2,$4,'teams',$4,'update','{}','2000-01-01T00:00:00Z'),
        ($3,$4,'teams',$4,'delete','{}','2000-01-01T00:00:00Z')",
    )
    .bind(older)
    .bind(tied)
    .bind(newer)
    .bind(Uuid::parse_str(id).unwrap())
    .execute(&db)
    .await
    .unwrap();
    let (status, body) = send(&jury, "GET", &path, Body::empty()).await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    let mut archived = ZipArchive::new(Cursor::new(body.clone())).unwrap();
    let metadata: Value = serde_json::from_str(&contents(&mut archived, "contest.json")).unwrap();
    assert_eq!(metadata["id"], "regional");
    assert_eq!(metadata["name"], "Regional");
    let problems: Value = serde_json::from_str(&contents(&mut archived, "problems.json")).unwrap();
    assert_eq!(problems[0]["rgb"], "#112233");
    assert!(archived.by_name("accounts.yaml").is_err());
    assert!(!archived.file_names().any(|f| f.starts_with("submissions/")));
    let feed = contents(&mut archived, "event-feed.ndjson");
    let events = feed
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(events.first().unwrap()["type"], "contest");
    assert!(events[0]["id"].is_null());
    assert_eq!(events.last().unwrap()["type"], "state");
    assert_eq!(events[0]["token"], "1");
    let journal = contents(&mut archived, "domain-event-index.ndjson");
    let indexed = journal
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .collect::<Vec<_>>();
    for (idx, entry) in indexed.iter().enumerate() {
        assert_eq!(entry["sequence"], idx + 1);
    }
    for (idx, event_id) in [tied, newer, older].into_iter().enumerate() {
        assert_eq!(indexed[idx]["event_id"], event_id.to_string());
    }
    assert_eq!(indexed[1]["operation"], "delete");
    let (status, bytes) = send(
        &jury,
        "POST",
        "/api/contests/archive?external_id=copy",
        body,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "{}",
        String::from_utf8_lossy(&bytes)
    );
    let copied: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(copied["external_id"], "copy");
    assert_eq!(copied["teams"], 2);
    assert_eq!(copied["problems"], 1);
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&db)
        .await
        .unwrap();
}
