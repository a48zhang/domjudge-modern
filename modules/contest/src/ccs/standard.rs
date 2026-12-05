//! [Contest API 2022-07](https://ccs-specs.icpc.io/2022-07/contest_api) read views under the CCS API base.
use super::sources;
use crate::{scoreboard, Error};
use axum::{
    body::Body,
    extract::{Path, Query, State},
    http::header,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
    Extension, Json, Router,
};
use chrono::{DateTime, Utc};
use identity::AuthContext;
use serde::{Deserialize, Deserializer};
use serde_json::{json, Value};
use sqlx::PgPool;
use std::{
    collections::{BTreeSet, HashMap},
    convert::Infallible,
    time::Duration,
};
use uuid::Uuid;

const NOT_FOUND: Error = Error(StatusCode::NOT_FOUND, "not_found");
const CONTEST_PROPS:&str="id name formal_name start_time duration scoreboard_freeze_duration scoreboard_type penalty_time";
const CONTEST_OBJECT:&str="jsonb_build_object('id',external_id,'name',name,'formal_name',name,'start_time',CASE WHEN start_time_enabled THEN start_time END,'duration',COALESCE(to_char(end_time-start_time,'HH24:MI:SS.MS'),'0:00:00'),'scoreboard_freeze_duration',to_char(end_time-freeze_time,'HH24:MI:SS.MS'),'scoreboard_type',CASE WHEN scoring_mode='ioi' THEN 'score' ELSE 'pass-fail' END,'penalty_time',penalty_time)";
const PROPS:&[(&str,&str)]=&[
    ("contests",CONTEST_PROPS),
    ("state","started frozen ended thawed finalized end_of_updates"),
    ("organizations","id name formal_name country"),
    ("groups","id name hidden"),
    ("teams","id name organization_id group_ids"),
    ("problems","id label name ordinal color time_limit test_data_count"),
    ("languages","id name extensions entry_point_required"),
    ("judgement-types","id name penalty solved"),
    ("submissions","id language_id problem_id team_id time contest_time entry_point"),
    ("runs","id judgement_id ordinal judgement_type_id time contest_time run_time"),
    ("judgements","id submission_id judgement_type_id start_time start_contest_time end_time end_contest_time"),
];
pub(super) fn staff(auth: &AuthContext) -> bool {
    super::STAFF_ROLES.iter().any(|r| auth.has(*r))
}
fn judgement_types() -> Vec<Value> {
    [("AC","Accepted",false,true),("WA","Wrong Answer",true,false),("TLE","Time Limit Exceeded",true,false),
     ("MLE","Memory Limit Exceeded",true,false),("RTE","Run-Time Error",true,false),("OLE","Output Limit Exceeded",true,false),
     ("CE","Compiler Error",false,false),("JE","Judging Error",false,false),("PE","Presentation Error",true,false)]
        .into_iter().map(|(id,name,penalty,solved)|json!({"id":id,"name":name,"penalty":penalty,"solved":solved})).collect()
}
pub(crate) fn version_info() -> Value {
    json!({"version":"2022-07","version_url":"https://ccs-specs.icpc.io/2022-07/contest_api","provider":{"name":"DOMjudge Modern"}})
}
async fn api() -> Json<Value> {
    Json(version_info())
}
fn access_document(scored: bool, source_links: bool) -> Value {
    let endpoints = PROPS
        .iter()
        .map(|(kind, properties)| {
            let mut properties = properties.split_whitespace().collect::<Vec<_>>();
            if scored && *kind == "judgements" {
                properties.push("score");
            }
            if source_links && *kind == "submissions" {
                properties.push("files");
            }
            json!({"type":kind,"properties":properties})
        })
        .collect::<Vec<_>>();
    json!({"capabilities":[],"endpoints":endpoints})
}

async fn access(Extension(auth): Extension<AuthContext>) -> Json<Value> {
    Json(access_document(false, sources::allowed(&auth)))
}

async fn contest_access(
    State(db): State<PgPool>,
    Path(external): Path<String>,
    Extension(auth): Extension<AuthContext>,
) -> Result<Json<Value>, Error> {
    let (scored, capability) =
        super::clarifications::Scope::capabilities(&db, &external, &auth).await?;
    let mut document = access_document(scored, sources::allowed(&auth));
    if let Some(endpoints) = document["endpoints"].as_array_mut() {
        endpoints
            .push(json!({"type":"clarifications","properties":super::clarifications::PROPERTIES}));
    }
    document["capabilities"] = json!(capability.into_iter().collect::<Vec<_>>());
    Ok(Json(document))
}
pub(super) async fn contest_list(
    State(db): State<PgPool>,
    Extension(auth): Extension<AuthContext>,
) -> Result<Json<Vec<Value>>, Error> {
    let sql =
        format!("SELECT {CONTEST_OBJECT} FROM contests WHERE $1 OR (public AND browsing_open) ORDER BY external_id");
    let rows = sqlx::query_scalar(&sql)
        .bind(staff(&auth))
        .fetch_all(&db)
        .await?;
    Ok(Json(rows))
}
pub(super) async fn contest(
    State(db): State<PgPool>,
    Path(external): Path<String>,
    Extension(auth): Extension<AuthContext>,
) -> Result<Json<Value>, Error> {
    let sql =
        format!("SELECT {CONTEST_OBJECT} FROM contests WHERE external_id=$1 AND ($2 OR (public AND browsing_open))");
    let row = sqlx::query_scalar(&sql)
        .bind(external)
        .bind(staff(&auth))
        .fetch_one(&db)
        .await?;
    Ok(Json(row))
}
pub(super) async fn resolve(db: &PgPool, external: &str, is_staff: bool) -> Result<Uuid, Error> {
    Ok(sqlx::query_scalar(
        "SELECT id FROM contests WHERE external_id=$1 AND ($2 OR (public AND browsing_open))",
    )
    .bind(external)
    .bind(is_staff)
    .fetch_one(db)
    .await?)
}
async fn load_state(db: &PgPool, id: Uuid) -> Result<Value, Error> {
    Ok(super::state_events::current(db, id, Utc::now()).await?)
}
async fn state(
    State(db): State<PgPool>,
    Path(external): Path<String>,
    Extension(auth): Extension<AuthContext>,
) -> Result<Json<Value>, Error> {
    Ok(Json(
        load_state(&db, resolve(&db, &external, staff(&auth)).await?).await?,
    ))
}
async fn records(
    db: &PgPool,
    contest: Uuid,
    is_staff: bool,
    kind: &str,
    object: Option<&str>,
    source_links: Option<&str>,
) -> Result<Vec<Value>, Error> {
    let source_links = source_links.filter(|_| kind == "submissions");
    project_records(
        db,
        contest,
        is_staff,
        kind,
        RecordSelection::Object(object),
        RecordView::Standard,
        None,
        source_links.is_some(),
    )
    .await
    .map(|rows| sources::link_rows(rows, source_links))
}

pub(super) async fn legacy_records(
    db: &PgPool,
    contest: Uuid,
    is_staff: bool,
    kind: &str,
) -> Result<Vec<Value>, Error> {
    project_records(
        db,
        contest,
        is_staff,
        kind,
        RecordSelection::Object(None),
        RecordView::LegacyCollection,
        None,
        false,
    )
    .await
}

pub(super) struct NativeSubmissionFilter<'a> {
    pub ids: Option<&'a [String]>,
    pub language: Option<&'a str>,
    pub include_late: bool,
    pub own_user: Option<Uuid>,
    pub own_only: bool,
}

pub(super) async fn native_submissions(
    db: &PgPool,
    contest: Uuid,
    staff: bool,
    filter: NativeSubmissionFilter<'_>,
    source_links: Option<&str>,
) -> Result<Vec<Value>, Error> {
    project_records(
        db,
        contest,
        staff,
        "submissions",
        RecordSelection::Object(None),
        RecordView::LegacyCollection,
        Some(filter),
        source_links.is_some(),
    )
    .await
    .map(|rows| sources::link_rows(rows, source_links))
}

#[derive(Clone, Copy)]
enum RecordView {
    Standard,
    LegacyCollection,
    ExtendedFeed,
}

async fn event_records(
    db: &PgPool,
    contest: Uuid,
    kind: &str,
    selection: RecordSelection<'_>,
    strict: bool,
    source_links: Option<&str>,
) -> Result<Vec<Value>, Error> {
    let source_links = source_links.filter(|_| kind == "submissions");
    let view = if strict {
        RecordView::Standard
    } else {
        RecordView::ExtendedFeed
    };
    project_records(
        db,
        contest,
        true,
        kind,
        selection,
        view,
        None,
        source_links.is_some(),
    )
    .await
    .map(|rows| sources::link_rows(rows, source_links))
}

// Only the bound historical source contributes to an imported contest projection.
const HISTORY_SUBMISSIONS: &str = r#"
    SELECT s.*,c.staff,c.legacy,c.extended_feed,c.start_time,c.scoring_mode,
           c.freeze_time,c.unfreeze_time,c.source_refs
    FROM scope c JOIN judging_history_submissions s
      ON s.contest_id=c.id AND s.source_contest_id=c.history_source_contest_id
    JOIN teams t ON t.id=s.team_id AND t.contest_id=c.id
    LEFT JOIN team_categories g ON g.id=t.category_id
    WHERE (c.staff OR t.user_id=c.own_user OR (NOT c.own_only AND NOT COALESCE(g.hidden,false)))
      AND (NOT c.hide_late OR c.end_time IS NULL OR s.submitted_at<c.end_time)
"#;

const HISTORY_SUBMISSION_RECORD: &str = r#"
    SELECT s.external_id AS k, jsonb_build_object(
       'id',s.external_id,'language_id',s.language_id,'problem_id',s.problem_id,'team_id',s.team_id,
       'time',s.submitted_at,
       'contest_time',COALESCE(s.frame->>'contest_time',to_char(s.submitted_at-s.start_time,'HH24:MI:SS.MS'),'0:00:00'),
       'entry_point',s.entry_point) || CASE WHEN s.source_refs AND jsonb_array_length(s.files)>0
       THEN jsonb_build_object('_source',s.source_contest_id) ELSE '{}'::jsonb END AS v
    FROM historical s
"#;

const HISTORY_JUDGEMENT_RECORD: &str = r#"
    SELECT j.external_id AS k,jsonb_build_object(
       'id',j.external_id,'submission_id',s.external_id,'judgement_type_id',j.verdict,
       'start_time',j.started_at,'start_contest_time',COALESCE(j.frame->>'start_contest_time',to_char(j.started_at-s.start_time,'HH24:MI:SS.MS')),
       'end_time',j.finished_at,'end_contest_time',COALESCE(j.frame->>'end_contest_time',to_char(j.finished_at-s.start_time,'HH24:MI:SS.MS'))
    ) || CASE WHEN s.scoring_mode='ioi' AND j.score IS NOT NULL THEN jsonb_build_object('score',j.score) ELSE '{}'::jsonb END
      || CASE WHEN s.extended_feed THEN '{"valid":true}'::jsonb ELSE '{}'::jsonb END AS v
    FROM historical s JOIN judging_history_judgements j
      ON j.contest_id=s.contest_id AND j.source_contest_id=s.source_contest_id
      AND j.submission_id=s.external_id AND j.external_id=s.effective_judgement_id
    WHERE (NOT s.legacy OR j.verdict IS NOT NULL)
      AND (s.staff OR s.freeze_time IS NULL OR now()<s.freeze_time OR s.submitted_at<s.freeze_time OR s.unfreeze_time<=now())
"#;

enum RecordSelection<'a> {
    Object(Option<&'a str>),
    EventKeys(&'a [String]),
}

async fn project_records(
    db: &PgPool,
    contest: Uuid,
    is_staff: bool,
    kind: &str,
    selection: RecordSelection<'_>,
    view: RecordView,
    native: Option<NativeSubmissionFilter<'_>>,
    source_refs: bool,
) -> Result<Vec<Value>, Error> {
    let (object, event_keys) = match selection {
        RecordSelection::Object(object) => (object, None),
        RecordSelection::EventKeys(keys) => (None, Some(keys)),
    };
    if kind == "runs" {
        return super::runs::selected_records(db, contest, is_staff, object, event_keys).await;
    }
    if kind == "judgement-types" {
        return Ok(judgement_types()
            .into_iter()
            .filter(|v| {
                object.is_none_or(|id| v["id"] == id)
                    && event_keys.is_none_or(|ids| ids.iter().any(|id| v["id"] == id.as_str()))
            })
            .collect());
    }
    // The CTE gives every projection the same contest, role and optional object-ID contract.
    let projection=match kind{
        "organizations"=>"SELECT o.id::text k,jsonb_build_object('id',o.id,'name',COALESCE(NULLIF(o.short_name,''),o.name),'formal_name',o.name,'country',o.country) v FROM affiliations o JOIN scope c ON o.contest_id=c.id",
        "groups"=>"SELECT g.id::text k,jsonb_build_object('id',g.id,'name',g.name,'hidden',g.hidden) v FROM team_categories g JOIN scope c ON g.contest_id=c.id WHERE c.staff OR NOT g.hidden",
        "teams"=>"SELECT t.id::text k,jsonb_build_object('id',t.id,'name',t.name,'organization_id',t.affiliation_id,'group_ids',CASE WHEN t.category_id IS NULL THEN '[]'::jsonb ELSE jsonb_build_array(t.category_id) END) v FROM teams t JOIN scope c ON t.contest_id=c.id LEFT JOIN team_categories g ON g.id=t.category_id WHERE c.staff OR NOT COALESCE(g.hidden,false)",
        "problems"=>"SELECT p.id::text k,jsonb_build_object('id',p.id,'label',cp.short_name,'name',p.name,'ordinal',row_number() OVER(ORDER BY cp.ordinal,cp.short_name)-1,'color',cp.color,'time_limit',COALESCE(v.limits->'time_limit','1'::jsonb),'test_data_count',COALESCE(jsonb_array_length(v.testcases),0)) || CASE WHEN c.legacy THEN jsonb_build_object('short_name',cp.short_name,'externalid',p.external_id) WHEN c.extended_feed THEN jsonb_build_object('externalid',p.external_id) ELSE '{}'::jsonb END v FROM scope c JOIN contest_problems cp ON cp.contest_id=c.id JOIN problems p ON p.id=cp.problem_id LEFT JOIN problem_versions v ON v.id=p.active_version_id",
        "languages"=>"SELECT l.id::text k,jsonb_build_object('id',l.id,'name',l.name,'extensions',l.extensions,'entry_point_required',l.entry_point_required) v FROM languages l CROSS JOIN scope",
        "submissions"=>"SELECT s.id::text k,jsonb_build_object('id',s.id,'language_id',s.language_id,'problem_id',s.problem_id,'team_id',s.team_id,'time',s.created_at,'contest_time',COALESCE(to_char(s.created_at-c.start_time,'HH24:MI:SS.MS'),'0:00:00'),'entry_point',s.entry_point) || CASE WHEN c.source_refs AND s.scope_type='contest' AND jsonb_array_length(s.files_manifest)>0 THEN '{\"_source\":true}'::jsonb ELSE '{}'::jsonb END v FROM scope c JOIN submissions s ON s.contest_id=c.id JOIN teams t ON t.id=s.team_id JOIN contest_problems cp ON cp.contest_id=c.id AND cp.problem_id=s.problem_id LEFT JOIN team_categories g ON g.id=t.category_id WHERE c.history_source_contest_id IS NULL AND s.valid AND (c.staff OR t.user_id=c.own_user OR (NOT c.own_only AND NOT COALESCE(g.hidden,false))) AND (NOT c.hide_late OR c.end_time IS NULL OR s.created_at<c.end_time)",
        "judgements"=>"SELECT j.id::text k,jsonb_build_object('id',j.id,'submission_id',s.id,'judgement_type_id',j.verdict,'start_time',COALESCE(comp.first_claim_at,s.created_at),'start_contest_time',COALESCE(to_char(COALESCE(comp.first_claim_at,s.created_at)-c.start_time,'HH24:MI:SS.MS'),'0:00:00'),'end_time',j.finished_at,'end_contest_time',to_char(j.finished_at-c.start_time,'HH24:MI:SS.MS')) || CASE WHEN c.scoring_mode='ioi' THEN jsonb_build_object('score', COALESCE(j.score, 0)) ELSE '{}'::jsonb END || CASE WHEN c.extended_feed THEN '{\"valid\":true}'::jsonb ELSE '{}'::jsonb END v FROM scope c JOIN submissions s ON s.contest_id=c.id JOIN judgings j ON j.id=s.active_judging_id LEFT JOIN judge_tasks comp ON comp.judging_id=j.id AND comp.kind='compile' JOIN teams t ON t.id=s.team_id JOIN contest_problems cp ON cp.contest_id=c.id AND cp.problem_id=s.problem_id LEFT JOIN team_categories g ON g.id=t.category_id WHERE c.history_source_contest_id IS NULL AND s.valid AND (NOT c.legacy OR (j.verdict IS NOT NULL AND (c.end_time IS NULL OR s.created_at<c.end_time))) AND (c.staff OR (NOT COALESCE(g.hidden,false) AND (c.freeze_time IS NULL OR now()<c.freeze_time OR s.created_at<c.freeze_time OR c.unfreeze_time<=now())))",
        _=>return Err(NOT_FOUND)
    };
    let historical = match kind {
        "submissions" => Some(HISTORY_SUBMISSION_RECORD),
        "judgements" => Some(HISTORY_JUDGEMENT_RECORD),
        _ => None,
    };
    let (history_cte, history_union) = historical
        .map(|query| {
            (
                format!(", historical AS ({HISTORY_SUBMISSIONS})"),
                format!(" UNION ALL {query}"),
            )
        })
        .unwrap_or_default();
    let legacy = matches!(view, RecordView::LegacyCollection);
    let sql = format!(
        "WITH scope AS (
        SELECT c.*, $2::boolean staff, $4::boolean legacy, $5::boolean extended_feed,
               $6::boolean hide_late, $7::uuid own_user, $8::boolean own_only, $11::boolean source_refs
        FROM contests c WHERE c.id=$1
    ){history_cte}, projected AS ({projection}{history_union})
    SELECT jsonb_strip_nulls(v) FROM projected WHERE ($3::text IS NULL OR k=$3)
        AND ($9::text[] IS NULL OR k=ANY($9)) AND ($10::text IS NULL OR v->>'language_id'=$10)
    ORDER BY k"
    );
    Ok(sqlx::query_scalar(&sql)
        .bind(contest)
        .bind(is_staff)
        .bind(object)
        .bind(legacy)
        .bind(matches!(view, RecordView::ExtendedFeed))
        .bind(legacy && !native.as_ref().is_some_and(|f| f.include_late))
        .bind(native.as_ref().and_then(|f| f.own_user))
        .bind(native.as_ref().is_some_and(|f| f.own_only))
        .bind(event_keys.or_else(|| native.as_ref().and_then(|f| f.ids)))
        .bind(native.as_ref().and_then(|f| f.language))
        .bind(source_refs)
        .fetch_all(db)
        .await?)
}
pub(super) async fn source_ref(
    db: &PgPool,
    contest: Uuid,
    is_staff: bool,
    submission: &str,
    native: Option<NativeSubmissionFilter<'_>>,
) -> Result<Option<sources::SourceRef>, Error> {
    let view = if native.is_some() {
        RecordView::LegacyCollection
    } else {
        RecordView::Standard
    };
    let rows = project_records(
        db,
        contest,
        is_staff,
        "submissions",
        RecordSelection::Object(Some(submission)),
        view,
        native,
        true,
    )
    .await?;
    Ok(rows.into_iter().next().and_then(sources::take_ref))
}

async fn collection(
    State(db): State<PgPool>,
    Path((external, kind)): Path<(String, String)>,
    Extension(auth): Extension<AuthContext>,
) -> Result<Json<Vec<Value>>, Error> {
    let role = staff(&auth);
    let id = resolve(&db, &external, role).await?;
    Ok(Json(
        records(
            &db,
            id,
            role,
            &kind,
            None,
            sources::allowed(&auth).then_some(external.as_str()),
        )
        .await?,
    ))
}
async fn object(
    State(db): State<PgPool>,
    Path((external, kind, object)): Path<(String, String, String)>,
    Extension(auth): Extension<AuthContext>,
) -> Result<Json<Value>, Error> {
    let role = staff(&auth);
    let id = resolve(&db, &external, role).await?;
    Ok(Json(
        records(
            &db,
            id,
            role,
            &kind,
            Some(&object),
            sources::allowed(&auth).then_some(external.as_str()),
        )
        .await?
        .into_iter()
        .next()
        .ok_or(NOT_FOUND)?,
    ))
}
#[derive(Deserialize)]
struct ScoreQuery {
    group_id: Option<Uuid>,
}
async fn score(
    State(db): State<PgPool>,
    Path(external): Path<String>,
    Extension(auth): Extension<AuthContext>,
    Query(query): Query<ScoreQuery>,
) -> Result<Json<Value>, Error> {
    let role = staff(&auth);
    let id = resolve(&db, &external, role).await?;
    if let Some(group) = query.group_id {
        if records(&db, id, role, "groups", Some(&group.to_string()), None)
            .await?
            .is_empty()
        {
            return Err(NOT_FOUND);
        }
    }
    Ok(Json(load_score(&db, id, role, query.group_id).await?))
}
async fn load_score(
    db: &PgPool,
    id: Uuid,
    role: bool,
    group: Option<Uuid>,
) -> Result<Value, Error> {
    let now = Utc::now();
    let (start, mode): (Option<DateTime<Utc>>, String) =
        sqlx::query_as("SELECT start_time,scoring_mode FROM contests WHERE id=$1")
            .bind(id)
            .fetch_one(db)
            .await?;
    let board = scoreboard::load(
        db,
        id,
        if role {
            scoreboard::View::Jury
        } else {
            scoreboard::View::Public
        },
        scoreboard::Filters::for_group(group),
        now,
    )
    .await?;
    let rows=board.rows.iter().filter_map(|r|r.rank.map(|rank|(r,rank))).map(|(r,rank)|{
        let value=if mode=="ioi"{json!({"score":r.points})}else{json!({"num_solved":r.solved_count,"total_time":r.penalty})};
        let problems=r.cells.iter().zip(&board.problems).map(|(cell,problem)|{
            let mut p=json!({"problem_id":problem.id,"num_judged":cell.attempts,"num_pending":cell.pending});
            if mode=="ioi"{p["score"]=json!(cell.score);}else{p["solved"]=json!(cell.solved);}
            if let Some(t)=cell.time{p["time"]=json!(t);}
            p
        }).collect::<Vec<_>>();
        json!({"team_id":r.team_id,"rank":rank,"score":value,"problems":problems})
    }).collect::<Vec<_>>();
    let seconds = start.map_or(0, |t| (now - t).num_seconds().max(0));
    let relative = format!(
        "{}:{:02}:{:02}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    );
    Ok(
        json!({"time":now,"contest_time":relative,"state":super::state_events::current(db,id,now).await?,"rows":rows}),
    )
}
pub(crate) async fn archive_snapshot(db: &PgPool, id: Uuid) -> Result<Vec<(String, Value)>, Error> {
    let sql = format!("SELECT {CONTEST_OBJECT} FROM contests WHERE id=$1");
    let contest: Value = sqlx::query_scalar(&sql).bind(id).fetch_one(db).await?;
    let mut items = vec![
        ("contests".to_owned(), json!([contest])),
        ("state".to_owned(), load_state(db, id).await?),
    ];
    for (kind, _) in PROPS
        .iter()
        .filter(|(kind, _)| *kind != "contests" && *kind != "state")
    {
        items.push((
            (*kind).to_owned(),
            json!(records(db, id, true, kind, None, None).await?),
        ));
    }
    items.push((
        "clarifications".to_owned(),
        json!(super::clarifications::archive_records(db, id).await?),
    ));
    items.push((
        "scoreboard".to_owned(),
        load_score(db, id, true, None).await?,
    ));
    Ok(items)
}
pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route("/", get(api))
        .route("/access", get(access))
        .route("/contests", get(contest_list))
        .route("/contests/{external}", get(contest))
        .route("/contests/{external}/access", get(contest_access))
        .route("/contests/{external}/state", get(state))
        .route("/contests/{external}/scoreboard", get(score))
        .route("/contests/{external}/event-feed", get(feed))
        .route(
            "/contests/{external}/submissions/{submission}/files",
            get(sources::scoped),
        )
        .route(
            "/contests/{external}/clarifications",
            get(super::clarifications::collection).post(super::clarifications::post),
        )
        .route(
            "/contests/{external}/clarifications/{id}",
            get(super::clarifications::object).put(super::clarifications::put),
        )
        .route("/contests/{external}/{kind}", get(collection))
        .route("/contests/{external}/{kind}/{object}", get(object))
}

#[derive(Deserialize)]
struct FeedQuery {
    since_token: Option<Uuid>,
    #[serde(default, deserialize_with = "parse_strict")]
    strict: bool,
}

fn parse_strict<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    match String::deserialize(d)?.to_ascii_lowercase().as_str() {
        "true" | "1" | "on" | "yes" => Ok(true),
        "" | "false" | "0" | "off" | "no" => Ok(false),
        _ => Err(serde::de::Error::custom("strict must be a boolean")),
    }
}

fn event_frame(
    kind: &str,
    id: Option<&str>,
    data: Value,
    token: Option<Uuid>,
    time: Option<DateTime<Utc>>,
) -> Value {
    let mut frame = json!({"type":kind,"id":id,"data":data});
    if let Some(token) = token {
        frame["token"] = json!(token);
    }
    if let Some(time) = time {
        frame["time"] = json!(time);
    }
    frame
}

fn tail_kind(kind: &str) -> Option<&'static str> {
    let kind = if kind == "judgings" {
        "judgements"
    } else {
        kind
    };
    PROPS.iter().map(|(kind, _)| *kind).find(|&t| t == kind)
}

async fn feed(
    State(db): State<PgPool>,
    Path(external): Path<String>,
    Extension(auth): Extension<AuthContext>,
    Query(cursor): Query<FeedQuery>,
) -> Result<Response, Error> {
    crate::require(&auth, super::STAFF_ROLES)?;
    let id = resolve(&db, &external, true).await?;
    let strict = cursor.strict;
    let source_links = sources::allowed(&auth).then_some(external);
    let mut next_due;
    let mut bootstrap = Vec::new();
    let closed;
    let after = if let Some(token) = cursor.since_token {
        closed = super::state_events::resume_cursor(&db, id, token)
            .await?
            .ok_or(Error(StatusCode::BAD_REQUEST, "unknown_since_token"))?;
        next_due = if closed {
            None
        } else {
            super::state_events::advance(&db, id).await?
        };
        Some(token)
    } else {
        next_due = super::state_events::advance(&db, id).await?;
        let baseline = super::state_events::baseline(&db, id).await?;
        closed = baseline.terminal.is_some();
        let sql = format!("SELECT {CONTEST_OBJECT} FROM contests WHERE id=$1");
        let c: Value = sqlx::query_scalar(&sql).bind(id).fetch_one(&db).await?;
        bootstrap.push(event_frame("contest", None, c, None, None));
        let state = if let Some((id, created_at)) = baseline.terminal {
            event_frame(
                "state",
                None,
                baseline.state,
                Some(id),
                (!strict).then_some(created_at),
            )
        } else {
            event_frame("state", None, baseline.state, None, None)
        };
        if !closed {
            bootstrap.push(state.clone());
        }
        for (kind, _) in PROPS
            .iter()
            .filter(|(kind, _)| *kind != "contests" && *kind != "state")
        {
            for object in event_records(
                &db,
                id,
                kind,
                RecordSelection::Object(None),
                strict,
                source_links.as_deref(),
            )
            .await?
            {
                let key = object["id"].as_str().map(str::to_owned);
                bootstrap.push(event_frame(kind, key.as_deref(), object, None, None));
            }
        }
        for object in super::clarifications::staff_records(&db, id).await? {
            let key = object["id"].as_str().map(str::to_owned);
            bootstrap.push(event_frame(
                "clarifications",
                key.as_deref(),
                object,
                None,
                None,
            ));
        }
        if closed {
            bootstrap.push(state);
        }
        baseline.watermark
    };
    let stream = async_stream::stream! {
        let mut token=after;
        for value in bootstrap {yield Ok::<_,Infallible>(format!("{value}\n"));}
        if closed {return;}
        // A configuration change could have landed between the initial advance and
        // the bootstrap cursor. Re-read once before tailing that cursor.
        let mut clock_changed=cursor.since_token.is_none();
        'feed:loop{
            if clock_changed || next_due.is_some_and(|due| due <= Utc::now()) {
                let Ok(next)=super::state_events::advance(&db,id).await else{break};
                next_due=next;
                clock_changed=false;
            }
            let Ok(page)=sqlx::query_as::<_, (Uuid,String,Uuid,String,DateTime<Utc>,Option<Value>)>(
                "SELECT id,entity_type,entity_id,op,created_at,
                        CASE WHEN entity_type='state' THEN payload END FROM events
                 WHERE contest_id=$1 AND ($2::uuid IS NULL OR id>$2)
                 AND (entity_type <> 'clarifications' OR op IN ('create','delete'))
                 ORDER BY id LIMIT 500"
            ).bind(id).bind(token).fetch_all(&db).await else{break};
            let full=page.len()==500;
            // These are current projections, not historical versions. Resolve the
            // distinct keys for a kind at its first frame, then replay every
            // original event in cursor order, even when a key repeats.
            let mut keys_by_kind: HashMap<&str, BTreeSet<String>> = HashMap::new();
            let mut clarification_keys = BTreeSet::new();
            for (_,kind,key,op,_,_) in &page {
                if op=="end_of_updates" && kind=="state" { break; }
                if op!="delete" && kind!="state" && kind!="contests" {
                    if kind=="clarifications" {
                        clarification_keys.insert(*key);
                    } else if let Some(kind)=tail_kind(kind) {
                        keys_by_kind.entry(kind).or_default().insert(key.to_string());
                    }
                }
            }
            let mut projections = HashMap::<&str, HashMap<String,Value>>::new();
            let mut contest_projection = None;
            let mut clarifications = None;
            for (cursor,kind,key,op,created_at,payload) in &page{
                let cursor=*cursor;
                let key=*key;
                token=Some(cursor);
                let time=(!strict).then_some(*created_at);
                if kind=="contests"{
                    if contest_projection.is_none() {
                        let sql=format!("SELECT {CONTEST_OBJECT} FROM contests WHERE id=$1");
                        let Ok(data)=sqlx::query_scalar::<_,Value>(&sql).bind(id).fetch_one(&db).await else{break 'feed};
                        contest_projection=Some(data);
                    }
                    clock_changed=true;
                    let notice=event_frame("contest", None, contest_projection.clone().unwrap_or(Value::Null), token, time);
                    yield Ok(format!("{notice}\n"));
                    continue;
                }
                if let Some(data)=payload{
                    let notice=event_frame("state", None, data.clone(), token, time);
                    yield Ok(format!("{notice}\n"));
                    if op=="end_of_updates" {break 'feed;}
                    continue;
                }
                if kind=="clarifications"{
                    let data=if op=="delete"{Value::Null}else{
                        if clarifications.is_none() {
                            let keys=std::mem::take(&mut clarification_keys).into_iter().collect();
                            let Ok(rows)=super::clarifications::staff_event_records(&db,id,keys).await else{break 'feed};
                            clarifications=Some(rows);
                        }
                        clarifications.as_ref().and_then(|rows| rows.get(&key)).cloned().unwrap_or(Value::Null)
                    };
                    let key=data["id"].as_str().map(str::to_owned).unwrap_or_else(||key.to_string());
                    let notice=event_frame("clarifications", Some(&key), data, token, time);
                    yield Ok(format!("{notice}\n"));
                    continue;
                }
                let Some(kind)=tail_kind(kind) else{continue};
                let key=key.to_string();
                let data=if op=="delete"{Value::Null}else{
                    if let Some(keys)=keys_by_kind.remove(kind) {
                        let keys=keys.into_iter().collect::<Vec<_>>();
                        let Ok(rows)=event_records(&db,id,kind,RecordSelection::EventKeys(&keys),
                            strict,source_links.as_deref()).await else{break 'feed};
                        let mut by_id=HashMap::with_capacity(rows.len());
                        for row in rows {
                            if let Some(id)=row["id"].as_str().map(str::to_owned) {
                                by_id.entry(id).or_insert(row);
                            }
                        }
                        projections.insert(kind,by_id);
                    }
                    projections.get(kind).and_then(|rows| rows.get(&key)).cloned().unwrap_or(Value::Null)
                };
                let notice=event_frame(kind, Some(&key), data, token, time);
                yield Ok(format!("{notice}\n"));
            }
            if !full{
                yield Ok("\n".to_string());
                if !clock_changed {
                    let poll=Duration::from_secs(2);
                    let delay=next_due.map_or(poll, |due| (due-Utc::now()).to_std()
                        .unwrap_or_default().min(poll));
                    tokio::time::sleep(delay).await;
                }
            }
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
