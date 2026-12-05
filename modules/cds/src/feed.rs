use futures_util::StreamExt;
use reqwest::{header, Client};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::PgPool;
use std::time::Duration;
use uuid::Uuid;

use crate::{Cds, Error};

const TYPES: &[&str] = &[
    "contest",
    "contests",
    "state",
    "judgement-types",
    "languages",
    "problems",
    "groups",
    "organizations",
    "teams",
    "persons",
    "accounts",
    "submissions",
    "judgements",
    "runs",
    "clarifications",
    "awards",
    "commentary",
    "resolve-info",
];

pub(crate) fn supports(kind: &str) -> bool {
    TYPES.contains(&kind)
}
pub(crate) fn singleton(kind: &str) -> bool {
    matches!(kind, "contest" | "contests" | "state" | "resolve-info")
}
pub(crate) fn public(kind: &str) -> bool {
    supports(kind)
        && !matches!(
            kind,
            "accounts" | "persons" | "clarifications" | "resolve-info"
        )
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct Event {
    #[serde(rename = "type")]
    pub kind: String,
    pub id: Option<String>,
    pub data: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
}

impl Event {
    fn projection_kind(&self) -> &str {
        // Core CCS emits an identified `contests` bootstrap event. The CDS
        // resource it describes remains the contest singleton.
        if self.kind == "contests" {
            "contest"
        } else {
            &self.kind
        }
    }

    fn projection_id(&self) -> Option<&str> {
        if self.kind == "contests" {
            None
        } else {
            self.id.as_deref()
        }
    }

    fn projected(&self) -> Result<(&str, Vec<Value>), Error> {
        match (self.projection_id(), &self.data) {
            (Some(id), Some(body)) if body.is_object() => {
                Ok(("item", vec![json!({"id":id,"body":body})]))
            }
            (Some(_), None) => Ok(("item", vec![])),
            (None, Some(body)) if singleton(&self.kind) && body.is_object() => {
                Ok(("singleton", vec![json!({"id":"","body":body})]))
            }
            (None, None) if singleton(&self.kind) => Ok(("singleton", vec![])),
            (None, Some(Value::Array(items))) if !singleton(&self.kind) => {
                let items = items
                    .iter()
                    .map(|item| {
                        let id = item
                            .get("id")
                            .and_then(Value::as_str)
                            .ok_or(Error::Bad("ccs_collection_item_needs_id"))?;
                        Ok(json!({"id":id,"body":item}))
                    })
                    .collect::<Result<_, Error>>()?;
                Ok(("collection", items))
            }
            (None, None) if !singleton(&self.kind) => Ok(("collection", vec![])),
            _ => Err(Error::Bad("invalid_ccs_event_data")),
        }
    }
}

pub(crate) async fn accept(
    cds: &Cds,
    contest: &str,
    surface: &str,
    event: &Event,
) -> Result<(), Error> {
    apply(&cds.db, contest, surface, event).await?;
    crate::reaction::observe(cds, contest, surface, event).await
}

/// The pinned Resolver uses PUT replacement of one contest-scoped control object.
pub(crate) async fn save_resolve_info(
    db: &PgPool,
    contest: &str,
    data: Value,
) -> Result<Value, Error> {
    sqlx::query_scalar(
        "WITH head AS (
           INSERT INTO cds_positions(contest_id,surface,version)
           SELECT $1,'restricted',1
           WHERE EXISTS(SELECT FROM cds_entities WHERE contest_id=$1 AND surface='restricted' AND kind='contest' AND external_id='')
           ON CONFLICT(contest_id,surface) DO UPDATE SET version=cds_positions.version+1
           RETURNING contest_id,version
         ), saved AS (
           INSERT INTO cds_entities(contest_id,surface,kind,external_id,body)
           SELECT contest_id,'restricted','resolve-info','',$2 FROM head
           ON CONFLICT(contest_id,surface,kind,external_id) DO UPDATE SET body=EXCLUDED.body
           RETURNING contest_id,body
         ), event AS (
           INSERT INTO cds_events(id,contest_id,surface,position,payload)
           SELECT $3,saved.contest_id,'restricted',head.version,jsonb_build_object('type','resolve-info','data',saved.body)
           FROM saved JOIN head USING(contest_id)
         )
         SELECT body FROM saved")
        .bind(contest).bind(data).bind(Uuid::now_v7())
        .fetch_optional(db).await?.ok_or(Error::Missing)
}

async fn apply(db: &PgPool, contest: &str, surface: &str, event: &Event) -> Result<(), Error> {
    if !supports(&event.kind)
        || event.kind == "accounts"
        || (surface == "public" && !public(&event.kind))
    {
        return Ok(());
    }
    let (mode, items) = event.projected()?;
    sqlx::query(
        "WITH head AS (
           INSERT INTO cds_positions (contest_id, surface, version) VALUES ($1, $2, 1)
           ON CONFLICT (contest_id, surface) DO UPDATE SET version = cds_positions.version + 1
           RETURNING version
         ), written AS (
           INSERT INTO cds_events (id, contest_id, surface, position, upstream_token, payload)
           SELECT $3, $1, $2, version, $4, $5 FROM head
           ON CONFLICT (contest_id, surface, upstream_token) DO NOTHING
           RETURNING id
         ), inputs AS (
           SELECT i.id, i.body FROM jsonb_to_recordset($6::jsonb) AS i(id text, body jsonb)
         ), removed AS (
           DELETE FROM cds_entities e WHERE e.contest_id = $1 AND e.surface = $2 AND e.kind = $7
             AND EXISTS (SELECT 1 FROM written)
             AND ($8 = 'collection' OR e.external_id = $9)
             AND NOT EXISTS (SELECT 1 FROM inputs i WHERE i.id = e.external_id)
         )
         INSERT INTO cds_entities (contest_id, surface, kind, external_id, body)
         SELECT $1, $2, $7, i.id, i.body FROM inputs i CROSS JOIN written
         ON CONFLICT (contest_id, surface, kind, external_id) DO UPDATE SET body = EXCLUDED.body",
    )
    .bind(contest)
    .bind(surface)
    .bind(Uuid::now_v7())
    .bind(&event.token)
    .bind(serde_json::to_value(event)?)
    .bind(json!(items))
    .bind(event.projection_kind())
    .bind(mode)
    .bind(event.projection_id().unwrap_or(""))
    .execute(db)
    .await?;
    Ok(())
}

pub(crate) async fn cursor(
    db: &PgPool,
    contest: &str,
    surface: &str,
) -> Result<Option<String>, Error> {
    Ok(sqlx::query_scalar("SELECT upstream_token FROM cds_events
      WHERE contest_id=$1 AND surface=$2 AND upstream_token IS NOT NULL ORDER BY position DESC LIMIT 1")
      .bind(contest).bind(surface).fetch_optional(db).await?)
}

pub(crate) async fn entities(
    db: &PgPool,
    contest: &str,
    surface: &str,
    kind: &str,
) -> Result<Vec<Value>, Error> {
    Ok(sqlx::query_scalar("SELECT body FROM cds_entities WHERE contest_id=$1 AND surface=$2 AND kind=$3 ORDER BY external_id")
       .bind(contest).bind(surface).bind(kind).fetch_all(db).await?)
}

pub(crate) async fn entity(
    db: &PgPool,
    contest: &str,
    surface: &str,
    kind: &str,
    id: &str,
) -> Result<Value, Error> {
    sqlx::query_scalar("SELECT body FROM cds_entities WHERE contest_id=$1 AND surface=$2 AND kind=$3 AND external_id=$4")
       .bind(contest).bind(surface).bind(kind).bind(id).fetch_optional(db).await?.ok_or(Error::Missing)
}

pub(crate) async fn entity_changes(
    db: &PgPool,
    contest: &str,
    surface: &str,
    after: i64,
) -> Result<Vec<(i64, Uuid, Value)>, Error> {
    Ok(sqlx::query_as(
        "SELECT position,id,payload FROM cds_events WHERE contest_id=$1 AND surface=$2 AND position>$3
       ORDER BY position LIMIT 500",
    )
    .bind(contest)
    .bind(surface)
    .bind(after)
    .fetch_all(db)
    .await?)
}

pub(crate) async fn position(
    db: &PgPool,
    contest: &str,
    surface: &str,
    id: Uuid,
) -> Result<i64, Error> {
    sqlx::query_scalar(
        "SELECT position FROM cds_events WHERE id=$1 AND contest_id=$2 AND surface=$3",
    )
    .bind(id)
    .bind(contest)
    .bind(surface)
    .fetch_optional(db)
    .await?
    .ok_or(Error::Bad("invalid_since_token"))
}

pub struct Source {
    pub contest: String,
    /// Upstream base URL including the contest identifier, without /event-feed.
    pub upstream_contest_url: String,
    pub restricted: bool,
    /// Complete Authorization header for restricted NDJSON intake only.
    pub authorization: Option<String>,
}

impl Source {
    fn surface(&self) -> &'static str {
        if self.restricted {
            "restricted"
        } else {
            "public"
        }
    }
    fn get(&self, client: &Client, suffix: &str) -> reqwest::RequestBuilder {
        let base = self.upstream_contest_url.trim_end_matches('/');
        let url = if suffix.is_empty() {
            base.to_owned()
        } else {
            format!("{base}/{suffix}")
        };
        let request = client.get(url);
        if let (true, Some(auth)) = (self.restricted, &self.authorization) {
            request.header(header::AUTHORIZATION, auth)
        } else {
            request
        }
    }
}

async fn pull_events(cds: &Cds, client: &Client, source: &Source) -> Result<(), Error> {
    let token = cursor(&cds.db, &source.contest, source.surface()).await?;
    let reply = if let Some(token) = token {
        let attempt = source
            .get(client, "event-feed")
            .query(&[("since_token", token)])
            .send()
            .await?;
        if attempt.status() == reqwest::StatusCode::BAD_REQUEST {
            source.get(client, "event-feed").send().await?
        } else {
            attempt
        }
    } else {
        source.get(client, "event-feed").send().await?
    };
    let mut stream = reply.error_for_status()?.bytes_stream();
    let mut buffer = Vec::new();
    while let Some(chunk) = stream.next().await {
        buffer.extend_from_slice(&chunk?);
        let mut last = 0;
        for (i, byte) in buffer.iter().enumerate() {
            if *byte != b'\n' {
                continue;
            }
            let line = &buffer[last..i];
            last = i + 1;
            if line.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            let event: Event = serde_json::from_slice(line)?;
            accept(cds, &source.contest, source.surface(), &event).await?;
        }
        buffer.drain(..last);
    }
    if !buffer.iter().all(u8::is_ascii_whitespace) {
        let event: Event = serde_json::from_slice(&buffer)?;
        accept(cds, &source.contest, source.surface(), &event).await?;
    }
    Ok(())
}

pub(crate) async fn scoreboard(
    db: &PgPool,
    contest: &str,
    surface: &str,
) -> Result<(Uuid, Value), Error> {
    sqlx::query_as("SELECT version,body FROM cds_scoreboards WHERE contest_id=$1 AND surface=$2")
        .bind(contest)
        .bind(surface)
        .fetch_optional(db)
        .await?
        .ok_or(Error::Missing)
}

async fn pull_scoreboard(cds: &Cds, client: &Client, source: &Source) -> Result<(), Error> {
    let old: Option<Option<String>> = sqlx::query_scalar(
        "SELECT upstream_etag FROM cds_scoreboards WHERE contest_id=$1 AND surface=$2",
    )
    .bind(&source.contest)
    .bind(source.surface())
    .fetch_optional(&cds.db)
    .await?;
    let mut request = source.get(client, "scoreboard");
    if let Some(Some(etag)) = old {
        request = request.header(header::IF_NONE_MATCH, etag);
    }
    let reply = request.send().await?;
    if reply.status() == reqwest::StatusCode::NOT_MODIFIED {
        return Ok(());
    }
    let reply = reply.error_for_status()?;
    let etag = reply
        .headers()
        .get(header::ETAG)
        .and_then(|e| e.to_str().ok())
        .map(str::to_owned);
    let snapshot = reply.json::<Value>().await?;
    sqlx::query("INSERT INTO cds_scoreboards (contest_id,surface,version,body,upstream_etag)
       VALUES ($1,$2,$3,$4,$5) ON CONFLICT (contest_id,surface) DO UPDATE
       SET version=CASE WHEN cds_scoreboards.body IS DISTINCT FROM EXCLUDED.body THEN EXCLUDED.version ELSE cds_scoreboards.version END,
           body=EXCLUDED.body,upstream_etag=EXCLUDED.upstream_etag")
       .bind(&source.contest).bind(source.surface()).bind(Uuid::now_v7()).bind(snapshot).bind(etag).execute(&cds.db).await?;
    Ok(())
}

const PUBLIC_COLLECTIONS: &[&str] = &[
    "judgement-types",
    "languages",
    "groups",
    "organizations",
    "teams",
    "problems",
    "submissions",
    "judgements",
    "runs",
];

async fn withdraw_public(cds: &Cds, contest: &str) -> Result<(), Error> {
    sqlx::query(
        "WITH entities AS (DELETE FROM cds_entities WHERE contest_id=$1 AND surface='public'),
              events AS (DELETE FROM cds_events WHERE contest_id=$1 AND surface='public'),
              boards AS (DELETE FROM cds_scoreboards WHERE contest_id=$1 AND surface='public')
              DELETE FROM cds_positions WHERE contest_id=$1 AND surface='public'",
    )
    .bind(contest)
    .execute(&cds.db)
    .await?;
    Ok(())
}

async fn public_access(cds: &Cds, client: &Client, source: &Source) -> Result<(), Error> {
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM cds_entities
       WHERE contest_id=$1 AND surface='public' AND kind='access' AND external_id='')",
    )
    .bind(&source.contest)
    .fetch_one(&cds.db)
    .await?;
    if exists {
        return Ok(());
    }
    let requested = source.get(client, "access").send().await?;
    let reply = if requested.status() == reqwest::StatusCode::NOT_FOUND {
        if let Some((base, _)) = source
            .upstream_contest_url
            .trim_end_matches('/')
            .rsplit_once("/contests/")
        {
            client.get(format!("{base}/access")).send().await?
        } else {
            requested
        }
    } else {
        requested
    };
    if reply.status().is_success() {
        let metadata = reply.json::<Value>().await?;
        sqlx::query(
            "INSERT INTO cds_entities (contest_id,surface,kind,external_id,body)
           VALUES($1,'public','access','',$2) ON CONFLICT DO NOTHING",
        )
        .bind(&source.contest)
        .bind(metadata)
        .execute(&cds.db)
        .await?;
    }
    Ok(())
}

async fn pull_public_snapshot(cds: &Cds, client: &Client, source: &Source) -> Result<(), Error> {
    let discover = source.get(client, "").send().await?;
    if matches!(
        discover.status(),
        reqwest::StatusCode::NOT_FOUND
            | reqwest::StatusCode::FORBIDDEN
            | reqwest::StatusCode::UNAUTHORIZED
    ) {
        withdraw_public(cds, &source.contest).await?;
        return Ok(());
    }
    let contest_info: Value = discover.error_for_status()?.json().await?;
    let external = contest_info
        .get("id")
        .and_then(Value::as_str)
        .ok_or(Error::Bad("missing_public_contest_id"))?;
    let state = source
        .get(client, "state")
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    // Fetch only published CCS resources. Never substitute the restricted feed or its credentials.
    let mut snapshots = vec![
        Event {
            kind: "contests".to_owned(),
            id: Some(external.to_owned()),
            data: Some(contest_info),
            token: None,
        },
        Event {
            kind: "state".to_owned(),
            id: None,
            data: Some(state),
            token: None,
        },
    ];
    for kind in PUBLIC_COLLECTIONS {
        let reply = source.get(client, kind).send().await?;
        if reply.status() == reqwest::StatusCode::NOT_FOUND {
            continue;
        }
        let mut members: Vec<Value> = reply.error_for_status()?.json().await?;
        members.sort_by(|a, b| {
            a.get("id")
                .and_then(Value::as_str)
                .cmp(&b.get("id").and_then(Value::as_str))
        });
        snapshots.push(Event {
            kind: (*kind).to_owned(),
            id: None,
            data: Some(Value::Array(members)),
            token: None,
        });
    }
    pull_scoreboard(cds, client, source).await?;
    public_access(cds, client, source).await?;
    for event in snapshots {
        let old = entities(&cds.db, &source.contest, "public", event.projection_kind()).await?;
        let unchanged = match &event.data {
            Some(Value::Array(members)) => &old == members,
            Some(body) => old.len() == 1 && old.first() == Some(body),
            None => old.is_empty(),
        };
        if !unchanged {
            apply(&cds.db, &source.contest, "public", &event).await?;
        }
    }
    Ok(())
}

/// One bounded refresh attempt for a scheduled/serverless poll. The NDJSON cursor persists in PG.
pub async fn refresh(cds: &Cds, source: &Source, max_feed_time: Duration) -> Result<(), Error> {
    let client = Client::builder().timeout(Duration::from_secs(15)).build()?;
    if !source.restricted {
        return pull_public_snapshot(cds, &client, source).await;
    }
    let access_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM cds_entities
        WHERE contest_id=$1 AND surface=$2 AND kind='access' AND external_id='')",
    )
    .bind(&source.contest)
    .bind(source.surface())
    .fetch_one(&cds.db)
    .await?;
    if !access_exists {
        let reply = source.get(&client, "access").send().await?;
        if reply.status().is_success() {
            let access = reply.json::<Value>().await?;
            sqlx::query(
                "INSERT INTO cds_entities (contest_id,surface,kind,external_id,body)
                VALUES($1,$2,'access','',$3) ON CONFLICT DO NOTHING",
            )
            .bind(&source.contest)
            .bind(source.surface())
            .bind(access)
            .execute(&cds.db)
            .await?;
        }
    }
    let scoreboard = pull_scoreboard(cds, &client, source).await;
    if let Ok(result) = tokio::time::timeout(max_feed_time, pull_events(cds, &client, source)).await
    {
        result?;
    }
    scoreboard
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_ccs_collection_and_delete_shape() {
        let frame: Event = serde_json::from_value(
            json!({"type":"teams","id":null,"data":[{"id":"A","name":"A"}],"token":"p"}),
        )
        .unwrap();
        let projected = frame.projected().unwrap();
        assert_eq!(projected.0, "collection");
        assert_eq!(projected.1[0]["id"], "A");
        let frame: Event =
            serde_json::from_value(json!({"type":"teams","id":"A","data":null})).unwrap();
        assert_eq!(frame.projected().unwrap(), ("item", vec![]));
    }
}
