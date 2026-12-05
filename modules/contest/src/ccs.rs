mod clarifications;
mod clock;
mod legacy;
mod runs;
pub(crate) mod shadow;
pub(crate) mod shadow_live;
pub use shadow_live::ShadowUpstream;
mod sources;
mod standard;
mod state_events;
use crate::{require, Error};
use axum::{
    body::Body,
    extract::{Path, Query, State},
    http::header,
    response::{IntoResponse, Response},
    routing::get,
    Extension, Json, Router,
};
use identity::{AuthContext, Role};
use serde::Deserialize;
use serde_json::Value;
use sqlx::PgPool;
pub(crate) use standard::{archive_snapshot, version_info};
use std::{convert::Infallible, time::Duration};
use uuid::Uuid;

const STAFF_ROLES: &[Role] = &[Role::Jury, Role::Admin, Role::ApiReader];
async fn resolve(db: &PgPool, external: &str) -> Result<Uuid, Error> {
    Ok(
        sqlx::query_scalar("SELECT id FROM contests WHERE external_id=$1")
            .bind(external)
            .fetch_one(db)
            .await?,
    )
}
#[utoipa::path(get, path="/api/contests/{external}/info", tag="contest", params(("external" = String, Path)), responses((status=200, description="Success"))) ]
async fn details(
    State(db): State<PgPool>,
    Path(external): Path<String>,
    Extension(auth): Extension<AuthContext>,
) -> Result<Json<Value>, Error> {
    let elevated = STAFF_ROLES.iter().any(|r| auth.has(*r));
    let c=sqlx::query_scalar("SELECT jsonb_build_object('id',external_id,'name',name,'formal_name',name,'start_time',start_time,'duration',CASE WHEN end_time IS NOT NULL AND start_time IS NOT NULL THEN (end_time-start_time)::text END,'scoreboard_freeze_duration',CASE WHEN freeze_time IS NOT NULL AND end_time IS NOT NULL THEN (end_time-freeze_time)::text END) FROM contests WHERE external_id=$1 AND ($2 OR (public AND browsing_open))")
        .bind(external).bind(elevated).fetch_one(&db).await?;
    Ok(Json(c))
}

#[derive(Deserialize)]
struct Cursor {
    since_token: Option<Uuid>,
}
type Event = (
    Uuid,
    String,
    Uuid,
    String,
    Value,
    chrono::DateTime<chrono::Utc>,
);
async fn events(db: &PgPool, id: Uuid, after: Option<Uuid>) -> Result<Vec<Event>, sqlx::Error> {
    sqlx::query_as("SELECT id,entity_type,entity_id,op,payload,created_at FROM events WHERE contest_id=$1 AND ($2::uuid IS NULL OR id>$2) AND entity_type NOT IN ('clarifications','state') ORDER BY id LIMIT 500")
        .bind(id).bind(after).fetch_all(db).await
}
#[utoipa::path(get, path="/api/contests/{external}/event-feed", tag="contest", params(("external" = String, Path), ("since_token" = Option<Uuid>, Query)), responses((status=200, description="Success", body=String))) ]
async fn feed(
    State(db): State<PgPool>,
    Path(external): Path<String>,
    Extension(auth): Extension<AuthContext>,
    Query(cursor): Query<Cursor>,
) -> Result<Response, Error> {
    require(&auth, STAFF_ROLES)?;
    let id = resolve(&db, &external).await?;
    let initial = events(&db, id, cursor.since_token).await?;
    let stream = async_stream::stream! {
        let mut token=cursor.since_token;let mut page=initial;
        loop {
            let full=page.len()==500;
            for (cursor,kind,id,op,data,_) in page{
                token=Some(cursor);
                let payload=if op=="delete"{ Value::Null }else{data};
                let json=serde_json::json!({"token":cursor,"type":kind,"id":id,"data":payload});
                yield Ok::<_,Infallible>(format!("{json}\n"));
            }
            if !full{
                yield Ok::<_,Infallible>("\n".to_string());
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
            match events(&db,id,token).await{Ok(rows)=>page=rows,Err(_)=>break}
        }
    };
    Ok((
        [
            (header::CONTENT_TYPE, "application/x-ndjson"),
            (header::CACHE_CONTROL, "private, no-store"),
        ],
        Body::from_stream(stream),
    )
        .into_response())
}
pub(crate) fn routes() -> Router<PgPool> {
    Router::new()
        .merge(shadow::routes())
        .merge(shadow_live::routes())
        .nest("/api/ccs", standard::routes())
        .nest("/api/v4", legacy::routes())
        .route("/api/contests/{id}/submissions", get(legacy::submissions))
        .route(
            "/api/contests/{id}/submissions/{submission}",
            get(legacy::submission),
        )
        .route(
            "/api/contests/{external}/submissions/{submission}/files",
            get(sources::native_scoped),
        )
        .route(
            "/api/submissions/{submission}/files",
            get(sources::native_unscoped),
        )
        .route("/api/contests/{external}/info", get(details))
        .route("/api/contests/{external}/event-feed", get(feed))
}
