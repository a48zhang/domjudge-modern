use domjudge_judging::{read_archive_sources, ArchiveSourceError};
use object_store::{memory::InMemory, path::Path, ObjectStore};
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use uuid::{uuid, Uuid};

const CONTEST: Uuid = uuid!("10000000-0000-7000-8000-000000000004");
const OTHER: Uuid = uuid!("10000000-0000-7000-8000-000000000005");
const FIRST: Uuid = uuid!("40000000-0000-7000-8000-000000000001");
const SECOND: Uuid = uuid!("40000000-0000-7000-8000-000000000002");
const FOREIGN: Uuid = uuid!("40000000-0000-7000-8000-000000000003");
const REFERENCE: Uuid = uuid!("40000000-0000-7000-8000-000000000004");

#[tokio::test]
#[ignore = "requires a fresh migrated disposable PostgreSQL database via DJ_JUDGING_TEST_URL"]
async fn archive_sources_preserve_rank_scope_and_total_bytes() {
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
    let store = InMemory::new();
    let contents: [&'static [u8]; 3] = [b"abc", b"\x00\xff", b"DEF"];
    let mut hashes = Vec::new();
    for content in contents {
        let hash = hex::encode(Sha256::digest(content));
        store
            .put(&Path::from(format!("blobs/sha256/{hash}")), content.into())
            .await
            .unwrap();
        hashes.push(hash);
    }
    let ordered = json!([{"name":"z.cpp","sha256":hashes[0]}, {"name":"a.h","sha256":hashes[1]}]);
    let single = json!([{"name":"main.cpp","sha256":hashes[2]}]);
    for (id, contest, scope, files) in [
        (FIRST, CONTEST, "contest", &ordered),
        (SECOND, CONTEST, "contest", &single),
        (FOREIGN, OTHER, "contest", &single),
        (REFERENCE, CONTEST, "reference", &single),
    ] {
        sqlx::query(
            "INSERT INTO submissions(id,contest_id,scope_type,problem_id,problem_version_id,language_id,user_id,files_manifest)
             VALUES ($1,$2,$3,'30000000-0000-7000-8000-000000000001',
                     '30000000-0000-7000-8000-000000000002','30000000-0000-7000-8000-000000000003',
                     '10000000-0000-7000-8000-000000000003',$4)",
        )
        .bind(id).bind(contest).bind(scope).bind(files)
        .execute(&db).await.unwrap();
    }
    let ids = [SECOND, FIRST];
    assert_eq!(
        read_archive_sources(&db, &store, CONTEST, &ids, 8)
            .await
            .unwrap(),
        [
            (SECOND, vec![("main.cpp".into(), contents[2].to_vec())]),
            (
                FIRST,
                vec![
                    ("z.cpp".into(), contents[0].to_vec()),
                    ("a.h".into(), contents[1].to_vec())
                ]
            ),
        ]
    );
    assert_eq!(
        read_archive_sources(&db, &store, CONTEST, &ids, 7).await,
        Err(ArchiveSourceError::TooLarge)
    );
    for excluded in [FOREIGN, REFERENCE] {
        assert_eq!(
            read_archive_sources(&db, &store, CONTEST, &[FIRST, excluded], 8).await,
            Err(ArchiveSourceError::Missing)
        );
    }
    assert_eq!(
        read_archive_sources(&db, &InMemory::new(), CONTEST, &ids, 8).await,
        Err(ArchiveSourceError::Unavailable)
    );
}
