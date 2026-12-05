use object_store::{memory::InMemory, path::Path, ObjectStore};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use uuid::{uuid, Uuid};

const ACTOR: Uuid = uuid!("10000000-0000-7000-8000-000000000003");
const PROBLEM: Uuid = uuid!("30000000-0000-7000-8000-000000000001");
const VERSION: Uuid = uuid!("30000000-0000-7000-8000-000000000002");
const PYTHON: Uuid = uuid!("20000000-0000-7000-8000-000000000090");

#[tokio::test]
#[ignore = "requires a fresh migrated PostgreSQL database via DJ_JUDGING_TEST_URL"]
async fn portable_reference_selects_explicit_language_and_program_relative_main() {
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
    sqlx::query("INSERT INTO languages (id,name,extensions,compile_exec_hash,allow_submit) VALUES ($1,'Python3',ARRAY['py'],'fixture',true)")
        .bind(PYTHON).execute(&db).await.unwrap();
    sqlx::query(
        r#"UPDATE problem_versions SET testcases='[{"id":"data/secret/one",
        "input":{"sha256":"input"},"answer":{"sha256":"answer"}}]'"#,
    )
    .execute(&db)
    .await
    .unwrap();
    let filelist = |program: &str, files: &[&str]| -> Vec<Value> {
        files
            .iter()
            .map(|file| json!({"path":format!("{program}/{file}"),"sha256":"a".repeat(64)}))
            .collect()
    };
    let manifest = json!({
        "version":"2025-09",
        "reference_submissions":[
            {"path":"submissions/custom/explicit","language":"python3","main_file":"app/selected.py",
             "files":filelist("submissions/custom/explicit",&["aaa.cpp","app/selected.py","app/helper.py"]),
             "expected_verdicts":[]},
            {"path":"submissions/custom/inferred","language":"python3",
             "files":filelist("submissions/custom/inferred",&["a_helper.py","src/Main.py"]),
             "expected_verdicts":[]}
        ]
    });
    let storage = InMemory::new();
    assert_eq!(
        domjudge_judging::schedule_reference_submissions(
            &db, &storage, ACTOR, PROBLEM, VERSION, &manifest
        )
        .await
        .unwrap(),
        2
    );
    let rows: Vec<(String, Uuid, Value, Value)> = sqlx::query_as(
        r#"
        SELECT s.reference_path,s.language_id,s.files_manifest,t.payload
          FROM submissions s JOIN judge_tasks t ON s.active_judging_id=t.judging_id
         WHERE scope_type='reference' AND t.kind='testcase' ORDER BY s.reference_path"#,
    )
    .fetch_all(&db)
    .await
    .unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].1, PYTHON);
    assert_eq!(rows[0].2[1]["name"], "app/selected.py");
    assert_eq!(rows[0].2[2]["name"], "app/helper.py");
    assert_eq!(
        rows[0].3["command"],
        json!(["/usr/bin/python3", "./app/selected.py"])
    );
    assert_eq!(rows[1].1, PYTHON);
    assert_eq!(
        rows[1].3["command"],
        json!(["/usr/bin/python3", "./src/Main.py"])
    );

    let mut conflict = manifest.clone();
    conflict["files"] =
        json!([{"path":"include/python3/main.py","sha256":"b".repeat(64),"executable":false}]);
    assert_eq!(
        domjudge_judging::schedule_reference_submissions(
            &db, &storage, ACTOR, PROBLEM, VERSION, &conflict
        )
        .await
        .unwrap_err(),
        "reference_main_file_conflicts_with_driver"
    );
    let java = uuid!("20000000-0000-7000-8000-000000000091");
    sqlx::query("INSERT INTO languages (id,name,extensions,compile_exec_hash,entry_point_required,allow_submit) VALUES ($1,'Java',ARRAY['java'],$2,true,true)")
        .bind(java).bind("c".repeat(64)).execute(&db).await.unwrap();
    let source = b"/* prepared source */\npackage actual.reference;\npublic class Entry { public static void main(String[] args) {} }";
    let digest = hex::encode(Sha256::digest(source));
    storage
        .put(
            &Path::from(format!("blobs/sha256/{digest}")),
            source.as_slice().into(),
        )
        .await
        .unwrap();
    let jvm = json!({"version":"2025-09","reference_submissions":[{
        "path":"submissions/custom/java","language":"java","main_file":"unrelated/folder/Entry.java",
        "files":[{"path":"submissions/custom/java/unrelated/folder/Entry.java","sha256":digest}],
        "expected_verdicts":[]
    }]});
    assert_eq!(
        domjudge_judging::schedule_reference_submissions(
            &db, &storage, ACTOR, PROBLEM, VERSION, &jvm
        )
        .await
        .unwrap(),
        1
    );
    let (entry,payload):(String,Value)=sqlx::query_as(
        "SELECT s.entry_point,t.payload FROM submissions s JOIN judge_tasks t ON s.active_judging_id=t.judging_id
          WHERE s.reference_path='submissions/custom/java' AND t.kind='compile'")
        .fetch_one(&db).await.unwrap();
    assert_eq!(entry, "actual.reference.Entry");
    assert_eq!(payload["command"][1], "ENTRY_POINT=actual.reference.Entry");
    assert_eq!(payload["files"][0]["name"], "unrelated/folder/Entry.java");
    let main = b"package actual.defaultpkg; public class Main { public static void main(String[] args) {} }";
    let main_digest = hex::encode(Sha256::digest(main));
    storage
        .put(
            &Path::from(format!("blobs/sha256/{main_digest}")),
            main.as_slice().into(),
        )
        .await
        .unwrap();
    let inferred = json!({"version":"2025-09","reference_submissions":[{
        "path":"submissions/custom/jvm-inferred","language":"java",
        "files":[{"path":"submissions/custom/jvm-inferred/a.java","sha256":digest},
                 {"path":"submissions/custom/jvm-inferred/src/Main.java","sha256":main_digest}],
        "expected_verdicts":[]
    }]});
    let mut driver = inferred.clone();
    driver["reference_submissions"][0]["path"] = json!("submissions/custom/jvm-driver");
    driver["reference_submissions"][0]["files"] = json!([{
        "path":"submissions/custom/jvm-driver/Entry.java","sha256":digest
    }]);
    driver["files"] = json!([{
        "path":"include/java/Main.java","sha256":main_digest,"executable":false
    }]);
    for (path, manifest) in [
        ("submissions/custom/jvm-inferred", inferred),
        ("submissions/custom/jvm-driver", driver),
    ] {
        assert_eq!(
            domjudge_judging::schedule_reference_submissions(
                &db, &storage, ACTOR, PROBLEM, VERSION, &manifest
            )
            .await
            .unwrap(),
            1
        );
        let payload: Value = sqlx::query_scalar(
            "SELECT t.payload FROM submissions s JOIN judge_tasks t ON s.active_judging_id=t.judging_id
             WHERE s.reference_path=$1 AND t.kind='compile'")
             .bind(path).fetch_one(&db).await.unwrap();
        assert_eq!(payload["command"][1], "ENTRY_POINT=actual.defaultpkg.Main");
    }
}
