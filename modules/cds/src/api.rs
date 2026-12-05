use axum::{
    body::Body,
    extract::{Path, Query, State},
    http::{header, HeaderMap, HeaderName, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    convert::Infallible,
    time::{Duration, Instant},
};

use crate::{
    control,
    feed::{self, Event},
    Cds, Error, View,
};

const CDS_HEADER: (HeaderName, &str) = (HeaderName::from_static("icpc-tools"), "CDS");

pub fn router(cds: Cds) -> Router {
    Router::new()
        .route("/", get(native_discovery))
        .route("/health", get(|| async { StatusCode::NO_CONTENT }))
        .route("/api", get(api_version))
        .route("/api/", get(api_version))
        .route("/api/contests", get(contests))
        .route("/api/contests/{contest}", get(contest))
        .route("/api/contests/{contest}/", get(contest))
        .route("/api/contests/{contest}/access", get(access))
        .route("/api/contests/{contest}/account", get(account))
        .route("/api/contests/{contest}/state", get(state))
        .route(
            "/api/contests/{contest}/resolve-info",
            get(resolve_info).put(put_resolve_info),
        )
        .route("/api/contests/{contest}/scoreboard", get(scoreboard))
        .route("/api/contests/{contest}/event-feed", get(event_feed))
        .route("/api/contests/{contest}/{kind}", get(collection))
        .route("/api/contests/{contest}/{kind}/{id}", get(item))
        .route("/api/cds/contests/{contest}/ingest/{surface}", post(ingest))
        .route("/api/cds/contests/{contest}/coach", get(coach))
        .route("/api/cds/webhooks/{surface}", post(webhook))
        .merge(control::routes())
        .merge(crate::native_ws::routes())
        .with_state(cds)
}

pub(crate) fn credential(headers: &HeaderMap) -> Result<Option<String>, Error> {
    let Some(raw) = headers.get(header::AUTHORIZATION) else {
        return Ok(None);
    };
    let (method, token) = raw
        .to_str()
        .ok()
        .and_then(|h| h.split_once(' '))
        .ok_or(Error::Unauthorized)?;
    if method.eq_ignore_ascii_case("bearer") {
        return Ok(Some(token.to_owned()));
    }
    if method.eq_ignore_ascii_case("basic") {
        let clear = STANDARD.decode(token).map_err(|_| Error::Unauthorized)?;
        let clear = String::from_utf8(clear).map_err(|_| Error::Unauthorized)?;
        return clear
            .split_once(':')
            .map(|(_, pass)| Some(pass.to_owned()))
            .ok_or(Error::Unauthorized);
    }
    Err(Error::Unauthorized)
}

pub(crate) fn admin(cds: &Cds, headers: &HeaderMap) -> Result<(), Error> {
    match cds.view(credential(headers)?.as_deref())? {
        View::Admin => Ok(()),
        View::Public => Err(Error::Unauthorized),
        _ => Err(Error::Forbidden),
    }
}

const RESOLVER_RECORDS: &[(&str, &[&str])] = &[
    (
        "contests",
        &[
            "id",
            "name",
            "formal_name",
            "start_time",
            "duration",
            "scoreboard_freeze_duration",
            "scoreboard_type",
            "penalty_time",
        ],
    ),
    (
        "state",
        &[
            "started",
            "frozen",
            "ended",
            "thawed",
            "finalized",
            "end_of_updates",
        ],
    ),
    ("judgement-types", &["id", "name", "penalty", "solved"]),
    ("groups", &["id", "name", "hidden"]),
    ("organizations", &["id", "name", "formal_name", "country"]),
    (
        "teams",
        &[
            "id",
            "label",
            "name",
            "display_name",
            "organization_id",
            "group_id",
            "group_ids",
            "webcam",
            "desktop",
        ],
    ),
    (
        "problems",
        &[
            "id",
            "label",
            "name",
            "ordinal",
            "color",
            "time_limit",
            "test_data_count",
        ],
    ),
    (
        "languages",
        &["id", "name", "extensions", "entry_point_required"],
    ),
    (
        "submissions",
        &[
            "id",
            "language_id",
            "problem_id",
            "team_id",
            "time",
            "contest_time",
        ],
    ),
    (
        "judgements",
        &[
            "id",
            "submission_id",
            "judgement_type_id",
            "start_time",
            "start_contest_time",
            "end_time",
            "end_contest_time",
            "score",
        ],
    ),
    (
        "runs",
        &[
            "id",
            "judgement_id",
            "ordinal",
            "judgement_type_id",
            "time",
            "contest_time",
            "run_time",
        ],
    ),
    ("awards", &["id", "citation", "team_ids", "display_mode"]),
    (
        "resolve-info",
        &[
            "clicks",
            "speed_factor",
            "scroll_speed_factor",
            "animation_pause",
            "single_step_row",
            "row_offset",
            "predetermined_steps",
        ],
    ),
];

fn resolver_fields(kind: &str) -> Option<&'static [&'static str]> {
    let kind = if kind == "contest" { "contests" } else { kind };
    RESOLVER_RECORDS
        .iter()
        .find_map(|(name, fields)| (*name == kind).then_some(*fields))
}

fn allowed(view: View<'_>, kind: &str) -> bool {
    match view {
        View::Admin => feed::supports(kind) && kind != "accounts",
        View::Presentation => resolver_fields(kind).is_some(),
        View::Analyst => {
            feed::supports(kind)
                && !matches!(
                    kind,
                    "accounts" | "persons" | "clarifications" | "resolve-info"
                )
        }
        _ => feed::public(kind),
    }
}

fn ccs_surface(view: View<'_>) -> &'static str {
    if view == View::Presentation {
        "restricted"
    } else {
        view.surface()
    }
}

fn retain_fields(value: &mut Value, fields: &[&str]) {
    if let Some(map) = value.as_object_mut() {
        map.retain(|key, _| fields.contains(&key.as_str()));
    }
}

fn project_record(view: View<'_>, kind: &str, mut record: Value) -> Value {
    if view == View::Presentation {
        if let Some(fields) = resolver_fields(kind) {
            if let Some(rows) = record.as_array_mut() {
                for row in rows {
                    retain_fields(row, fields);
                }
            } else {
                retain_fields(&mut record, fields);
            }
        }
    }
    record
}

#[derive(Deserialize)]
#[serde(untagged)]
enum NativeBoolean {
    Text(String),
    Boolean(bool),
}
impl NativeBoolean {
    fn active(self) -> bool {
        match self {
            Self::Text(value) => value.eq_ignore_ascii_case("true"),
            Self::Boolean(value) => value,
        }
    }
}

#[derive(Deserialize, Serialize)]
struct PredeterminedStep {
    team_label: String,
    problem_label: String,
}

#[derive(Deserialize)]
struct ResolveUpdate {
    clicks: Option<i32>,
    speed_factor: Option<f64>,
    scroll_speed_factor: Option<f64>,
    animation_pause: Option<NativeBoolean>,
    single_step_row: Option<i32>,
    row_offset: Option<i32>,
    predetermined_steps: Option<Vec<PredeterminedStep>>,
}

impl ResolveUpdate {
    fn properties(self) -> Value {
        // The official Java object writes selected properties only. Omitted
        // properties reset at PUT; a false pause is encoded by omission.
        let mut payload = serde_json::Map::new();
        if let Some(value) = self.clicks.filter(|v| *v != i32::MIN) {
            payload.insert("clicks".into(), json!(value));
        }
        if let Some(value) = self.speed_factor {
            payload.insert("speed_factor".into(), json!(value));
        }
        if let Some(value) = self.scroll_speed_factor {
            payload.insert("scroll_speed_factor".into(), json!(value));
        }
        if self.animation_pause.is_some_and(NativeBoolean::active) {
            payload.insert("animation_pause".into(), json!("true"));
        }
        if let Some(value) = self.single_step_row.filter(|v| *v >= 0) {
            payload.insert("single_step_row".into(), json!(value));
        }
        if let Some(value) = self.row_offset.filter(|v| *v >= 0) {
            payload.insert("row_offset".into(), json!(value));
        }
        if let Some(value) = self.predetermined_steps {
            payload.insert("predetermined_steps".into(), json!(value));
        }
        Value::Object(payload)
    }
}

async fn resolve_info(
    State(cds): State<Cds>,
    Path(contest): Path<String>,
    headers: HeaderMap,
) -> Result<Response, Error> {
    let view = cds.view(credential(&headers)?.as_deref())?;
    if !allowed(view, "resolve-info") {
        return Err(Error::Missing);
    }
    let response = feed::entity(&cds.db, &contest, "restricted", "resolve-info", "").await?;
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(project_record(view, "resolve-info", response)),
    )
        .into_response())
}

async fn put_resolve_info(
    State(cds): State<Cds>,
    Path(contest): Path<String>,
    headers: HeaderMap,
    Json(update): Json<ResolveUpdate>,
) -> Result<Response, Error> {
    admin(&cds, &headers)?;
    let saved = feed::save_resolve_info(&cds.db, &contest, update.properties()).await?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(saved)).into_response())
}

async fn native_discovery() -> impl IntoResponse {
    ([CDS_HEADER], api_version().await)
}

async fn api_version() -> Json<Value> {
    Json(
        json!({"version":"2022-07","version_url":"https://ccs-specs.icpc.io/2022-07/contest_api",
        "name":"DOMjudge CDS"}),
    )
}

async fn contests(State(cds): State<Cds>, headers: HeaderMap) -> Result<Json<Vec<Value>>, Error> {
    let view = cds.view(credential(&headers)?.as_deref())?;
    let contests: Vec<Value> = sqlx::query_scalar(
        "SELECT body FROM cds_entities WHERE surface=$1 AND kind='contest' ORDER BY contest_id",
    )
    .bind(ccs_surface(view))
    .fetch_all(&cds.db)
    .await?;
    Ok(Json(
        contests
            .into_iter()
            .map(|item| project_record(view, "contest", item))
            .collect(),
    ))
}

async fn contest(
    State(cds): State<Cds>,
    Path(contest): Path<String>,
    headers: HeaderMap,
) -> Result<Response, Error> {
    let view = cds.view(credential(&headers)?.as_deref())?;
    let body = feed::entity(&cds.db, &contest, ccs_surface(view), "contest", "").await?;
    Ok(([CDS_HEADER], Json(project_record(view, "contest", body))).into_response())
}

async fn state(
    State(cds): State<Cds>,
    Path(contest): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, Error> {
    let view = cds.view(credential(&headers)?.as_deref())?;
    let body = feed::entity(&cds.db, &contest, ccs_surface(view), "state", "").await?;
    Ok(Json(project_record(view, "state", body)))
}

async fn access(
    State(cds): State<Cds>,
    Path(contest): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, Error> {
    let view = cds.view(credential(&headers)?.as_deref())?;
    if view == View::Presentation {
        let endpoints = RESOLVER_RECORDS
            .iter()
            .map(|(kind, properties)| json!({"type":kind,"properties":properties}))
            .collect::<Vec<_>>();
        return Ok(Json(json!({"capabilities":[],"endpoints":endpoints})));
    }
    let upstream: Option<Value> = sqlx::query_scalar(
        "SELECT body FROM cds_entities
       WHERE contest_id=$1 AND surface=$2 AND kind='access' AND external_id=''",
    )
    .bind(&contest)
    .bind(ccs_surface(view))
    .fetch_optional(&cds.db)
    .await?;
    let mut endpoints = BTreeMap::<String, Value>::new();
    if let Some(source) = upstream
        .as_ref()
        .and_then(|v| v.get("endpoints"))
        .and_then(Value::as_array)
    {
        for entry in source {
            let Some(kind) = entry.get("type").and_then(Value::as_str) else {
                continue;
            };
            if allowed(view, kind) || matches!(kind, "scoreboard" | "event-feed" | "contests") {
                endpoints.insert(kind.to_owned(), entry.clone());
            }
        }
    }
    for (kind, props) in [
        ("awards", vec!["id", "citation", "team_ids"]),
        (
            "commentary",
            vec!["id", "message", "team_ids", "problem_ids", "time"],
        ),
    ] {
        endpoints
            .entry(kind.to_owned())
            .or_insert_with(|| json!({"type":kind,"properties":props}));
    }
    let teams = endpoints
        .entry("teams".to_owned())
        .or_insert_with(|| json!({"type":"teams","properties":resolver_fields("teams")}));
    if let Some(properties) = teams.get_mut("properties").and_then(Value::as_array_mut) {
        for property in ["webcam", "desktop"] {
            if !properties.iter().any(|p| p.as_str() == Some(property)) {
                properties.push(json!(property));
            }
        }
    }
    if allowed(view, "resolve-info") {
        endpoints.insert(
            "resolve-info".to_owned(),
            json!({"type":"resolve-info","properties":resolver_fields("resolve-info")}),
        );
    }
    Ok(Json(
        json!({"capabilities":[],"endpoints":endpoints.into_values().collect::<Vec<_>>()}),
    ))
}

#[derive(Deserialize)]
struct ScoreboardQuery {
    group_id: Option<String>,
}

async fn scoreboard(
    State(cds): State<Cds>,
    Path(contest): Path<String>,
    Query(params): Query<ScoreboardQuery>,
    headers: HeaderMap,
) -> Result<Response, Error> {
    let view = cds.view(credential(&headers)?.as_deref())?;
    let (version, mut snapshot) = feed::scoreboard(&cds.db, &contest, view.surface()).await?;
    let etag = if let Some(group) = params.group_id {
        feed::entity(&cds.db, &contest, view.surface(), "groups", &group).await?;
        let members: Vec<String> = sqlx::query_scalar("SELECT external_id FROM cds_entities
            WHERE contest_id=$1 AND surface=$2 AND kind='teams' AND (body->'group_ids' ? $3 OR body->>'group_id'=$3)")
            .bind(&contest).bind(view.surface()).bind(group).fetch_all(&cds.db).await?;
        let members = members
            .iter()
            .map(String::as_str)
            .collect::<std::collections::HashSet<_>>();
        filter_group(&mut snapshot, &members)?;
        let body = serde_json::to_vec(&snapshot)?;
        use sha2::{Digest, Sha256};
        format!("\"{:x}\"", Sha256::digest(body))
    } else {
        format!("\"{version}\"")
    };
    let unchanged = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|h| h.to_str().ok())
        .is_some_and(|supplied| supplied == etag);
    let cache = if matches!(view, View::Public) {
        "public,max-age=2"
    } else {
        "no-store"
    };
    let headers = [
        (header::ETAG, etag.as_str()),
        (header::CACHE_CONTROL, cache),
        (header::VARY, "Authorization"),
    ];
    if unchanged {
        Ok((StatusCode::NOT_MODIFIED, headers).into_response())
    } else {
        Ok((headers, Json(snapshot)).into_response())
    }
}

fn filter_group(
    snapshot: &mut Value,
    members: &std::collections::HashSet<&str>,
) -> Result<(), Error> {
    let rows = snapshot
        .get_mut("rows")
        .and_then(Value::as_array_mut)
        .ok_or(Error::Bad("invalid_scoreboard"))?;
    rows.retain(|row| {
        row.get("team_id")
            .and_then(Value::as_str)
            .is_some_and(|team| members.contains(team))
    });
    let mut previous = None;
    let mut rank = 0;
    for (index, row) in rows.iter_mut().enumerate() {
        let original = row
            .get("rank")
            .and_then(Value::as_u64)
            .ok_or(Error::Bad("invalid_scoreboard_rank"))?;
        if previous != Some(original) {
            previous = Some(original);
            rank = index + 1;
        }
        row["rank"] = json!(rank);
    }
    Ok(())
}

async fn combined(
    cds: &Cds,
    contest: &str,
    kind: &str,
    view: View<'_>,
) -> Result<Vec<Value>, Error> {
    if !allowed(view, kind) || feed::singleton(kind) {
        return Err(Error::Missing);
    }
    let source = feed::entities(&cds.db, contest, ccs_surface(view), kind).await?;
    if !matches!(kind, "awards" | "commentary") {
        let mut result = source
            .into_iter()
            .map(|row| project_record(view, kind, row))
            .collect::<Vec<_>>();
        if kind == "teams" {
            crate::team_media::project(&cds.db, contest, view, &mut result).await?;
        }
        return Ok(result);
    }
    let mut rows: BTreeMap<String, Value> = source
        .into_iter()
        .filter_map(|row| {
            let id = row.get("id").and_then(Value::as_str)?.to_owned();
            Some((id, row))
        })
        .collect();
    for row in
        control::local_entities(cds, contest, kind, ccs_surface(view) == "restricted").await?
    {
        if let Some(id) = row.get("id").and_then(Value::as_str) {
            rows.insert(id.to_owned(), row);
        }
    }
    Ok(rows
        .into_values()
        .map(|item| project_record(view, kind, item))
        .collect())
}

fn projected_response<T: Serialize>(kind: &str, data: T) -> Response {
    if kind == "teams" {
        (
            [
                (header::CACHE_CONTROL, "private, no-store"),
                (header::VARY, "Authorization"),
            ],
            Json(data),
        )
            .into_response()
    } else {
        Json(data).into_response()
    }
}

async fn collection(
    State(cds): State<Cds>,
    Path((contest, kind)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Response, Error> {
    let view = cds.view(credential(&headers)?.as_deref())?;
    let data = combined(&cds, &contest, &kind, view).await?;
    Ok(projected_response(&kind, data))
}

async fn item(
    State(cds): State<Cds>,
    Path((contest, kind, id)): Path<(String, String, String)>,
    headers: HeaderMap,
) -> Result<Response, Error> {
    let view = cds.view(credential(&headers)?.as_deref())?;
    if !allowed(view, &kind) || feed::singleton(&kind) {
        return Err(Error::Missing);
    }
    let value = if matches!(kind.as_str(), "awards" | "commentary") {
        combined(&cds, &contest, &kind, view)
            .await?
            .into_iter()
            .find(|v| v.get("id").and_then(Value::as_str) == Some(&id))
            .ok_or(Error::Missing)?
    } else {
        feed::entity(&cds.db, &contest, ccs_surface(view), &kind, &id).await?
    };
    let mut record = project_record(view, &kind, value);
    if kind == "teams" {
        crate::team_media::project(&cds.db, &contest, view, std::slice::from_mut(&mut record))
            .await?;
    }
    Ok(projected_response(&kind, record))
}

const PRIVATE_TEAM_MEDIA: &str = "_cds_private_team_media";

fn team_media_event_visible(frame: &Value, view: View<'_>, contest: &str) -> bool {
    let Some(marker) = frame.get(PRIVATE_TEAM_MEDIA) else {
        return true;
    };
    match view {
        View::Admin | View::Analyst => true,
        View::Coach {
            contest: granted,
            team,
        } => granted == contest && marker.as_str() == Some(team),
        _ => false,
    }
}

async fn team_feed_projection(
    cds: &Cds,
    contest: &str,
    view: View<'_>,
    rows: &mut [(i64, uuid::Uuid, Value)],
) -> Result<(), Error> {
    let mut locations = Vec::new();
    let mut teams = Vec::new();
    for (index, (_, _, frame)) in rows.iter().enumerate() {
        if frame.get("type").and_then(Value::as_str) != Some("teams")
            || !team_media_event_visible(frame, view, contest)
        {
            continue;
        }
        let Some(data) = frame.get("data") else {
            continue;
        };
        let from = teams.len();
        match data {
            Value::Array(list) => teams.extend(
                list.iter()
                    .cloned()
                    .map(|row| project_record(view, "teams", row)),
            ),
            Value::Object(_) => teams.push(project_record(view, "teams", data.clone())),
            _ => continue,
        }
        locations.push((index, from..teams.len(), data.is_array()));
    }
    crate::team_media::project(&cds.db, contest, view, &mut teams).await?;
    for (index, range, collection) in locations {
        let mut frames = teams[range].iter_mut().map(std::mem::take);
        rows[index].2["data"] = if collection {
            Value::Array(frames.collect())
        } else {
            frames.next().unwrap_or(Value::Null)
        };
    }
    Ok(())
}

async fn account(
    State(cds): State<Cds>,
    Path(contest): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, Error> {
    let view = cds.view(credential(&headers)?.as_deref())?;
    let body = match view {
        View::Public => return Err(Error::Missing),
        View::Coach {
            contest: granted,
            team,
        } if granted == contest => {
            json!({"id":format!("coach-{team}"),"username":format!("coach-{team}"),"type":"coach","team_id":team})
        }
        View::Coach { .. } => return Err(Error::Missing),
        View::Analyst => json!({"id":"analyst","username":"analyst","type":"analyst"}),
        View::Presentation => json!({"id":"presentation","username":"presentation","type":"staff"}),
        View::Admin => json!({"id":"admin","username":"admin","type":"admin"}),
    };
    Ok(Json(body))
}

async fn coach(
    State(cds): State<Cds>,
    Path(contest): Path<String>,
    headers: HeaderMap,
) -> Result<Response, Error> {
    let View::Coach {
        contest: granted,
        team,
    } = cds.view(credential(&headers)?.as_deref())?
    else {
        return Err(Error::Forbidden);
    };
    if granted != contest {
        return Err(Error::Forbidden);
    }
    let mut row = feed::entity(&cds.db, &contest, "public", "teams", team).await?;
    crate::team_media::project(
        &cds.db,
        &contest,
        View::Coach {
            contest: granted,
            team,
        },
        std::slice::from_mut(&mut row),
    )
    .await?;
    let attempts: Vec<Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object('id',s.external_id,'problem_id',s.body->'problem_id',
            'language_id',s.body->'language_id','contest_time',s.body->'contest_time','time',s.body->'time',
            'judgements',COALESCE((
               SELECT jsonb_agg(jsonb_build_object('id',j.external_id,'judgement_type_id',j.body->'judgement_type_id',
                    'end_contest_time',j.body->'end_contest_time') ORDER BY j.external_id)
               FROM cds_entities j WHERE j.contest_id=s.contest_id AND j.surface='restricted'
                  AND j.kind='judgements' AND j.body->>'submission_id'=s.external_id
            ), '[]'::jsonb))
         FROM cds_entities s WHERE s.contest_id=$1 AND s.surface='restricted' AND s.kind='submissions'
             AND s.body->>'team_id'=$2 ORDER BY s.external_id")
         .bind(&contest).bind(team).fetch_all(&cds.db).await?;
    Ok(projected_response(
        "teams",
        json!({"team":row,"submissions":attempts}),
    ))
}

#[derive(Deserialize)]
struct FeedQuery {
    since_token: Option<String>,
    types: Option<String>,
    #[serde(default)]
    once: bool,
}

async fn event_feed(
    State(cds): State<Cds>,
    Path(contest): Path<String>,
    headers: HeaderMap,
    Query(query): Query<FeedQuery>,
) -> Result<Response, Error> {
    let view = cds.view(credential(&headers)?.as_deref())?;
    let surface = ccs_surface(view);
    let read_view = match view {
        View::Admin => View::Admin,
        View::Presentation => View::Presentation,
        View::Analyst => View::Analyst,
        _ => View::Public,
    };
    let coach_grant = match view {
        View::Coach { contest, team } => Some((contest.to_owned(), team.to_owned())),
        _ => None,
    };
    let cursor = match query.since_token.as_deref() {
        None => 0,
        Some(token) => {
            let event_id = token
                .parse::<uuid::Uuid>()
                .map_err(|_| Error::Bad("invalid_since_token"))?;
            feed::position(&cds.db, &contest, surface, event_id).await?
        }
    };
    let wanted = query
        .types
        .map(|s| s.split(',').map(str::to_owned).collect::<Vec<_>>());
    let stream = async_stream::stream! {
        let mut after = cursor;
        let mut last_send = Instant::now();
        loop {
            let Ok(mut rows) = feed::entity_changes(&cds.db,&contest,surface,after).await else { break; };
            let remaining = rows.len()==500;
            let media_view=coach_grant.as_ref().map(|(contest,team)|View::Coach{contest,team}).unwrap_or(read_view);
            if wanted.as_ref().is_none_or(|kinds|kinds.iter().any(|kind|kind=="teams"))
                && team_feed_projection(&cds,&contest,media_view,&mut rows).await.is_err() { break; }
            for (position,event_id,mut entry) in rows {
                after=position;
                let Some(stored_type) = entry.get("type").and_then(Value::as_str) else { continue; };
                // Standard wire spelling is singular. Older ICPC Resolver
                // parsers accept it too, including with the existing event id.
                let kind=if stored_type=="contests" { "contest" } else { stored_type };
                if !allowed(read_view,kind) || !team_media_event_visible(&entry,media_view,&contest)
                    || wanted.as_ref().is_some_and(|set|!set.iter().any(|v|v==kind || (v=="contests" && kind=="contest"))) { continue; }
                let is_contest=kind=="contest";
                if read_view==View::Presentation && kind!="teams" {
                    entry["data"]=project_record(read_view,kind,entry.get("data").cloned().unwrap_or(Value::Null));
                }
                if is_contest { entry["type"]=json!("contest"); }
                if let Some(frame)=entry.as_object_mut() { frame.remove(PRIVATE_TEAM_MEDIA); }
                entry["token"]=json!(event_id);
                yield Ok::<_,Infallible>(format!("{entry}\n"));
                last_send=Instant::now();
            }
            if remaining { continue; }
            if query.once { break; }
            if last_send.elapsed()>=Duration::from_secs(20) {
                yield Ok("\n".to_owned());
                last_send=Instant::now();
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    };
    Ok((
        [
            (header::CONTENT_TYPE, "application/x-ndjson"),
            (header::CACHE_CONTROL, "no-store"),
            CDS_HEADER,
        ],
        Body::from_stream(stream),
    )
        .into_response())
}

async fn ingest(
    State(cds): State<Cds>,
    Path((contest, surface)): Path<(String, String)>,
    headers: HeaderMap,
    Json(event): Json<Event>,
) -> Result<StatusCode, Error> {
    let bearer = credential(&headers)?;
    cds.authenticate_webhook(
        &surface,
        bearer.as_deref().or_else(|| {
            headers
                .get("x-ccs-webhook-token")
                .and_then(|v| v.to_str().ok())
        }),
    )?;
    feed::accept(&cds, &contest, &surface, &event).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct Callback {
    contest_id: String,
    notifications: Vec<Event>,
}

async fn webhook(
    State(cds): State<Cds>,
    Path(surface): Path<String>,
    headers: HeaderMap,
    Json(body): Json<Callback>,
) -> Result<StatusCode, Error> {
    cds.authenticate_webhook(
        &surface,
        headers.get("webhook-token").and_then(|v| v.to_str().ok()),
    )?;
    for event in body.notifications {
        feed::accept(&cds, &body.contest_id, &surface, &event).await?;
    }
    Ok(StatusCode::NO_CONTENT)
}
