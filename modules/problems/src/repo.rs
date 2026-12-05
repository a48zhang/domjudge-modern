use crate::logic::{blob_key, Manifest};
use bytes::Bytes;
use futures_util::{stream, TryStreamExt};
use object_store::{aws::AmazonS3Builder, ObjectStore};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{FromRow, PgPool};
use std::{env, sync::Arc};
use uuid::Uuid;

#[derive(Debug, Serialize, FromRow, utoipa::ToSchema)]
pub struct Problem {
    pub id: Uuid,
    pub external_id: String,
    pub name: String,
    pub active_version_id: Option<Uuid>,
    pub visibility: String,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct ProblemInput {
    pub external_id: String,
    pub name: String,
    #[serde(default = "private")]
    pub visibility: String,
}

fn private() -> String {
    "private".into()
}

#[derive(Debug, Serialize, FromRow, utoipa::ToSchema)]
pub struct Version {
    pub id: Uuid,
    pub problem_id: Uuid,
    pub manifest_hash: String,
    pub limits: Value,
    pub validation_mode: String,
    pub testcases: Value,
    pub statement_blob_key: Option<String>,
    pub created_at: String,
}

const PROBLEM_FIELDS: &str = "id, external_id, name, active_version_id, visibility";
const VERSION_FIELDS: &str = "id, problem_id, manifest_hash, limits, validation_mode, testcases, statement_blob_key, created_at::text AS created_at";

#[derive(Debug, Serialize, Deserialize, FromRow, utoipa::ToSchema)]
pub struct Language {
    pub id: Uuid,
    pub name: String,
    pub extensions: Vec<String>,
    pub entry_point_required: bool,
    pub time_factor: f64,
    pub compile_exec_hash: String,
    pub allow_submit: bool,
    pub memory_limit_mib: Option<i64>,
    pub output_limit_mib: Option<i64>,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct LanguageInput {
    pub name: String,
    pub extensions: Vec<String>,
    pub entry_point_required: bool,
    pub time_factor: f64,
    pub compile_exec_hash: String,
    pub allow_submit: bool,
    pub memory_limit_mib: Option<i64>,
    pub output_limit_mib: Option<i64>,
}

#[derive(Debug, Serialize, FromRow, utoipa::ToSchema)]
pub struct Executable {
    pub id: Uuid,
    pub name: String,
    #[sqlx(rename = "type")]
    pub kind: String,
    pub archive_blob_key: String,
    pub sha256: String,
}

pub fn store_from_env() -> Result<Arc<dyn ObjectStore>, object_store::Error> {
    let mut b = AmazonS3Builder::from_env().with_bucket_name(
        env::var("DOJ_S3_BUCKET")
            .or_else(|_| env::var("AWS_BUCKET"))
            .unwrap_or_default(),
    );
    if let Ok(region) = env::var("DOJ_S3_REGION") {
        b = b.with_region(region);
    }
    if let Ok(endpoint) = env::var("DOJ_S3_ENDPOINT") {
        let use_http = endpoint.starts_with("http://");
        b = b.with_endpoint(endpoint).with_allow_http(use_http);
    }
    Ok(Arc::new(b.build()?))
}

pub async fn upload(
    store: Arc<dyn ObjectStore>,
    blobs: impl IntoIterator<Item = (String, Bytes)>,
) -> Result<(), object_store::Error> {
    stream::iter(blobs.into_iter().map(Ok::<_, object_store::Error>))
        .map_ok(|(key, data)| {
            let store = store.clone();
            async move {
                store
                    .put(&object_store::path::Path::from(key), data.into())
                    .await?;
                Ok(())
            }
        })
        .try_buffer_unordered(8)
        .try_collect::<Vec<()>>()
        .await?;
    Ok(())
}

pub async fn manifest(
    store: &dyn ObjectStore,
    hash: &str,
) -> Result<Manifest, super::api::ApiError> {
    let result = store
        .get(&object_store::path::Path::from(blob_key(hash)))
        .await?;
    Ok(serde_json::from_slice(&result.bytes().await?)?)
}

pub async fn list(pool: &PgPool, staff: bool) -> Result<Vec<Problem>, sqlx::Error> {
    sqlx::query_as(&format!("SELECT {PROBLEM_FIELDS} FROM problems WHERE $1 OR visibility = 'public' ORDER BY external_id"))
        .bind(staff).fetch_all(pool).await
}

pub async fn find(pool: &PgPool, id: Uuid, staff: bool) -> Result<Problem, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {PROBLEM_FIELDS} FROM problems WHERE id = $1 AND ($2 OR visibility = 'public')"
    ))
    .bind(id)
    .bind(staff)
    .fetch_one(pool)
    .await
}

pub async fn create(pool: &PgPool, p: ProblemInput) -> Result<Problem, sqlx::Error> {
    sqlx::query_as(&format!("INSERT INTO problems (id, external_id, name, visibility) VALUES ($1,$2,$3,$4) RETURNING {PROBLEM_FIELDS}"))
        .bind(Uuid::now_v7()).bind(p.external_id).bind(p.name).bind(p.visibility).fetch_one(pool).await
}

pub async fn upsert_catalog(
    db: &mut sqlx::PgConnection,
    p: ProblemInput,
    time_limit: Option<f64>,
) -> Result<Uuid, sqlx::Error> {
    sqlx::query_scalar("INSERT INTO problems (id, external_id, name, visibility, catalog_time_limit) VALUES ($1,$2,$3,$4,$5) ON CONFLICT (external_id) DO UPDATE SET name=EXCLUDED.name,catalog_time_limit=EXCLUDED.catalog_time_limit RETURNING id")
        .bind(Uuid::now_v7()).bind(p.external_id).bind(p.name).bind(p.visibility).bind(time_limit).fetch_one(db).await
}

pub async fn catalog_time_limit(pool: &PgPool, id: Uuid) -> Result<Option<f64>, sqlx::Error> {
    sqlx::query_scalar("SELECT catalog_time_limit FROM problems WHERE id=$1")
        .bind(id)
        .fetch_one(pool)
        .await
}

pub async fn get_or_create_catalog(pool: &PgPool, p: ProblemInput) -> Result<Problem, sqlx::Error> {
    sqlx::query_as(&format!("INSERT INTO problems (id, external_id, name, visibility) VALUES ($1,$2,$3,$4) ON CONFLICT (external_id) DO UPDATE SET name=problems.name RETURNING {PROBLEM_FIELDS}"))
        .bind(Uuid::now_v7()).bind(p.external_id).bind(p.name).bind(p.visibility).fetch_one(pool).await
}

pub async fn update(pool: &PgPool, id: Uuid, p: ProblemInput) -> Result<Problem, sqlx::Error> {
    sqlx::query_as(&format!("UPDATE problems SET external_id=$2,name=$3,visibility=$4 WHERE id=$1 RETURNING {PROBLEM_FIELDS}"))
        .bind(id).bind(p.external_id).bind(p.name).bind(p.visibility).fetch_one(pool).await
}

pub async fn list_versions(pool: &PgPool, problem_id: Uuid) -> Result<Vec<Version>, sqlx::Error> {
    sqlx::query_as(&format!("SELECT {VERSION_FIELDS} FROM problem_versions WHERE problem_id = $1 ORDER BY created_at DESC,id DESC"))
        .bind(problem_id).fetch_all(pool).await
}

pub async fn find_version(
    pool: &PgPool,
    problem_id: Uuid,
    id: Uuid,
) -> Result<Version, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {VERSION_FIELDS} FROM problem_versions WHERE problem_id = $1 AND id = $2"
    ))
    .bind(problem_id)
    .bind(id)
    .fetch_one(pool)
    .await
}

pub async fn insert_version(
    pool: &PgPool,
    problem_id: Uuid,
    manifest_hash: &str,
    m: &Manifest,
) -> Result<Version, sqlx::Error> {
    let result = sqlx::query_as(&format!(
        "INSERT INTO problem_versions (id,problem_id,manifest_hash,limits,validation_mode,testcases,statement_blob_key)
         VALUES ($1,$2,$3,$4,$5,$6,$7) ON CONFLICT (problem_id,manifest_hash) DO NOTHING RETURNING {VERSION_FIELDS}"
    )).bind(Uuid::now_v7()).bind(problem_id).bind(manifest_hash)
        .bind(sqlx::types::Json(&m.limits)).bind(&m.validation_mode)
        .bind(sqlx::types::Json(&m.testcases)).bind(m.statements.first().map(|s| &s.key)).fetch_optional(pool).await?;
    if let Some(row) = result {
        return Ok(row);
    }
    sqlx::query_as(&format!(
        "SELECT {VERSION_FIELDS} FROM problem_versions WHERE problem_id=$1 AND manifest_hash=$2"
    ))
    .bind(problem_id)
    .bind(manifest_hash)
    .fetch_one(pool)
    .await
}

pub async fn activate(pool: &PgPool, id: Uuid, version_id: Uuid) -> Result<Problem, sqlx::Error> {
    #[derive(FromRow)]
    struct Activation {
        #[sqlx(flatten)]
        problem: Problem,
        changed: bool,
    }

    let mut tx = pool.begin().await?;
    let activation: Activation = sqlx::query_as(&format!(
        "WITH prior AS MATERIALIZED (
             SELECT {PROBLEM_FIELDS} FROM problems WHERE id=$1 FOR UPDATE
         ), changed AS (
             UPDATE problems SET active_version_id=$2 WHERE id=$1
               AND (SELECT active_version_id FROM prior) IS DISTINCT FROM $2
               AND EXISTS (SELECT 1 FROM problem_versions WHERE problem_id=$1 AND id=$2)
             RETURNING {PROBLEM_FIELDS}
         )
         SELECT changed.*, true AS changed FROM changed
         UNION ALL
         SELECT prior.*, false AS changed FROM prior WHERE active_version_id=$2"
    ))
    .bind(id)
    .bind(version_id)
    .fetch_one(&mut *tx)
    .await?;
    if !activation.changed {
        tx.commit().await?;
        return Ok(activation.problem);
    }

    // Keep the live CCS/UI notifications atomic with the version pointer.
    let contests: Vec<Uuid> =
        sqlx::query_scalar("SELECT contest_id FROM contest_problems WHERE problem_id=$1")
            .bind(id)
            .fetch_all(&mut *tx)
            .await?;
    if !contests.is_empty() {
        let event_ids: Vec<_> = contests.iter().map(|_| Uuid::now_v7()).collect();
        sqlx::query(
            "INSERT INTO events (id,contest_id,entity_type,entity_id,op,payload)
             SELECT changes.id,cp.contest_id,'problems',$1,'update',to_jsonb(cp)-'tenant_id'
             FROM unnest($2::uuid[],$3::uuid[]) AS changes(id,contest_id)
             JOIN contest_problems cp ON cp.contest_id=changes.contest_id AND cp.problem_id=$1",
        )
        .bind(id)
        .bind(&event_ids)
        .bind(&contests)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(activation.problem)
}

pub async fn list_languages(pool: &PgPool, staff: bool) -> Result<Vec<Language>, sqlx::Error> {
    sqlx::query_as("SELECT * FROM languages WHERE $1 OR allow_submit ORDER BY name")
        .bind(staff)
        .fetch_all(pool)
        .await
}

pub async fn save_language(
    pool: &PgPool,
    id: Uuid,
    l: LanguageInput,
) -> Result<Language, sqlx::Error> {
    sqlx::query_as(
        "INSERT INTO languages (id,name,extensions,entry_point_required,time_factor,compile_exec_hash,allow_submit,memory_limit_mib,output_limit_mib)
         SELECT $1,$2,$3,$4,$5,$6,$7,$8,$9 FROM executables WHERE type='compile' AND sha256=$6 LIMIT 1
         ON CONFLICT (id) DO UPDATE SET name=excluded.name, extensions=excluded.extensions, entry_point_required=excluded.entry_point_required,
         time_factor=excluded.time_factor, compile_exec_hash=excluded.compile_exec_hash, allow_submit=excluded.allow_submit,
         memory_limit_mib=excluded.memory_limit_mib, output_limit_mib=excluded.output_limit_mib RETURNING *"
    ).bind(id).bind(l.name).bind(l.extensions).bind(l.entry_point_required).bind(l.time_factor)
        .bind(l.compile_exec_hash).bind(l.allow_submit).bind(l.memory_limit_mib).bind(l.output_limit_mib)
        .fetch_one(pool).await
}

pub async fn list_executables(pool: &PgPool) -> Result<Vec<Executable>, sqlx::Error> {
    sqlx::query_as("SELECT * FROM executables ORDER BY type,name,id")
        .fetch_all(pool)
        .await
}

/// Exact registry name, at most two rows to detect ambiguous versions.
pub(crate) async fn named_executables(
    pool: &PgPool,
    kind: &str,
    name: &str,
) -> Result<Vec<Executable>, sqlx::Error> {
    sqlx::query_as("SELECT * FROM executables WHERE type=$1 AND name=$2 LIMIT 2")
        .bind(kind)
        .bind(name)
        .fetch_all(pool)
        .await
}

pub async fn insert_executable(
    pool: &PgPool,
    name: String,
    kind: String,
    sha256: String,
) -> Result<Executable, sqlx::Error> {
    sqlx::query_as(
        "INSERT INTO executables (id,name,type,archive_blob_key,sha256) VALUES ($1,$2,$3,$4,$5)
         ON CONFLICT (type,name,sha256) DO UPDATE SET name=excluded.name RETURNING *",
    )
    .bind(Uuid::now_v7())
    .bind(name)
    .bind(kind)
    .bind(blob_key(&sha256))
    .bind(sha256)
    .fetch_one(pool)
    .await
}
