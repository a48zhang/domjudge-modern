use crate::{require, scoreboard::Interval, Error};
use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{get, post},
    Extension, Json, Router,
};
use chrono::{DateTime, Utc};
use identity::{AuthContext, Role};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

const BAD: Error = Error(StatusCode::BAD_REQUEST, "invalid_contest_configuration");
const CONFLICT: Error = Error(StatusCode::CONFLICT, "invalid_lifecycle_transition");
const NOT_FOUND: Error = Error(StatusCode::NOT_FOUND, "not_found");

#[derive(Clone, Copy, Debug, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Activate,
    Start,
    Freeze,
    End,
    Unfreeze,
    Deactivate,
    Finalize,
}
pub fn transition(from: &str, action: Action) -> Option<&'static str> {
    match (from, action) {
        ("draft" | "inactive", Action::Activate) => Some("active"),
        ("active", Action::Start) => Some("started"),
        ("started", Action::Freeze) => Some("frozen"),
        ("started" | "frozen", Action::End) => Some("ended"),
        ("ended", Action::Unfreeze) => Some("unfrozen"),
        ("active" | "ended" | "unfrozen", Action::Deactivate) => Some("inactive"),
        ("inactive" | "unfrozen", Action::Finalize) => Some("finalized"),
        _ => None,
    }
}

#[derive(Deserialize, utoipa::ToSchema, serde::Serialize)]
struct ContestConfig {
    external_id: String,
    name: String,
    start_time: Option<DateTime<Utc>>,
    freeze_time: Option<DateTime<Utc>>,
    end_time: Option<DateTime<Utc>>,
    unfreeze_time: Option<DateTime<Utc>>,
    #[serde(default)]
    removed_intervals: Vec<Interval>,
    #[serde(default)]
    start_time_enabled: bool,
    /// Operator-controlled submission permission. An omitted edit retains the stored setting.
    submission_enabled: Option<bool>,
    #[serde(default)]
    public: bool,
    #[serde(default = "penalty")]
    penalty_time: i32,
    #[serde(default = "icpc")]
    scoring_mode: String,
}
fn penalty() -> i32 {
    20
}
fn icpc() -> String {
    "icpc".into()
}
impl ContestConfig {
    fn validate(&self) -> Result<(), Error> {
        let times = [
            self.start_time,
            self.freeze_time,
            self.end_time,
            self.unfreeze_time,
        ];
        let mut defined = times.into_iter().flatten();
        let sorted = defined
            .try_fold(None, |last: Option<DateTime<Utc>>, current| {
                if last.is_some_and(|value| value > current) {
                    None
                } else {
                    Some(Some(current))
                }
            })
            .is_some();
        if self.name.trim().is_empty()
            || self.external_id.trim().is_empty()
            || self.penalty_time < 0
            || (self.start_time_enabled && self.start_time.is_none())
            || !sorted
            || self.removed_intervals.iter().any(|i| i.start >= i.end)
            || !matches!(self.scoring_mode.as_str(), "icpc" | "ioi")
        {
            return Err(BAD);
        }
        Ok(())
    }
}

#[derive(Deserialize, Default, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct CatalogScope {
    public_only: Option<bool>,
}

#[utoipa::path(get, path="/api/contests", tag="contest", params(CatalogScope), responses((status=200, description="Success", body=[ContestDto]))) ]
async fn list(
    State(db): State<PgPool>,
    Extension(auth): Extension<AuthContext>,
    Query(scope): Query<CatalogScope>,
) -> Result<Json<Vec<Value>>, Error> {
    let elevated =
        !scope.public_only.unwrap_or_default() && (auth.has(Role::Jury) || auth.has(Role::Admin));
    let member = (!scope.public_only.unwrap_or_default())
        .then_some(auth.user_id)
        .flatten();
    let rows=sqlx::query_scalar("SELECT (to_jsonb(c) - 'tenant_id' - 'history_source_contest_id') || jsonb_build_object('shortname',c.external_id,'allow_submit',contest_accepts_team_receipts(c, now())) FROM contests c WHERE $1 OR (c.browsing_open AND (c.public OR EXISTS (SELECT 1 FROM teams WHERE contest_id=c.id AND user_id=$2))) ORDER BY start_time DESC NULLS LAST,id")
        .bind(elevated).bind(member).fetch_all(&db).await?;
    Ok(Json(rows))
}
#[utoipa::path(post, path="/api/contests", tag="contest", request_body=ContestConfig, responses((status=201, description="Success", body=ContestDto))) ]
async fn create(
    State(db): State<PgPool>,
    Extension(auth): Extension<AuthContext>,
    Json(c): Json<ContestConfig>,
) -> Result<(StatusCode, Json<Value>), Error> {
    require(&auth, &[Role::Jury, Role::Admin])?;
    persist_create(&db, c).await
}
async fn persist_create(db: &PgPool, c: ContestConfig) -> Result<(StatusCode, Json<Value>), Error> {
    c.validate()?;
    let r=sqlx::query_scalar("WITH changed AS (INSERT INTO contests(id,external_id,name,start_time,start_time_enabled,freeze_time,end_time,unfreeze_time,removed_intervals,penalty_time,scoring_mode,public,submission_enabled) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13) RETURNING *), event AS (INSERT INTO events(id,contest_id,entity_type,entity_id,op,payload) SELECT $14,id,'contests',id,'create',to_jsonb(changed)-'tenant_id'-'history_source_contest_id' FROM changed) SELECT to_jsonb(changed)-'tenant_id'-'history_source_contest_id' FROM changed")
        .bind(Uuid::now_v7()).bind(c.external_id).bind(c.name).bind(c.start_time).bind(c.start_time_enabled).bind(c.freeze_time).bind(c.end_time).bind(c.unfreeze_time)
        .bind(sqlx::types::Json(c.removed_intervals)).bind(c.penalty_time).bind(c.scoring_mode).bind(c.public).bind(c.submission_enabled.unwrap_or(true)).bind(Uuid::now_v7()).fetch_one(db).await?;
    Ok((StatusCode::CREATED, Json(r)))
}
#[utoipa::path(get, path="/api/contests/{id}", tag="contest", params(("id" = Uuid, Path)), responses((status=200, description="Success", body=ContestDto))) ]
async fn get_one(
    State(db): State<PgPool>,
    Extension(auth): Extension<AuthContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, Error> {
    let r=sqlx::query_scalar("SELECT to_jsonb(c)-'tenant_id'-'history_source_contest_id' FROM contests c WHERE c.id=$1 AND ($2 OR (c.browsing_open AND (c.public OR EXISTS(SELECT 1 FROM teams WHERE contest_id=c.id AND user_id=$3))))")
        .bind(id).bind(auth.has(Role::Jury)||auth.has(Role::Admin)).bind(auth.user_id).fetch_one(&db).await?;
    Ok(Json(r))
}
#[utoipa::path(put, path="/api/contests/{id}", tag="contest", request_body=ContestConfig, params(("id" = Uuid, Path)), responses((status=200, description="Success", body=ContestDto))) ]
async fn edit(
    State(db): State<PgPool>,
    Extension(auth): Extension<AuthContext>,
    Path(id): Path<Uuid>,
    Json(c): Json<ContestConfig>,
) -> Result<Json<Value>, Error> {
    require(&auth, &[Role::Jury, Role::Admin])?;
    c.validate()?;
    let r=sqlx::query_scalar("WITH changed AS (UPDATE contests SET external_id=$2,name=$3,start_time=$4,start_time_enabled=$5,freeze_time=$6,end_time=$7,unfreeze_time=$8,removed_intervals=$9,penalty_time=$10,scoring_mode=$11,public=$12,submission_enabled=COALESCE($13,submission_enabled) WHERE id=$1 AND lifecycle<>'finalized' RETURNING *), event AS (INSERT INTO events(id,contest_id,entity_type,entity_id,op,payload) SELECT $14,id,'contests',id,'update',to_jsonb(changed)-'tenant_id'-'history_source_contest_id' FROM changed) SELECT to_jsonb(changed)-'tenant_id'-'history_source_contest_id' FROM changed")
        .bind(id).bind(c.external_id).bind(c.name).bind(c.start_time).bind(c.start_time_enabled).bind(c.freeze_time).bind(c.end_time).bind(c.unfreeze_time)
        .bind(sqlx::types::Json(c.removed_intervals)).bind(c.penalty_time).bind(c.scoring_mode).bind(c.public).bind(c.submission_enabled).bind(Uuid::now_v7()).fetch_one(&db).await?;
    Ok(Json(r))
}
#[derive(Deserialize, utoipa::ToSchema)]
struct Change {
    action: Action,
}
#[utoipa::path(post, path="/api/contests/{id}/lifecycle", tag="contest", request_body=Change, params(("id" = Uuid, Path)), responses((status=200, description="Success", body=ContestDto))) ]
async fn advance(
    State(db): State<PgPool>,
    Extension(auth): Extension<AuthContext>,
    Path(id): Path<Uuid>,
    Json(req): Json<Change>,
) -> Result<Json<Value>, Error> {
    require(&auth, &[Role::Jury, Role::Admin])?;
    let mut tx = db.begin().await?;
    let (old, running, started): (String, bool, bool) = sqlx::query_as(
        "SELECT lifecycle, contest_accepts_submissions(c, now()),
                COALESCE(start_time <= now() AND contest_accepts_submissions(c, start_time), false)
         FROM contests c WHERE id=$1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(NOT_FOUND)?;
    let next = match (old.as_str(), req.action) {
        ("active", Action::Freeze) if running => Some("frozen"),
        ("active", Action::End) if started => Some("ended"),
        _ => transition(&old, req.action),
    }
    .ok_or(CONFLICT)?;
    let r=sqlx::query_scalar("WITH changed AS (UPDATE contests SET lifecycle=$3,deactivated_at=CASE WHEN $3='inactive' THEN now() WHEN $3='active' THEN NULL ELSE deactivated_at END,start_time=CASE WHEN $3='started' THEN COALESCE(start_time,now()) ELSE start_time END,start_time_enabled=CASE WHEN $3='started' THEN true ELSE start_time_enabled END,freeze_time=CASE WHEN $3='frozen' THEN now() ELSE freeze_time END,end_time=CASE WHEN $3='ended' AND $2='active' THEN least(end_time,now()) WHEN $3='ended' THEN now() ELSE end_time END,unfreeze_time=CASE WHEN $3='unfrozen' THEN now() ELSE unfreeze_time END,started_at=CASE WHEN $3='started' THEN COALESCE(start_time,now()) WHEN $2='active' AND $3 IN ('frozen','ended') THEN start_time ELSE started_at END,frozen_at=CASE WHEN $3='frozen' THEN now() ELSE frozen_at END,ended_at=CASE WHEN $3='ended' AND $2='active' THEN least(end_time,now()) WHEN $3='ended' THEN now() ELSE ended_at END,thawed_at=CASE WHEN $3='unfrozen' AND frozen_at IS NOT NULL THEN now() ELSE thawed_at END,finalized_at=CASE WHEN $3='finalized' AND ended_at IS NOT NULL THEN now() ELSE finalized_at END WHERE id=$1 AND lifecycle=$2 RETURNING *), event AS (INSERT INTO events(id,contest_id,entity_type,entity_id,op,payload) SELECT $4,id,'contests',id,'update',to_jsonb(changed)-'tenant_id'-'history_source_contest_id' FROM changed) SELECT to_jsonb(changed)-'tenant_id'-'history_source_contest_id' FROM changed")
        .bind(id).bind(old).bind(next).bind(Uuid::now_v7()).fetch_optional(&mut *tx).await?.ok_or(CONFLICT)?;
    tx.commit().await?;
    Ok(Json(r))
}
pub(crate) async fn team_for(db: &PgPool, contest: Uuid, user: Uuid) -> Result<Uuid, Error> {
    Ok(sqlx::query_scalar(
        "SELECT t.id FROM teams t JOIN contests c ON c.id=t.contest_id AND c.browsing_open WHERE t.contest_id=$1 AND t.user_id=$2 ORDER BY t.id LIMIT 1",
    )
    .bind(contest)
    .bind(user)
    .fetch_optional(db)
    .await?
    .ok_or(Error(StatusCode::FORBIDDEN, "team_not_in_contest"))?)
}
pub(crate) fn routes() -> Router<PgPool> {
    Router::new()
        .route("/api/contests", get(list).post(create))
        .route("/api/contests/contest.yaml", post(import_yaml))
        .route("/api/contests/{id}/contest.yaml", get(export_yaml))
        .route("/api/contests/{id}/accounts.tsv", post(import_accounts))
        .route("/api/contests/{id}", get(get_one).put(edit))
        .route("/api/contests/{id}/lifecycle", post(advance))
        .route("/api/contests/{id}/languages", get(languages))
        .route(
            "/api/contests/{id}/affiliations",
            get(affiliations).put(put_affiliation),
        )
        .route(
            "/api/contests/{id}/categories",
            get(categories).put(put_category),
        )
        .route("/api/contests/{id}/teams", get(teams).put(put_team))
        .route(
            "/api/contests/{id}/problems",
            get(problems).put(put_problem),
        )
        .route(
            "/api/contests/{id}/groups.tsv",
            get(export_categories).post(import_categories),
        )
        .route(
            "/api/contests/{id}/teams.tsv",
            get(export_teams).post(import_teams),
        )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn roster_tsv_native_headers_and_versioned_team_width() {
        assert_eq!(
            roster_tsv("GrOuPs\t1\nonsite\tOnsite\n", RosterTsv::Groups).unwrap(),
            vec![vec!["onsite", "Onsite"]]
        );
        let legacy = "teams\t1\nteam1\t42\tonsite\tOne\tExample University\tEU\tUSA\n";
        let teams = roster_tsv(legacy, RosterTsv::Teams).unwrap();
        assert_eq!(teams[0][1], "42");
        assert_eq!(
            roster_organization_id(&teams[0][4], &teams[0][7]).as_deref(),
            Some("name:Example University")
        );
        let v2 = "File_Version\t2\nteam1\t42\tonsite\tOne\tExample University\tEU\tUSA\tINST-42\n";
        let teams = roster_tsv(v2, RosterTsv::Teams).unwrap();
        assert_eq!(
            roster_organization_id(&teams[0][4], &teams[0][7]).as_deref(),
            Some("42")
        );
        assert!(roster_tsv(
            &legacy.replacen("teams\t1", "teams\t2", 1),
            RosterTsv::Teams
        )
        .is_err());
    }
    #[test]
    fn lifecycle_disallows_premature_finalize_and_preserves_freeze_branch() {
        assert_eq!(transition("draft", Action::Finalize), None);
        assert_eq!(transition("active", Action::Freeze), None);
        assert_eq!(transition("started", Action::Freeze), Some("frozen"));
        assert_eq!(transition("frozen", Action::End), Some("ended"));
        assert_eq!(transition("ended", Action::Unfreeze), Some("unfrozen"));
    }
}

#[derive(Deserialize, utoipa::ToSchema)]
struct AffiliationInput {
    external_id: String,
    name: String,
    short_name: Option<String>,
}
#[derive(Deserialize, utoipa::ToSchema)]
struct CategoryInput {
    external_id: String,
    name: String,
    color: Option<String>,
    #[serde(default)]
    hidden: bool,
    #[serde(default)]
    unofficial: bool,
}
#[derive(Deserialize, utoipa::ToSchema)]
struct TeamInput {
    external_id: String,
    name: String,
    user_id: Option<Uuid>,
    category_id: Option<Uuid>,
    affiliation_id: Option<Uuid>,
    location: Option<String>,
}
#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct ContestProblemInput {
    pub(crate) problem_id: Uuid,
    pub(crate) short_name: String,
    pub(crate) color: Option<String>,
    #[serde(default = "default_points")]
    pub(crate) points: i32,
    #[serde(default)]
    pub(crate) ordinal: i32,
    pub(crate) lazy_eval_override: Option<bool>,
}
fn default_points() -> i32 {
    1
}
const STAFF: &[Role] = &[Role::Admin, Role::Jury];
#[utoipa::path(put, path="/api/contests/{id}/affiliations", tag="contest", request_body=AffiliationInput, params(("id" = Uuid, Path)), responses((status=200, description="Success"))) ]
async fn put_affiliation(
    State(db): State<PgPool>,
    Extension(auth): Extension<AuthContext>,
    Path(c): Path<Uuid>,
    Json(a): Json<AffiliationInput>,
) -> Result<Json<Value>, Error> {
    require(&auth, STAFF)?;
    let item=sqlx::query_scalar("WITH changed AS (INSERT INTO affiliations(id,contest_id,external_id,name,short_name) SELECT $1,id,$3,$4,$5 FROM contests WHERE id=$2 ON CONFLICT(contest_id,external_id) DO UPDATE SET name=EXCLUDED.name,short_name=EXCLUDED.short_name RETURNING *), event AS (INSERT INTO events(id,contest_id,entity_type,entity_id,op,payload) SELECT $6,contest_id,'organizations',id,'update',to_jsonb(changed)-'tenant_id' FROM changed) SELECT to_jsonb(changed)-'tenant_id' FROM changed")
        .bind(Uuid::now_v7()).bind(c).bind(a.external_id).bind(a.name).bind(a.short_name).bind(Uuid::now_v7()).fetch_one(&db).await?;
    Ok(Json(item))
}
#[utoipa::path(put, path="/api/contests/{id}/categories", tag="contest", request_body=CategoryInput, params(("id" = Uuid, Path)), responses((status=200, description="Success"))) ]
async fn put_category(
    State(db): State<PgPool>,
    Extension(auth): Extension<AuthContext>,
    Path(c): Path<Uuid>,
    Json(a): Json<CategoryInput>,
) -> Result<Json<Value>, Error> {
    require(&auth, STAFF)?;
    let item=sqlx::query_scalar("WITH changed AS (INSERT INTO team_categories(id,contest_id,external_id,name,color,hidden,unofficial) SELECT $1,id,$3,$4,$5,$6,$7 FROM contests WHERE id=$2 ON CONFLICT(contest_id,external_id) DO UPDATE SET name=EXCLUDED.name,color=EXCLUDED.color,hidden=EXCLUDED.hidden,unofficial=EXCLUDED.unofficial RETURNING *), event AS (INSERT INTO events(id,contest_id,entity_type,entity_id,op,payload) SELECT $8,contest_id,'groups',id,'update',to_jsonb(changed)-'tenant_id' FROM changed) SELECT to_jsonb(changed)-'tenant_id' FROM changed")
        .bind(Uuid::now_v7()).bind(c).bind(a.external_id).bind(a.name).bind(a.color).bind(a.hidden).bind(a.unofficial).bind(Uuid::now_v7()).fetch_one(&db).await?;
    Ok(Json(item))
}
#[utoipa::path(put, path="/api/contests/{id}/teams", tag="contest", request_body=TeamInput, params(("id" = Uuid, Path)), responses((status=200, description="Success"))) ]
async fn put_team(
    State(db): State<PgPool>,
    Extension(auth): Extension<AuthContext>,
    Path(c): Path<Uuid>,
    Json(a): Json<TeamInput>,
) -> Result<Json<Value>, Error> {
    require(&auth, STAFF)?;
    let item=sqlx::query_scalar("WITH changed AS (INSERT INTO teams(id,contest_id,external_id,name,user_id,category_id,affiliation_id,location) SELECT $1,id,$3,$4,$5,$6,$7,$8 FROM contests WHERE id=$2 AND ($6::uuid IS NULL OR EXISTS(SELECT 1 FROM team_categories WHERE id=$6 AND contest_id=$2)) AND ($7::uuid IS NULL OR EXISTS(SELECT 1 FROM affiliations WHERE id=$7 AND contest_id=$2)) ON CONFLICT(contest_id,external_id) DO UPDATE SET name=EXCLUDED.name,user_id=EXCLUDED.user_id,category_id=EXCLUDED.category_id,affiliation_id=EXCLUDED.affiliation_id,location=EXCLUDED.location RETURNING *), event AS (INSERT INTO events(id,contest_id,entity_type,entity_id,op,payload) SELECT $9,contest_id,'teams',id,'update',to_jsonb(changed)-'tenant_id'-'user_id' FROM changed) SELECT to_jsonb(changed)-'tenant_id' FROM changed")
        .bind(Uuid::now_v7()).bind(c).bind(a.external_id).bind(a.name).bind(a.user_id).bind(a.category_id).bind(a.affiliation_id).bind(a.location).bind(Uuid::now_v7()).fetch_optional(&db).await?.ok_or(BAD)?;
    Ok(Json(item))
}
#[utoipa::path(put, path="/api/contests/{id}/problems", tag="contest", request_body=ContestProblemInput, params(("id" = Uuid, Path)), responses((status=200, description="Success"))) ]
async fn put_problem(
    State(db): State<PgPool>,
    Extension(auth): Extension<AuthContext>,
    Path(c): Path<Uuid>,
    Json(a): Json<ContestProblemInput>,
) -> Result<Json<Value>, Error> {
    require(&auth, STAFF)?;
    Ok(Json(persist_problem_link(&db, c, a).await?))
}

pub(crate) async fn persist_problem_link<'e>(
    db: impl sqlx::PgExecutor<'e>,
    c: Uuid,
    a: ContestProblemInput,
) -> Result<Value, Error> {
    if a.points < 0 || a.short_name.is_empty() {
        return Err(BAD);
    }
    let item=sqlx::query_scalar("WITH changed AS (INSERT INTO contest_problems(contest_id,problem_id,short_name,color,points,ordinal,lazy_eval_override) SELECT id,$2,$3,$4,$5,$6,$7 FROM contests WHERE id=$1 AND EXISTS(SELECT 1 FROM problems WHERE id=$2) ON CONFLICT(contest_id,problem_id) DO UPDATE SET short_name=EXCLUDED.short_name,color=EXCLUDED.color,points=EXCLUDED.points,ordinal=EXCLUDED.ordinal,lazy_eval_override=EXCLUDED.lazy_eval_override RETURNING *), event AS (INSERT INTO events(id,contest_id,entity_type,entity_id,op,payload) SELECT $8,contest_id,'problems',problem_id,'update',to_jsonb(changed)-'tenant_id' FROM changed) SELECT to_jsonb(changed)-'tenant_id' FROM changed")
        .bind(c).bind(a.problem_id).bind(a.short_name).bind(a.color).bind(a.points).bind(a.ordinal).bind(a.lazy_eval_override).bind(Uuid::now_v7()).fetch_one(db).await?;
    Ok(item)
}
#[derive(Serialize, sqlx::FromRow, utoipa::ToSchema)]
struct AffiliationRow {
    id: Uuid,
    contest_id: Uuid,
    external_id: String,
    name: String,
    short_name: Option<String>,
    country: Option<String>,
}
#[derive(Serialize, sqlx::FromRow, utoipa::ToSchema)]
struct CategoryRow {
    id: Uuid,
    contest_id: Uuid,
    external_id: String,
    name: String,
    color: Option<String>,
    hidden: bool,
    unofficial: bool,
}
#[derive(Serialize, sqlx::FromRow, utoipa::ToSchema)]
struct TeamRow {
    id: Uuid,
    contest_id: Uuid,
    user_id: Option<Uuid>,
    category_id: Option<Uuid>,
    affiliation_id: Option<Uuid>,
    external_id: String,
    source_id: Option<String>,
    name: String,
    location: Option<String>,
}
macro_rules! list_resource {
    ($handler:ident, $path:literal, $row:ident, $sql:literal) => {
        #[utoipa::path(get, path=$path, tag="contest", params(("id"=Uuid,Path)), responses((status=200, body=[$row])))]
        async fn $handler(
            State(db): State<PgPool>,
            Extension(auth): Extension<AuthContext>,
            Path(c): Path<Uuid>,
        ) -> Result<Json<Vec<$row>>, Error> {
            require(&auth, STAFF)?;
            Ok(Json(sqlx::query_as($sql).bind(c).fetch_all(&db).await?))
        }
    };
}
list_resource!(
    affiliations, "/api/contests/{id}/affiliations", AffiliationRow,
    "SELECT id,contest_id,external_id,name,short_name,country FROM affiliations WHERE contest_id=$1 ORDER BY name,id"
);
list_resource!(
    categories, "/api/contests/{id}/categories", CategoryRow,
    "SELECT id,contest_id,external_id,name,color,hidden,unofficial FROM team_categories WHERE contest_id=$1 ORDER BY name,id"
);
list_resource!(
    teams, "/api/contests/{id}/teams", TeamRow,
    "SELECT id,contest_id,user_id,category_id,affiliation_id,external_id,source_id,name,location FROM teams WHERE contest_id=$1 ORDER BY name,id"
);

async fn catalog_id(
    db: &PgPool,
    auth: &AuthContext,
    key: &str,
    problem: Option<Uuid>,
    public_only: bool,
) -> Result<Uuid, sqlx::Error> {
    let elevated = !public_only
        && (auth.has(Role::Admin) || auth.has(Role::Jury) || auth.has(Role::ApiReader));
    let member = (!public_only).then_some(auth.user_id).flatten();
    sqlx::query_scalar(
        "SELECT c.id FROM contests c
         WHERE (c.id::text=$1 OR ($4::uuid IS NULL AND c.external_id=$1))
           AND ($2 OR (c.browsing_open AND c.start_time_enabled AND c.start_time<=now()
                AND (c.public OR EXISTS(SELECT FROM teams WHERE contest_id=c.id AND user_id=$3))))
           AND ($4::uuid IS NULL OR EXISTS(
                SELECT FROM contest_problems WHERE contest_id=c.id AND problem_id=$4))
         ORDER BY (c.id::text=$1) DESC LIMIT 1",
    )
    .bind(key)
    .bind(elevated)
    .bind(member)
    .bind(problem)
    .fetch_one(db)
    .await
}

async fn catalog_contest(db: &PgPool, auth: &AuthContext, key: &str) -> Result<Uuid, Error> {
    Ok(catalog_id(db, auth, key, None, false).await?)
}

/// Permission to consume contestant-facing materials of this assigned problem.
pub async fn authorize_problem_materials(
    db: &PgPool,
    auth: &AuthContext,
    contest: Uuid,
    problem: Uuid,
    public_only: bool,
) -> Result<(), sqlx::Error> {
    catalog_id(db, auth, &contest.to_string(), Some(problem), public_only).await?;
    Ok(())
}
#[derive(Serialize, sqlx::FromRow, utoipa::ToSchema)]
struct ContestProblem {
    id: Uuid,
    label: String,
    name: String,
    contest_id: Uuid,
    problem_id: Uuid,
    short_name: String,
    color: Option<String>,
    points: i32,
    ordinal: i32,
    lazy_eval_override: Option<bool>,
}

#[utoipa::path(get,path="/api/contests/{id}/problems",tag="contest",params(("id"=String,Path),CatalogScope),responses((status=200,description="Contest problem catalog",body=[ContestProblem])))]
async fn problems(
    State(db): State<PgPool>,
    Extension(auth): Extension<AuthContext>,
    Path(key): Path<String>,
    Query(scope): Query<CatalogScope>,
) -> Result<Json<Vec<ContestProblem>>, Error> {
    let contest = catalog_id(
        &db,
        &auth,
        &key,
        None,
        scope.public_only.unwrap_or_default(),
    )
    .await?;
    let problems = sqlx::query_as(
        "SELECT p.id,cp.short_name AS label,p.name,cp.contest_id,cp.problem_id,
                cp.short_name,cp.color,cp.points,cp.ordinal,cp.lazy_eval_override
         FROM contest_problems cp JOIN problems p ON p.id=cp.problem_id
         WHERE cp.contest_id=$1 ORDER BY cp.ordinal,cp.short_name",
    )
    .bind(contest)
    .fetch_all(&db)
    .await?;
    Ok(Json(problems))
}
#[utoipa::path(get,path="/api/contests/{id}/languages",tag="contest",params(("id"=String,Path)),responses((status=200,description="Contest languages",body=[Value])))]
async fn languages(
    State(db): State<PgPool>,
    Extension(auth): Extension<AuthContext>,
    Path(key): Path<String>,
) -> Result<Json<Vec<Value>>, Error> {
    catalog_contest(&db, &auth, &key).await?;
    Ok(Json(sqlx::query_scalar("SELECT jsonb_build_object('id',id,'name',name,'extensions',extensions,'entry_point_required',entry_point_required) FROM languages WHERE allow_submit AND cardinality(extensions)>0 ORDER BY name,id").fetch_all(&db).await?))
}

const TSV: Error = Error(StatusCode::BAD_REQUEST, "invalid_tsv");
#[derive(Clone, Copy)]
pub(crate) enum RosterTsv {
    Groups,
    Teams,
}

/// Both the native jury export and the ICPC package headers describe the same roster fields.
pub(crate) fn roster_tsv(
    text: &str,
    kind: RosterTsv,
) -> Result<Vec<Vec<std::borrow::Cow<'_, str>>>, Error> {
    let mut lines = text.trim_start_matches('\u{feff}').lines();
    let (header, version) = lines
        .next()
        .and_then(|line| line.trim_end().split_once('\t'))
        .ok_or(TSV)?;
    let (resource, width, optional_last) = match (kind, version) {
        (RosterTsv::Groups, "1") => ("groups", 2, false),
        (RosterTsv::Teams, "1") => ("teams", 8, true),
        (RosterTsv::Teams, "2") => ("teams", 8, false),
        _ => return Err(TSV),
    };
    if !header.eq_ignore_ascii_case("File_Version") && !header.eq_ignore_ascii_case(resource) {
        return Err(TSV);
    }
    let mut ids = std::collections::HashSet::new();
    lines
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let mut row = line
                .split('\t')
                .map(identity::tsv::unescape_field)
                .collect::<Vec<_>>();
            if optional_last && row.len() == width - 1 {
                row.push("".into());
            }
            if row.len() != width || row[0].is_empty() {
                return Err(TSV);
            }
            if matches!(kind, RosterTsv::Teams) && row[0] == "null" {
                if let Some(id) = identity::tsv::normalize_digits(&row[1]) {
                    row[0] = id.to_owned().into();
                }
            }
            if !ids.insert(row[0].clone()) {
                return Err(TSV);
            }
            Ok(row)
        })
        .collect()
}

pub(crate) fn roster_organization_id(name: &str, external_id: &str) -> Option<String> {
    let external_id = external_id
        .strip_prefix("INST-U-")
        .or_else(|| external_id.strip_prefix("INST-"))
        .unwrap_or(external_id);
    if !external_id.is_empty() {
        Some(external_id.to_owned())
    } else {
        (!name.is_empty()).then(|| format!("name:{name}"))
    }
}

#[utoipa::path(post, path="/api/contests/{id}/groups.tsv", tag="contest", request_body(content=String, content_type="text/plain"), params(("id" = Uuid, Path)), responses((status=200, description="Success"))) ]
async fn import_categories(
    State(db): State<PgPool>,
    Extension(auth): Extension<AuthContext>,
    Path(c): Path<Uuid>,
    body: String,
) -> Result<Json<Value>, Error> {
    require(&auth, STAFF)?;
    let rows=roster_tsv(&body,RosterTsv::Groups)?.into_iter().map(|r|serde_json::json!({"id":Uuid::now_v7(),"event_id":Uuid::now_v7(),"ext":r[0],"name":r[1]})).collect::<Vec<_>>();
    let n:i64=sqlx::query_scalar("WITH src AS (SELECT * FROM jsonb_to_recordset($2) AS x(id uuid,event_id uuid,ext text,name text)), changed AS (INSERT INTO team_categories(id,contest_id,external_id,name) SELECT id,$1,ext,name FROM src ON CONFLICT(contest_id,external_id) DO UPDATE SET name=EXCLUDED.name RETURNING *), event AS (INSERT INTO events(id,contest_id,entity_type,entity_id,op,payload) SELECT src.event_id,$1,'groups',changed.id,'update',to_jsonb(changed)-'tenant_id' FROM changed JOIN src ON src.ext=changed.external_id) SELECT count(*) FROM changed")
        .bind(c).bind(serde_json::json!(rows)).fetch_one(&db).await?;
    Ok(Json(serde_json::json!({"imported":n})))
}
#[utoipa::path(post, path="/api/contests/{id}/teams.tsv", tag="contest", request_body(content=String, content_type="text/plain"), params(("id" = Uuid, Path)), responses((status=200, description="Success"))) ]
async fn import_teams(
    State(db): State<PgPool>,
    Extension(auth): Extension<AuthContext>,
    Path(c): Path<Uuid>,
    body: String,
) -> Result<Json<Value>, Error> {
    require(&auth, STAFF)?;
    let rows=roster_tsv(&body,RosterTsv::Teams)?.into_iter().map(|r|{
        let organization = roster_organization_id(&r[4], &r[7]);
        serde_json::json!({"id":Uuid::now_v7(),"event_id":Uuid::now_v7(),"aff_id":Uuid::now_v7(),"aff_event":Uuid::now_v7(),"ext":r[0],"source_id":r[1],"category":r[2],"name":r[3],"organization":organization,"organization_name":r[4],"short_name":r[5],"country":r[6]})
    }).collect::<Vec<_>>();
    let n:Option<i64>=sqlx::query_scalar("WITH src AS (SELECT * FROM jsonb_to_recordset($2) AS x(id uuid,event_id uuid,aff_id uuid,aff_event uuid,ext text,source_id text,category text,name text,organization text,organization_name text,short_name text,country text)), ok AS (SELECT EXISTS(SELECT 1 FROM contests WHERE id=$1) AND NOT EXISTS(SELECT 1 FROM src WHERE src.category<>'' AND NOT EXISTS(SELECT 1 FROM team_categories WHERE contest_id=$1 AND external_id=src.category)) AS allowed), org_src AS (SELECT DISTINCT ON(organization) * FROM src WHERE organization IS NOT NULL AND (SELECT allowed FROM ok) ORDER BY organization,ext), org AS (INSERT INTO affiliations(id,contest_id,external_id,name,short_name,country) SELECT aff_id,$1,organization,organization_name,short_name,NULLIF(country,'') FROM org_src ON CONFLICT(contest_id,external_id) DO UPDATE SET name=EXCLUDED.name,short_name=EXCLUDED.short_name,country=EXCLUDED.country RETURNING *), org_event AS (INSERT INTO events(id,contest_id,entity_type,entity_id,op,payload) SELECT org_src.aff_event,$1,'organizations',org.id,'update',to_jsonb(org)-'tenant_id' FROM org JOIN org_src ON org.external_id=org_src.organization), changed AS (INSERT INTO teams(id,contest_id,external_id,source_id,name,category_id,affiliation_id) SELECT src.id,$1,src.ext,NULLIF(src.source_id,''),src.name,g.id,org.id FROM src LEFT JOIN team_categories g ON g.contest_id=$1 AND g.external_id=src.category LEFT JOIN org ON org.external_id=src.organization WHERE (SELECT allowed FROM ok) ON CONFLICT(contest_id,external_id) DO UPDATE SET name=EXCLUDED.name,source_id=EXCLUDED.source_id,category_id=EXCLUDED.category_id,affiliation_id=EXCLUDED.affiliation_id RETURNING *), event AS (INSERT INTO events(id,contest_id,entity_type,entity_id,op,payload) SELECT src.event_id,$1,'teams',changed.id,'update',to_jsonb(changed)-'tenant_id'-'user_id' FROM changed JOIN src ON src.ext=changed.external_id) SELECT CASE WHEN (SELECT allowed FROM ok) THEN (SELECT count(*) FROM changed) END")
        .bind(c).bind(serde_json::json!(rows)).fetch_one(&db).await?;
    Ok(Json(
        serde_json::json!({"imported":n.ok_or(Error(StatusCode::BAD_REQUEST,"unknown_contest_or_group"))?}),
    ))
}
#[utoipa::path(get, path="/api/contests/{id}/groups.tsv", tag="contest", params(("id" = Uuid, Path)), responses((status=200, description="Success", body=String))) ]
async fn export_categories(
    State(db): State<PgPool>,
    Extension(auth): Extension<AuthContext>,
    Path(c): Path<Uuid>,
) -> Result<impl axum::response::IntoResponse, Error> {
    require(&auth, STAFF)?;
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT external_id,name FROM team_categories WHERE contest_id=$1 ORDER BY external_id",
    )
    .bind(c)
    .fetch_all(&db)
    .await?;
    let out = export_tsv("1", rows.into_iter().map(|(id, name)| vec![id, name]));
    Ok((
        [("content-type", "text/tab-separated-values; charset=utf-8")],
        out,
    ))
}
#[utoipa::path(get, path="/api/contests/{id}/teams.tsv", tag="contest", params(("id" = Uuid, Path)), responses((status=200, description="Success", body=String))) ]
async fn export_teams(
    State(db): State<PgPool>,
    Extension(auth): Extension<AuthContext>,
    Path(c): Path<Uuid>,
) -> Result<impl axum::response::IntoResponse, Error> {
    require(&auth, STAFF)?;
    let rows:Vec<(String,String,String,String,String,String,String,String)>=sqlx::query_as("SELECT t.external_id,COALESCE(t.source_id,''),COALESCE(g.external_id,''),t.name,COALESCE(o.name,''),COALESCE(o.short_name,''),COALESCE(o.country,''),CASE WHEN o.external_id LIKE 'name:%' THEN '' ELSE COALESCE(o.external_id,'') END FROM teams t LEFT JOIN team_categories g ON g.id=t.category_id LEFT JOIN affiliations o ON o.id=t.affiliation_id WHERE t.contest_id=$1 ORDER BY t.external_id").bind(c).fetch_all(&db).await?;
    let out = export_tsv(
        "2",
        rows.into_iter()
            .map(|(a, b, c, d, e, f, g, h)| vec![a, b, c, d, e, f, g, h]),
    );
    Ok((
        [("content-type", "text/tab-separated-values; charset=utf-8")],
        out,
    ))
}
fn export_tsv(version: &str, rows: impl Iterator<Item = Vec<String>>) -> String {
    let mut out = format!("File_Version\t{version}\n");
    for row in rows {
        out.push_str(
            &row.iter()
                .map(|v| identity::tsv::escape_field(v))
                .collect::<Vec<_>>()
                .join("\t"),
        );
        out.push('\n');
    }
    out
}

// The response adds the generated ID and runtime lifecycle to the configuration.
#[allow(dead_code)]
#[derive(utoipa::ToSchema, serde::Serialize)]
struct ContestDto {
    id: Uuid,
    external_id: String,
    name: String,
    lifecycle: String,
    shortname: Option<String>,
    /// Effective team intake capability projected by the catalog.
    allow_submit: Option<bool>,
    /// Stored operator setting; independent of the start and scoring clocks.
    submission_enabled: bool,
    start_time: Option<DateTime<Utc>>,
    start_time_enabled: bool,
    freeze_time: Option<DateTime<Utc>>,
    end_time: Option<DateTime<Utc>>,
    unfreeze_time: Option<DateTime<Utc>>,
    penalty_time: i32,
    scoring_mode: String,
    public: bool,
    removed_intervals: Vec<Interval>,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct CcsContestConfig {
    id: String,
    name: String,
    start_time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    duration: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    scoreboard_freeze_duration: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    scoreboard_thaw_time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    scoreboard_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    public: Option<bool>,
    #[serde(default = "penalty")]
    penalty_time: i32,
    #[serde(rename = "x-domjudge", skip_serializing_if = "Option::is_none")]
    local: Option<YamlContestExtensions>,
}

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct YamlContestExtensions {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) pending_start_time: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) submission_enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) end_time: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) freeze_time: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) removed_intervals: Vec<Interval>,
}

impl YamlContestExtensions {
    fn is_empty(&self) -> bool {
        self.pending_start_time.is_none()
            && self.submission_enabled.is_none()
            && self.end_time.is_none()
            && self.freeze_time.is_none()
            && self.removed_intervals.is_empty()
    }
}

pub(crate) fn duration(value: &str) -> Option<chrono::Duration> {
    let mut fields = value.split(':');
    let hours = fields.next()?.parse::<u32>().ok()?;
    let minutes = fields.next()?.parse::<u32>().ok()?;
    let tail = fields.next()?;
    if fields.next().is_some() {
        return None;
    }
    let (seconds, fraction) = tail.split_once('.').unwrap_or((tail, ""));
    let seconds = seconds.parse::<u32>().ok()?;
    if minutes > 59 || seconds > 59 || fraction.len() > 9 {
        return None;
    }
    let nanos = if fraction.is_empty() {
        0
    } else {
        fraction.parse::<u32>().ok()? * 10_u32.pow(9 - fraction.len() as u32)
    };
    chrono::Duration::new(
        i64::from(hours) * 3600 + i64::from(minutes) * 60 + i64::from(seconds),
        nanos,
    )
}

fn format_duration(value: chrono::Duration) -> String {
    let s = value.num_seconds();
    let mut formatted = format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60);
    if value.subsec_nanos() != 0 {
        formatted.push_str(format!(".{:09}", value.subsec_nanos()).trim_end_matches('0'));
    }
    formatted
}

pub(crate) fn yaml_timestamp(value: &str) -> Result<DateTime<Utc>, Error> {
    let mut normalized = value.replace(" T", "T");
    // CCS timestamps allow a whole-hour UTC offset, such as +01.
    if let [b'+' | b'-', h1, h2] = normalized
        .as_bytes()
        .get(normalized.len().saturating_sub(3)..)
        .unwrap_or_default()
    {
        if h1.is_ascii_digit() && h2.is_ascii_digit() {
            normalized.push_str(":00");
        }
    }
    DateTime::parse_from_rfc3339(&normalized)
        .map(|t| t.with_timezone(&Utc))
        .map_err(|_| BAD)
}

#[utoipa::path(post, path="/api/contests/contest.yaml", tag="contest", request_body(content=String,content_type="application/yaml"), responses((status=201, description="Success",body=ContestDto)))]
async fn import_yaml(
    State(db): State<PgPool>,
    Extension(auth): Extension<AuthContext>,
    input: String,
) -> Result<(StatusCode, Json<Value>), Error> {
    require(&auth, STAFF)?;
    persist_create(&db, parse_contest_yaml(&input, false)?).await
}

pub(crate) async fn import_legacy_yaml(db: &PgPool, input: &str) -> Result<String, Error> {
    let config = parse_contest_yaml(input, true)?;
    let id = config.external_id.clone();
    let _ = persist_create(db, config).await?;
    Ok(id)
}

fn parse_contest_yaml(input: &str, legacy: bool) -> Result<ContestConfig, Error> {
    let parsed: CcsContestConfig = serde_yaml::from_str(input).map_err(|_| BAD)?;
    let local = parsed.local.unwrap_or_default();
    let scheduled = parsed
        .start_time
        .as_deref()
        .map(yaml_timestamp)
        .transpose()?;
    let start = scheduled.or(local.pending_start_time);
    let contest_len = parsed
        .duration
        .as_deref()
        .map(|v| {
            duration(v)
                .filter(|d| *d > chrono::Duration::zero())
                .ok_or(BAD)
        })
        .transpose()?;
    let freeze_len = parsed
        .scoreboard_freeze_duration
        .as_deref()
        .map(|v| {
            duration(v)
                .filter(|d| contest_len.is_none_or(|length| *d <= length))
                .ok_or(BAD)
        })
        .transpose()?;
    let end = match (start, contest_len) {
        (Some(t), Some(d)) => Some(t.checked_add_signed(d).ok_or(BAD)?),
        _ => local.end_time,
    };
    let freeze = match (end, freeze_len) {
        (Some(t), Some(d)) => Some(t.checked_sub_signed(d).ok_or(BAD)?),
        _ => local.freeze_time,
    };
    let scoring_mode = match parsed.scoreboard_type.as_deref() {
        None | Some("pass-fail") => "icpc",
        Some("score") => "ioi",
        Some(_) => return Err(BAD),
    };
    Ok(ContestConfig {
        external_id: parsed.id,
        name: parsed.name,
        start_time: start,
        freeze_time: freeze,
        end_time: end,
        unfreeze_time: parsed
            .scoreboard_thaw_time
            .as_deref()
            .map(yaml_timestamp)
            .transpose()?,
        removed_intervals: local.removed_intervals,
        start_time_enabled: scheduled.is_some(),
        submission_enabled: local.submission_enabled,
        public: parsed.public.unwrap_or(legacy),
        penalty_time: parsed.penalty_time,
        scoring_mode: scoring_mode.into(),
    })
}

fn contest_yaml(c: ContestConfig) -> CcsContestConfig {
    let contest_len = c
        .start_time
        .zip(c.end_time)
        .map(|(start, end)| end - start)
        .filter(|duration| *duration > chrono::Duration::zero());
    let freeze_len = c
        .end_time
        .zip(c.freeze_time)
        .map(|(end, freeze)| end - freeze);
    let local = YamlContestExtensions {
        submission_enabled: c.submission_enabled.filter(|enabled| !enabled),
        pending_start_time: if c.start_time_enabled {
            None
        } else {
            c.start_time
        },
        end_time: if contest_len.is_none() {
            c.end_time
        } else {
            None
        },
        freeze_time: if freeze_len.is_none() {
            c.freeze_time
        } else {
            None
        },
        removed_intervals: c.removed_intervals,
    };
    CcsContestConfig {
        id: c.external_id,
        name: c.name,
        start_time: c
            .start_time
            .filter(|_| c.start_time_enabled)
            .map(|t| t.to_rfc3339()),
        duration: contest_len.map(format_duration),
        scoreboard_freeze_duration: freeze_len.map(format_duration),
        scoreboard_thaw_time: c.unfreeze_time.map(|t| t.to_rfc3339()),
        scoreboard_type: Some(
            if c.scoring_mode == "ioi" {
                "score"
            } else {
                "pass-fail"
            }
            .into(),
        ),
        public: Some(c.public),
        penalty_time: c.penalty_time,
        local: (!local.is_empty()).then_some(local),
    }
}

#[utoipa::path(get, path="/api/contests/{id}/contest.yaml", tag="contest", params(("id"=Uuid,Path)), responses((status=200, description="Contest YAML", body=String, content_type="application/yaml")))]
async fn export_yaml(
    State(db): State<PgPool>,
    Extension(auth): Extension<AuthContext>,
    Path(id): Path<Uuid>,
) -> Result<impl axum::response::IntoResponse, Error> {
    require(&auth, STAFF)?;
    let yaml = serde_yaml::to_string(&contest_file_config(&db, id).await?)
        .map_err(|_| Error(StatusCode::INTERNAL_SERVER_ERROR, "yaml_encode_error"))?;
    Ok(([("content-type", "application/yaml; charset=utf-8")], yaml))
}

/// The standalone YAML and archive configuration serialize these same settings.
pub(crate) async fn contest_file_config(db: &PgPool, id: Uuid) -> Result<CcsContestConfig, Error> {
    let sqlx::types::Json(config) = sqlx::query_scalar::<_, sqlx::types::Json<ContestConfig>>(
        "SELECT to_jsonb(c) FROM contests c WHERE c.id=$1",
    )
    .bind(id)
    .fetch_one(db)
    .await?;
    Ok(contest_yaml(config))
}

#[utoipa::path(post,path="/api/contests/{id}/accounts.tsv",tag="contest",params(("id"=Uuid,Path)),request_body(content=String,content_type="text/plain"),responses((status=201,description="Imported team and staff accounts",body=Vec<identity::NewAccount>)))]
async fn import_accounts(
    State(db): State<PgPool>,
    Extension(auth): Extension<AuthContext>,
    Extension(identity): Extension<identity::Identity>,
    Path(id): Path<Uuid>,
    body: String,
) -> Result<impl axum::response::IntoResponse, Error> {
    let provisioner = identity
        .roster_provisioner(&auth)
        .map_err(|_| Error(StatusCode::FORBIDDEN, "account_import_requires_admin"))?;
    let mut teams = Vec::new();
    let accounts = identity::tsv::parse_accounts(&body)
        .map_err(|_| TSV)?
        .into_iter()
        .map(|row| {
            if let Some(name) = row.team_name {
                let username = &row.account.username;
                teams.push(serde_json::json!({
                    "username": username,
                    "name": name,
                    "numeric_alias": identity::tsv::numeric_alias(username)
                }));
            }
            row.account
        })
        .collect();
    // Apply precedence across assigned teams too. An occupied exact match
    // must not fall through to another team with the same display name.
    let matches: Vec<(String, Uuid, Option<Uuid>)> = sqlx::query_as(
        "WITH candidates AS (
            SELECT a.username,t.id,t.user_id,
                CASE WHEN t.external_id=a.username THEN 1
                     WHEN t.external_id=a.numeric_alias THEN 2
                     ELSE 3 END AS priority
            FROM jsonb_to_recordset($2) AS a(username text,name text,numeric_alias text)
            JOIN teams t ON t.contest_id=$1 AND
                (t.external_id=a.username OR t.external_id=a.numeric_alias OR t.name=a.name)
        ), ranked AS (
            SELECT *, min(priority) OVER (PARTITION BY username) AS best_priority
            FROM candidates
        )
        SELECT username,id,user_id FROM ranked WHERE priority=best_priority",
    )
    .bind(id)
    .bind(serde_json::json!(teams))
    .fetch_all(&db)
    .await?;
    let mut by_username = std::collections::HashMap::new();
    let mut claimed = std::collections::HashSet::new();
    let mut occupied = false;
    for (name, team, assigned) in matches {
        occupied |= assigned.is_some();
        if by_username.insert(name, team).is_some() || !claimed.insert(team) {
            return Err(Error(StatusCode::CONFLICT, "ambiguous_team_account"));
        }
    }
    if occupied || teams.len() != by_username.len() {
        return Err(Error(StatusCode::CONFLICT, "team_account_not_mapped"));
    }
    let prepared = provisioner
        .prepare(accounts)
        .await
        .map_err(account_import_error)?;
    // Keep password hashing outside the transaction; both table owners' writes
    // must commit together or a stale team mapping can leave accounts behind.
    let mut tx = db.begin().await?;
    let out = prepared
        .write(&mut tx)
        .await
        .map_err(account_import_error)?;
    let links: Vec<_> = out
        .iter()
        .filter_map(|a| {
            by_username
                .get(&a.user.username)
                .map(|team| serde_json::json!({"team":team,"user_id":a.user.id}))
        })
        .collect();
    let attached=sqlx::query("UPDATE teams t SET user_id=x.user_id FROM jsonb_to_recordset($2) x(team uuid,user_id uuid) WHERE t.contest_id=$1 AND t.id=x.team AND t.user_id IS NULL").bind(id).bind(serde_json::json!(links)).execute(&mut *tx).await?.rows_affected();
    if attached != links.len() as u64 {
        return Err(Error(StatusCode::CONFLICT, "account_team_mapping_changed"));
    }
    tx.commit().await?;
    Ok((
        StatusCode::CREATED,
        [("cache-control", "no-store")],
        Json(out),
    ))
}

fn account_import_error(err: identity::IdentityError) -> Error {
    match err {
        identity::IdentityError::Conflict => Error(StatusCode::CONFLICT, "account_conflict"),
        identity::IdentityError::Invalid(_) => TSV,
        _ => Error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "identity_provision_failed",
        ),
    }
}
