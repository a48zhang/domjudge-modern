//! ICPC Contest Package transport, with a setup-import profile.
//! https://ccs-specs.icpc.io/2023-06/contest_package
//! https://www.domjudge.org/docs/manual/9.0/import.html
pub mod history;
mod history_sources;

use crate::{
    require,
    setup::{roster_organization_id, roster_tsv, RosterTsv},
    Error,
};
use axum::{
    body::Bytes,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{header, StatusCode},
    response::IntoResponse,
    routing::{get, post},
    Extension, Json, Router,
};
use chrono::{DateTime, Duration, Utc};
use identity::{AuthContext, Role};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::PgPool;
use std::{
    collections::{BTreeMap, BTreeSet},
    future::Future,
    io::{Cursor, Read, Write},
    path::Component,
    pin::Pin,
    sync::Arc,
};
use uuid::Uuid;

const STAFF: &[Role] = &[Role::Jury, Role::Admin];
const INVALID: Error = Error(StatusCode::BAD_REQUEST, "invalid_contest_archive");
const INVALID_ROSTER: Error = Error(
    StatusCode::BAD_REQUEST,
    "archive_roster_reference_not_found",
);
pub(crate) const MAX_BYTES: usize = 64 * 1024 * 1024;
const MAX_ENTRIES: usize = 50_000;

/// The stored journal uses domain IDs and payloads; it is distinct from CCS snapshot replay.
type EventIndexEntry = (i64, Uuid, String, Uuid, String, DateTime<Utc>);

pub type SourceBundles = Vec<(Uuid, Vec<(String, Vec<u8>)>)>;
pub enum SourceReadError {
    Missing,
    TooLarge,
    Unavailable,
}

type ReadSources = dyn Fn(
        Uuid,
        Vec<Uuid>,
        usize,
    ) -> Pin<Box<dyn Future<Output = Result<SourceBundles, SourceReadError>> + Send>>
    + Send
    + Sync;

#[derive(Clone)]
pub struct ArchiveSources(Arc<ReadSources>);
impl ArchiveSources {
    pub(crate) async fn read(
        &self,
        contest: Uuid,
        ids: Vec<Uuid>,
        budget: usize,
    ) -> Result<SourceBundles, SourceReadError> {
        (self.0)(contest, ids, budget).await
    }

    pub fn new<F, Fut>(read: F) -> Self
    where
        F: Fn(Uuid, Vec<Uuid>, usize) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<SourceBundles, SourceReadError>> + Send + 'static,
    {
        Self(Arc::new(move |contest, ids, budget| {
            Box::pin(read(contest, ids, budget))
        }))
    }
}

#[derive(Deserialize)]
pub(crate) struct ExportOptions {
    #[serde(default)]
    include_sources: bool,
}

pub(crate) fn routes() -> Router<PgPool> {
    Router::new()
        .route("/api/contests/archive", post(import))
        .route("/api/contests/{id}/archive", get(export))
        .route(
            "/api/contests/{id}/archive-history/sources/{submission}",
            get(historical_source),
        )
        .layer(DefaultBodyLimit::max(MAX_BYTES))
}

#[derive(Deserialize)]
pub(crate) struct ImportOptions {
    external_id: Option<String>,
    #[serde(default)]
    profile: ImportProfile,
}

#[derive(Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum ImportProfile {
    #[default]
    Setup,
    History,
}

pub(crate) struct ShadowArchive {
    pub(crate) source_contest_id: String,
    pub(crate) event_feed: String,
    pub(crate) scoreboard: Option<Vec<u8>>,
}

/// DOMjudge ExternalContestSourceService consumes the ZIP's canonical root files.
/// Keep the other payloads (e.g. original submission sources) unopened here.
pub(crate) fn decode_shadow_archive(bytes: &[u8]) -> Result<ShadowArchive, Error> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| INVALID)?;
    let mut remaining = MAX_BYTES;
    let mut read = |key: &str| -> Result<Option<Vec<u8>>, Error> {
        let file = match zip.by_name(key) {
            Ok(file) => file,
            Err(zip::result::ZipError::FileNotFound) => return Ok(None),
            Err(_) => return Err(INVALID),
        };
        let mut body = Vec::new();
        file.take((remaining + 1) as u64)
            .read_to_end(&mut body)
            .map_err(|_| INVALID)?;
        remaining = remaining.checked_sub(body.len()).ok_or(INVALID)?;
        Ok(Some(body))
    };
    if let Some(api) = read("api.json")? {
        let api: Value = serde_json::from_slice(&api).map_err(|_| INVALID)?;
        if !matches!(api["version"].as_str(), Some("2022-07" | "2023-06")) {
            return Err(Error(
                StatusCode::UNPROCESSABLE_ENTITY,
                "unsupported_archive_feed_version",
            ));
        }
    }
    let metadata: Value =
        serde_json::from_slice(&read("contest.json")?.ok_or(INVALID)?).map_err(|_| INVALID)?;
    let source_contest_id = metadata["id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or(INVALID)?
        .to_owned();
    let event_feed =
        String::from_utf8(read("event-feed.ndjson")?.ok_or(INVALID)?).map_err(|_| INVALID)?;
    let scoreboard = read("scoreboard.json")?;
    Ok(ShadowArchive {
        source_contest_id,
        event_feed,
        scoreboard,
    })
}

struct SetupArchive {
    contest: Value,
    organizations: Vec<Value>,
    groups: Vec<Value>,
    teams: Vec<Value>,
    problems: Vec<Value>,
    unapplied: Vec<String>,
}

fn decode_package(bytes: &[u8], override_id: Option<&str>) -> Result<SetupArchive, Error> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| INVALID)?;
    if zip.len() > MAX_ENTRIES {
        return Err(INVALID);
    }
    let mut entries = BTreeMap::new();
    let mut root = None::<String>;
    let mut read = 0;
    for i in 0..zip.len() {
        let f = zip.by_index(i).map_err(|_| INVALID)?;
        if f.is_dir() {
            continue;
        }
        let name = f.name().to_owned();
        if name.contains('\\')
            || !std::path::Path::new(&name)
                .components()
                .all(|c| matches!(c, Component::Normal(_)))
        {
            return Err(INVALID);
        }
        let (prefix, base) = name
            .rsplit_once('/')
            .map_or(("", name.as_str()), |(p, b)| (p, b));
        let is_contest = matches!(base, "contest.json" | "contest.yaml");
        if is_contest && prefix.split('/').count() <= 1 {
            if root.as_deref().is_some_and(|r| r != prefix) {
                return Err(INVALID);
            }
            root = Some(prefix.to_owned());
        }
        let supported = is_contest
            || matches!(
                base,
                "groups.json"
                    | "organizations.json"
                    | "teams.json"
                    | "problems.json"
                    | "problems.yaml"
                    | "groups.tsv"
                    | "teams.tsv"
                    | "teams2.tsv"
            );
        let mut body = Vec::new();
        if supported {
            f.take((MAX_BYTES - read + 1) as u64)
                .read_to_end(&mut body)
                .map_err(|_| INVALID)?;
            read += body.len();
            if read > MAX_BYTES {
                return Err(INVALID);
            }
        }
        if entries.insert(name, body).is_some() {
            return Err(INVALID);
        }
    }
    let root = root.unwrap_or_default();
    let prefix = if root.is_empty() {
        root.clone()
    } else {
        format!("{root}/")
    };
    let mut files: BTreeMap<_, _> = entries
        .into_iter()
        .filter_map(|(name, body)| name.strip_prefix(&prefix).map(|rel| (rel.to_owned(), body)))
        .collect();
    let mut contest =
        take_object(&mut files, &["contest.json", "contest.yaml"])?.unwrap_or_else(|| json!({}));
    let id = override_id
        .or_else(|| contest["id"].as_str())
        .or_else(|| (!root.is_empty()).then_some(root.as_str()))
        .ok_or(INVALID)?
        .to_owned();
    if id.trim().is_empty() {
        return Err(INVALID);
    }
    let name = contest["name"]
        .as_str()
        .or_else(|| contest["formal_name"].as_str())
        .unwrap_or(&id)
        .to_owned();
    if name.trim().is_empty() {
        return Err(INVALID);
    }
    let local: crate::setup::YamlContestExtensions = contest
        .get("x-domjudge")
        .filter(|value| !value.is_null())
        .map(|value| serde_json::from_value(value.clone()).map_err(|_| INVALID))
        .transpose()?
        .unwrap_or_default();
    let scheduled = timestamp(&contest["start_time"])?;
    let start = scheduled.or(local.pending_start_time);
    let duration = time_span(&contest["duration"])?;
    let freeze_duration = time_span(&contest["scoreboard_freeze_duration"])?;
    let derived_end = match (start, duration) {
        (Some(start), Some(duration)) => Some(start.checked_add_signed(duration).ok_or(INVALID)?),
        _ => None,
    };
    let end = timestamp(&contest["end_time"])?
        .or(local.end_time)
        .or(derived_end);
    let derived_freeze = match (end, freeze_duration) {
        (Some(end), Some(duration)) => Some(end.checked_sub_signed(duration).ok_or(INVALID)?),
        _ => None,
    };
    let freeze = timestamp(&contest["freeze_time"])?
        .or(local.freeze_time)
        .or(derived_freeze);
    let thaw =
        timestamp(&contest["scoreboard_thaw_time"])?.or(timestamp(&contest["unfreeze_time"])?);
    if [start, freeze, end, thaw]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .windows(2)
        .any(|w| w[0] > w[1])
        || local.removed_intervals.iter().any(|i| i.start >= i.end)
    {
        return Err(INVALID);
    }
    let public = match contest.get("public") {
        None | Some(Value::Null) => false,
        Some(value) => value.as_bool().ok_or(INVALID)?,
    };
    let penalty = contest["penalty_time"].as_i64().unwrap_or(20);
    if !(0..=i64::from(i32::MAX)).contains(&penalty) {
        return Err(INVALID);
    }
    let mode = match contest["scoreboard_type"].as_str().unwrap_or("pass-fail") {
        "pass-fail" => "icpc",
        "score" => "ioi",
        _ => return Err(INVALID),
    };
    contest = json!({"id":id,"name":name,"start_time":start,"start_time_enabled":scheduled.is_some(),
        "end_time":end,"freeze_time":freeze,"unfreeze_time":thaw,"penalty_time":penalty,"scoring_mode":mode,
        "public":public,"removed_intervals":local.removed_intervals,"submission_enabled":local.submission_enabled});

    let mut organizations = take_list(&mut files, &["organizations.json"])?.unwrap_or_default();
    let groups = if let Some(g) = take_list(&mut files, &["groups.json"])? {
        g
    } else if let Some(raw) = files.remove("groups.tsv") {
        archive_roster_tsv(&raw, RosterTsv::Groups)?
            .into_iter()
            .map(|r| json!({"id":r[0],"name":r[1]}))
            .collect()
    } else {
        Vec::new()
    };
    let teams = if let Some(t) = take_list(&mut files, &["teams.json"])? {
        t
    } else if let Some(raw) = files
        .remove("teams2.tsv")
        .or_else(|| files.remove("teams.tsv"))
    {
        let mut org_ids = organizations
            .iter()
            .filter_map(|o| o["id"].as_str().map(str::to_owned))
            .collect::<BTreeSet<_>>();
        archive_roster_tsv(&raw, RosterTsv::Teams)?.into_iter().map(|r| {
                let org_id = roster_organization_id(&r[4], &r[7]);
                if let Some(id) = org_id.as_ref().filter(|id| org_ids.insert((*id).clone())) {
                    organizations.push(json!({"id":id,"name":r[5],"formal_name":r[4],"country":r[6]}));
                }
                let categories = if r[2].is_empty() { vec![] } else { vec![&r[2]] };
                json!({"id":r[0],"icpc_id":r[1],"group_ids":categories,"name":r[3],"organization_id":org_id})
            }).collect()
    } else {
        Vec::new()
    };
    let problems = take_list(&mut files, &["problems.json", "problems.yaml"])?.unwrap_or_default();
    let known_orgs = unique_ids(&organizations)?;
    let known_groups = unique_ids(&groups)?;
    unique_ids(&teams)?;
    unique_ids(&problems)?;
    let mut labels = BTreeSet::new();
    for item in &problems {
        let label = item["label"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or(INVALID)?;
        if !labels.insert(label)
            || item["points"]
                .as_i64()
                .is_some_and(|p| !(0..=i64::from(i32::MAX)).contains(&p))
        {
            return Err(INVALID);
        }
    }
    for team in &teams {
        let groups = team["group_ids"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        if groups.len() > 1 {
            return Err(Error(
                StatusCode::UNPROCESSABLE_ENTITY,
                "archive_multiple_team_groups_unsupported",
            ));
        }
        if groups
            .iter()
            .any(|g| g.as_str().is_none_or(|g| !known_groups.contains(g)))
            || team["organization_id"]
                .as_str()
                .is_some_and(|o| !known_orgs.contains(o))
        {
            return Err(INVALID_ROSTER);
        }
    }
    Ok(SetupArchive {
        contest,
        organizations,
        groups,
        teams,
        problems,
        unapplied: files.into_keys().collect(),
    })
}

fn take_object(
    files: &mut BTreeMap<String, Vec<u8>>,
    names: &[&str],
) -> Result<Option<Value>, Error> {
    for name in names {
        if let Some(raw) = files.remove(*name) {
            let v = if name.ends_with(".yaml") {
                serde_yaml::from_slice(&raw).map_err(|_| INVALID)?
            } else {
                serde_json::from_slice(&raw).map_err(|_| INVALID)?
            };
            return Ok(Some(v));
        }
    }
    Ok(None)
}

fn take_list(
    files: &mut BTreeMap<String, Vec<u8>>,
    names: &[&str],
) -> Result<Option<Vec<Value>>, Error> {
    take_object(files, names)?
        .map(|v| v.as_array().cloned().ok_or(INVALID))
        .transpose()
}

fn unique_ids(values: &[Value]) -> Result<BTreeSet<&str>, Error> {
    let mut seen = BTreeSet::new();
    for v in values {
        if !seen.insert(v["id"].as_str().filter(|s| !s.is_empty()).ok_or(INVALID)?) {
            return Err(INVALID);
        }
    }
    Ok(seen)
}

fn timestamp(v: &Value) -> Result<Option<DateTime<Utc>>, Error> {
    if v.is_null() {
        return Ok(None);
    }
    crate::setup::yaml_timestamp(v.as_str().ok_or(INVALID)?)
        .map(Some)
        .map_err(|_| INVALID)
}

fn time_span(v: &Value) -> Result<Option<Duration>, Error> {
    if v.is_null() {
        return Ok(None);
    }
    let seconds = if let Some(s) = v.as_str() {
        if let Some(exact) = crate::setup::duration(s) {
            if exact > Duration::seconds(i64::from(u32::MAX)) {
                return Err(INVALID);
            }
            return Ok(Some(exact));
        }
        let p: Vec<_> = s.split(':').collect();
        match p.as_slice() {
            [hours, minutes, seconds] => {
                let h: u32 = hours.parse().map_err(|_| INVALID)?;
                let m: u8 = minutes.parse().map_err(|_| INVALID)?;
                let s: f64 = seconds.parse().map_err(|_| INVALID)?;
                if m >= 60 || !(0.0..60.0).contains(&s) {
                    return Err(INVALID);
                }
                f64::from(h) * 3600.0 + f64::from(m) * 60.0 + s
            }
            _ => return Err(INVALID),
        }
    } else {
        v.as_f64().ok_or(INVALID)?
    };
    if !(0.0..=f64::from(u32::MAX)).contains(&seconds) {
        return Err(INVALID);
    }
    Ok(Some(Duration::milliseconds(
        (seconds * 1000.0).round() as i64
    )))
}

fn archive_roster_tsv(
    raw: &[u8],
    kind: RosterTsv,
) -> Result<Vec<Vec<std::borrow::Cow<'_, str>>>, Error> {
    let text = std::str::from_utf8(raw).map_err(|_| INVALID)?;
    roster_tsv(text, kind).map_err(|_| INVALID)
}

fn enrich(value: &mut Value, id: Uuid) {
    value["domain_id"] = json!(id);
    value["event_id"] = json!(Uuid::now_v7());
}

#[utoipa::path(post,path="/api/contests/archive", tag="contest", request_body(content=Vec<u8>,content_type="application/zip"),
    params(("external_id"=Option<String>,Query),("profile"=Option<String>,Query, description="setup (default) or history")),
    responses((status=201,description="Contest archive imported under the selected profile")))]
pub(crate) async fn import(
    State(db): State<PgPool>,
    Extension(auth): Extension<AuthContext>,
    Query(opts): Query<ImportOptions>,
    writer: Option<Extension<history::Writer>>,
    bytes: Bytes,
) -> Result<(StatusCode, Json<Value>), Error> {
    require(&auth, STAFF)?;
    let (mut pkg, historical) = tokio::task::spawn_blocking(move || {
        let setup = decode_package(&bytes, opts.external_id.as_deref())?;
        let history = if opts.profile == ImportProfile::History {
            Some(history::decode(&bytes).map_err(|(status, code)| Error(status, code))?)
        } else {
            None
        };
        Ok::<_, Error>((setup, history))
    })
    .await
    .map_err(|_| {
        Error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "archive_parser_unavailable",
        )
    })??;

    let id = Uuid::now_v7();
    enrich(&mut pkg.contest, id);
    for item in pkg
        .organizations
        .iter_mut()
        .chain(pkg.groups.iter_mut())
        .chain(pkg.teams.iter_mut())
    {
        enrich(item, Uuid::now_v7());
    }
    for item in &mut pkg.problems {
        item["event_id"] = json!(Uuid::now_v7());
    }

    let mut result = if let Some(mut historical) = historical {
        let Extension(writer) = writer.ok_or(Error(
            StatusCode::SERVICE_UNAVAILABLE,
            "archive_history_writer_unavailable",
        ))?;
        let embedded_count = historical.embedded.len();
        let staged = writer
            .0
            .stage_sources(std::mem::take(&mut historical.embedded))
            .await
            .map_err(|(status, code)| Error(status, code))?;
        pkg.contest["lifecycle"] = json!("finalized");
        pkg.contest["history_source_contest_id"] = json!(historical.source_contest_id);
        let mut result = sqlx::query_scalar::<_, Value>(
            "SELECT contest_import_archive_history($1,$2,$3,$4,$5,$6,$7)",
        )
        .bind(&pkg.contest)
        .bind(json!(pkg.organizations))
        .bind(json!(pkg.groups))
        .bind(json!(pkg.teams))
        .bind(json!(pkg.problems))
        .bind(&historical.source_contest_id)
        .bind(historical.history.write_batch(staged))
        .fetch_one(&db)
        .await
        .map_err(history_write_error)?;
        result["history"] = json!({
            "source_contest_id":historical.source_contest_id,
            "submissions":historical.history.submissions.len(),
            "judgements":historical.history.judgements.len(),
            "runs":historical.history.runs.len(),
            "clarifications":historical.history.clarifications.len(),
            "embedded_sources":embedded_count,
        });
        result["profile"] = json!("history");
        result
    } else {
        let mut result = write_setup(&db, &pkg).await?;
        result["profile"] = json!("setup");
        result
    };
    if result["profile"] == "setup" {
        result["unapplied_entries"] = json!(pkg.unapplied);
    }
    Ok((StatusCode::CREATED, Json(result)))
}

async fn write_setup(db: &PgPool, package: &SetupArchive) -> Result<Value, Error> {
    Ok(
        sqlx::query_scalar("SELECT contest_apply_archive_setup($1,$2,$3,$4,$5)")
            .bind(&package.contest)
            .bind(json!(package.organizations))
            .bind(json!(package.groups))
            .bind(json!(package.teams))
            .bind(json!(package.problems))
            .fetch_one(db)
            .await?,
    )
}

fn history_write_error(error: sqlx::Error) -> Error {
    if let Some(failure) = error.as_database_error() {
        match failure.code().as_deref() {
            Some("DJ422") if failure.message() == "invalid_archive_clarification_direction" => {
                return Error(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "invalid_archive_clarification_direction",
                )
            }
            Some("DJ422" | "22003") => {
                return Error(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "archive_history_reference_not_mapped",
                )
            }
            Some("DJ409") => {
                return Error(StatusCode::CONFLICT, "archive_history_identity_conflict")
            }
            _ => {}
        }
    }
    error.into()
}

#[utoipa::path(get,path="/api/contests/{id}/archive",tag="contest",params(("id"=Uuid,Path), ("include_sources"=Option<bool>,Query)),responses((status=200,description="ICPC ZIP snapshot with an event index and optional source attachments",body=Vec<u8>,content_type="application/zip")))]
pub(crate) async fn export(
    State(db): State<PgPool>,
    Path(id): Path<Uuid>,
    Extension(auth): Extension<AuthContext>,
    Query(options): Query<ExportOptions>,
    sources: Option<Extension<ArchiveSources>>,
    history_writer: Option<Extension<history::Writer>>,
) -> Result<impl IntoResponse, Error> {
    use SourceReadError::*;
    require(&auth, STAFF)?;
    let mut snapshot = crate::ccs::archive_snapshot(&db, id).await?;
    let file_config = crate::setup::contest_file_config(&db, id).await?;
    // Native DOMjudge's archive importer reads the CSS hex color from `rgb`.
    if let Some(problems) = snapshot
        .iter_mut()
        .find(|(kind, _)| kind == "problems")
        .and_then(|(_, value)| value.as_array_mut())
    {
        for problem in problems {
            if let Some(rgb) = problem["color"].as_str().filter(|color| {
                color.strip_prefix('#').is_some_and(|hex| {
                    matches!(hex.len(), 3 | 6 | 9) && hex.bytes().all(|c| c.is_ascii_hexdigit())
                })
            }) {
                problem["rgb"] = json!(rgb);
            }
        }
    }
    let event_index: Vec<EventIndexEntry> = sqlx::query_as(
        "SELECT ROW_NUMBER() OVER (ORDER BY created_at,id),id,entity_type,entity_id,op,created_at
         FROM events WHERE contest_id=$1 AND entity_type <> 'clarifications'
         ORDER BY created_at,id",
    )
    .bind(id)
    .fetch_all(&db)
    .await?;
    let sources = if options.include_sources {
        let ids = snapshot
            .iter()
            .find(|(kind, _)| kind == "submissions")
            .and_then(|(_, rows)| rows.as_array())
            .into_iter()
            .flatten()
            .map(|row| {
                row["id"]
                    .as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| source_error(Missing))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let historical: Option<String> =
            sqlx::query_scalar("SELECT history_source_contest_id FROM contests WHERE id=$1")
                .bind(id)
                .fetch_one(&db)
                .await?;
        let bundles: history::SourceBundles = if let Some(source) = historical {
            let Extension(writer) = history_writer.ok_or_else(|| source_error(Unavailable))?;
            writer
                .0
                .source_bundles(id, &source, &ids, MAX_BYTES)
                .await
                .map_err(|(status, code)| Error(status, code))?
        } else {
            let Extension(source_reader) = sources.ok_or_else(|| source_error(Unavailable))?;
            let live = ids
                .iter()
                .map(|id| Uuid::parse_str(id).map_err(|_| source_error(Missing)))
                .collect::<Result<Vec<_>, _>>()?;
            (source_reader.0)(id, live, MAX_BYTES)
                .await
                .map_err(source_error)?
                .into_iter()
                .map(|(id, files)| (id.to_string(), files))
                .collect()
        };
        attach_source_references(&mut snapshot, &bundles);
        bundles
    } else {
        vec![]
    };
    let bytes = tokio::task::spawn_blocking(move || {
        encode_package(&snapshot, &event_index, sources, file_config)
    })
    .await
    .map_err(|_| {
        Error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "archive_writer_unavailable",
        )
    })??;
    Ok((
        [
            (header::CONTENT_TYPE, "application/zip"),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=contest-archive.zip",
            ),
            (header::CACHE_CONTROL, "private, no-store"),
        ],
        bytes,
    ))
}

#[utoipa::path(get,path="/api/contests/{id}/archive-history/sources/{submission}",tag="contest",
    params(("id"=Uuid,Path),("submission"=String,Path)),
    responses((status=200,description="Historical submission source ZIP",content_type="application/zip", body=Vec<u8>)))]
pub(crate) async fn historical_source(
    State(db): State<PgPool>,
    Extension(auth): Extension<AuthContext>,
    Path((id, submission)): Path<(Uuid, String)>,
    writer: Option<Extension<history::Writer>>,
) -> Result<impl IntoResponse, Error> {
    require(&auth, STAFF)?;
    let source = sqlx::query_scalar::<_, String>(
        "SELECT history_source_contest_id FROM contests WHERE id=$1 AND history_source_contest_id IS NOT NULL")
        .bind(id).fetch_one(&db).await?;
    let Extension(writer) = writer.ok_or(Error(
        StatusCode::SERVICE_UNAVAILABLE,
        "archive_history_writer_unavailable",
    ))?;
    let files = writer
        .0
        .source_files(id, &source, &submission, MAX_BYTES)
        .await
        .map_err(|(status, code)| Error(status, code))?;
    let bytes = tokio::task::spawn_blocking(move || encode_source_zip(files))
        .await
        .map_err(|_| {
            Error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "archive_writer_unavailable",
            )
        })??;
    Ok((
        [
            (header::CONTENT_TYPE, "application/zip"),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=submission.zip",
            ),
            (header::CACHE_CONTROL, "private, no-store"),
        ],
        bytes,
    ))
}

pub(crate) fn encode_source_zip(files: history::SourceFiles) -> Result<Vec<u8>, Error> {
    const ENCODE: Error = Error(StatusCode::INTERNAL_SERVER_ERROR, "archive_encoding_failed");
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in files {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .map_err(|_| ENCODE)?;
        zip.write_all(&bytes).map_err(|_| ENCODE)?;
    }
    Ok(zip.finish().map_err(|_| ENCODE)?.into_inner())
}

fn source_error(error: SourceReadError) -> Error {
    match error {
        SourceReadError::Missing => Error(StatusCode::CONFLICT, "archive_source_missing"),
        SourceReadError::TooLarge => Error(StatusCode::PAYLOAD_TOO_LARGE, "archive_too_large"),
        SourceReadError::Unavailable => Error(
            StatusCode::SERVICE_UNAVAILABLE,
            "archive_source_unavailable",
        ),
    }
}

fn attach_source_references(snapshot: &mut [(String, Value)], sources: &history::SourceBundles) {
    // Portable packages resolve embedded files by object ID and filename, not by href.
    // DOMjudge 9.0.2 requires a non-relative href before it switches to that path.
    let paths = sources
        .iter()
        .map(|(id, _)| {
            (
                id.as_str(),
                format!("https://archive.invalid/submissions/{id}/submission.zip"),
            )
        })
        .collect::<BTreeMap<_, _>>();
    if let Some(rows) = snapshot
        .iter_mut()
        .find(|(kind, _)| kind == "submissions")
        .and_then(|(_, rows)| rows.as_array_mut())
    {
        for row in rows {
            if let Some(path) = row["id"].as_str().and_then(|id| paths.get(id)) {
                row["files"] =
                    json!([{"href":path,"filename":"submission.zip","mime":"application/zip"}]);
            }
        }
    }
}

fn encode_package(
    snapshot: &[(String, Value)],
    event_index: &[EventIndexEntry],
    sources: history::SourceBundles,
    file_config: crate::setup::CcsContestConfig,
) -> Result<Vec<u8>, Error> {
    const ENCODE: Error = Error(StatusCode::INTERNAL_SERVER_ERROR, "archive_encoding_failed");
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let mut events = Vec::new();
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    zip.start_file("api.json", opts).map_err(|_| ENCODE)?;
    serde_json::to_writer_pretty(&mut zip, &crate::ccs::version_info()).map_err(|_| ENCODE)?;
    let Value::Object(file_config) = serde_json::to_value(file_config).map_err(|_| ENCODE)? else {
        return Err(ENCODE);
    };
    for (kind, value) in snapshot {
        let (name, value) = if kind == "contests" {
            (
                "contest",
                value.as_array().and_then(|v| v.first()).ok_or(ENCODE)?,
            )
        } else {
            (kind.as_str(), value)
        };
        zip.start_file(format!("{name}.json"), opts)
            .map_err(|_| ENCODE)?;
        if kind == "contests" {
            // Keep the CCS event feed unchanged. Only the setup file carries local configuration.
            let mut config = value.as_object().ok_or(ENCODE)?.clone();
            for key in [
                "duration",
                "scoreboard_freeze_duration",
                "scoreboard_thaw_time",
            ] {
                config.remove(key);
            }
            config.extend(file_config.clone());
            serde_json::to_writer_pretty(&mut zip, &config).map_err(|_| ENCODE)?;
        } else {
            serde_json::to_writer_pretty(&mut zip, value).map_err(|_| ENCODE)?;
        }
        if matches!(kind.as_str(), "scoreboard" | "state") {
            continue;
        }
        for item in value
            .as_array()
            .map_or_else(|| vec![value], |a| a.iter().collect())
        {
            let event = if kind == "contests" {
                json!({"type":"contest","id":null,"data":item})
            } else {
                json!({"type":kind,"id":item["id"],"data":item})
            };
            events.push(event);
        }
    }
    if let Some((_, state)) = snapshot.iter().find(|(kind, _)| kind == "state") {
        events.push(json!({"type":"state","id":null,"data":state}));
    }
    zip.start_file("event-feed.ndjson", opts)
        .map_err(|_| ENCODE)?;
    for (index, mut e) in events.into_iter().enumerate() {
        // CCS treats event tokens as opaque strings. These are archive-local sequence numbers.
        e["token"] = Value::String((index + 1).to_string());
        serde_json::to_writer(&mut zip, &e).map_err(|_| ENCODE)?;
        zip.write_all(b"\n").map_err(|_| ENCODE)?;
    }
    zip.start_file("domain-event-index.ndjson", opts)
        .map_err(|_| ENCODE)?;
    for (sequence, event_id, entity_type, entity_id, operation, time) in event_index {
        let index = json!({"sequence":sequence,"event_id":event_id,"entity_type":entity_type,
            "entity_id":entity_id,"operation":operation,"time":time});
        serde_json::to_writer(&mut zip, &index).map_err(|_| ENCODE)?;
        zip.write_all(b"\n").map_err(|_| ENCODE)?;
    }
    let stored = zip::write::SimpleFileOptions::default();
    let mut capacity = MAX_BYTES;
    for (id, files) in sources {
        // Use the original ID as the native archive directory; it must stay inside
        // submissions/ when the consumer extracts the archive.
        if !history_sources::portable_member(&id) {
            return Err(Error(
                StatusCode::UNPROCESSABLE_ENTITY,
                "archive_source_id_not_portable",
            ));
        }
        let mut inner = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, contents) in files {
            inner.start_file(name, opts).map_err(|_| ENCODE)?;
            inner.write_all(&contents).map_err(|_| ENCODE)?;
        }
        let attachment = inner.finish().map_err(|_| ENCODE)?.into_inner();
        capacity = capacity
            .checked_sub(attachment.len())
            .ok_or_else(|| source_error(SourceReadError::TooLarge))?;
        zip.start_file(format!("submissions/{id}/submission.zip"), stored)
            .map_err(|_| ENCODE)?;
        zip.write_all(&attachment).map_err(|_| ENCODE)?;
    }
    let bytes = zip.finish().map_err(|_| ENCODE)?.into_inner();
    if bytes.len() > MAX_BYTES {
        return Err(source_error(SourceReadError::TooLarge));
    }
    Ok(bytes)
}
