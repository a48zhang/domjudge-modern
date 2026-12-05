//! Role-scoped CCS projection of the contest clarification owner's records.
use std::collections::{BTreeSet, HashMap};

use axum::{
    extract::{FromRequest, Multipart, Path, RawQuery, Request, State},
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    Extension, Form, Json,
};
use chrono::{DateTime, SecondsFormat, Utc};
use identity::{AuthContext, Role};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::{
    ops::{create_clarification, NewClarification},
    require, Error,
};

pub(super) const PROPERTIES: &[&str] = &[
    "id",
    "from_team_id",
    "to_team_id",
    "reply_to_id",
    "problem_id",
    "text",
    "time",
    "contest_time",
];

const NOT_FOUND: Error = Error(StatusCode::NOT_FOUND, "not_found");

pub(super) struct Scope {
    contest: Uuid,
    staff: bool,
    team: Option<Uuid>,
    pub(super) scored: bool,
    historical: bool,
}

impl Scope {
    async fn for_contest(db: &PgPool, external: &str, auth: &AuthContext) -> Result<Self, Error> {
        let staff = super::standard::staff(auth) || auth.has(Role::Judgehost);
        let user = auth.user_id.filter(|_| auth.has(Role::Team));
        let (contest, team, scored, historical) = sqlx::query_as(
            "SELECT c.id, t.id, c.scoring_mode='ioi', c.history_source_contest_id IS NOT NULL
             FROM contests c
             LEFT JOIN LATERAL (
                 SELECT id FROM teams WHERE contest_id=c.id AND user_id=$3 ORDER BY id LIMIT 1
             ) t ON true
             WHERE c.external_id=$1 AND ($2 OR (c.browsing_open AND (c.public OR t.id IS NOT NULL)))",
        )
        .bind(external)
        .bind(staff)
        .bind(user)
        .fetch_one(db)
        .await?;
        Ok(Self {
            contest,
            staff,
            team,
            scored,
            historical,
        })
    }

    pub(super) async fn capabilities(
        db: &PgPool,
        external: &str,
        auth: &AuthContext,
    ) -> Result<(bool, Option<&'static str>), Error> {
        let scope = Self::for_contest(db, external, auth).await?;
        let capability = if scope.historical {
            None
        } else if auth.has(Role::Admin) || auth.has(Role::ApiWriter) {
            Some("admin_clar")
        } else if scope.team.is_some() {
            Some("team_clar")
        } else {
            None
        };
        Ok((scope.scored, capability))
    }

    fn staff(contest: Uuid) -> Self {
        Self {
            contest,
            staff: true,
            team: None,
            scored: false,
            historical: false,
        }
    }
}

#[derive(Default)]
struct Filter {
    ids: BTreeSet<String>,
    internal_ids: Option<Vec<Uuid>>,
    archive: bool,
    from_team: Option<String>,
    to_team: Option<String>,
    reply_to: Option<String>,
    problem: Option<String>,
    legacy_problem: Option<String>,
}

impl Filter {
    fn parse(raw: Option<&str>) -> Result<Self, Error> {
        // URL query pairs preserve the repeated bracketed IDs accepted by DOMjudge.
        let mut url = reqwest::Url::parse("http://localhost").expect("static query parser URL");
        url.set_query(raw);
        let mut filter = Self::default();
        for (key, value) in url.query_pairs() {
            let slot = match key.as_ref() {
                "ids[]" => {
                    filter.ids.insert(value.into_owned());
                    continue;
                }
                "ids" => {
                    return Err(Error(
                        StatusCode::BAD_REQUEST,
                        "invalid_clarification_id_list",
                    ))
                }
                "from_team_id" => &mut filter.from_team,
                "to_team_id" => &mut filter.to_team,
                "reply_to_id" => &mut filter.reply_to,
                "problem_id" => &mut filter.problem,
                "problem" => &mut filter.legacy_problem,
                _ => continue,
            };
            if slot.replace(value.into_owned()).is_some() {
                return Err(Error(
                    StatusCode::BAD_REQUEST,
                    "duplicate_clarification_filter",
                ));
            }
        }
        Ok(filter)
    }
}

async fn records(db: &PgPool, scope: Scope, filter: Filter) -> Result<Vec<Value>, Error> {
    Ok(projected_records(db, scope, filter)
        .await?
        .into_iter()
        .map(|(_, row)| row)
        .collect())
}

async fn projected_records(
    db: &PgPool,
    scope: Scope,
    filter: Filter,
) -> Result<Vec<(Option<Uuid>, Value)>, Error> {
    let expected = filter.ids.len();
    let ids = filter.ids.into_iter().collect::<Vec<_>>();
    let rows: Vec<(
        Option<Uuid>,
        String,
        Option<Uuid>,
        Option<Uuid>,
        Option<String>,
        Option<Uuid>,
        String,
        DateTime<Utc>,
        Option<DateTime<Utc>>,
        Option<String>,
    )> = sqlx::query_as(
        "WITH visible AS (
            SELECT m.id, m.id::text AS row_key, COALESCE(m.external_id,m.id::text) AS canonical_id, m.problem_id,
                   m.reply_to_id::text AS parent_key, m.body, m.created_at, NULL::text AS contest_time,
                   CASE WHEN NOT m.published AND m.from_team THEN m.team_id END AS sender,
                   CASE WHEN NOT m.published AND NOT m.from_team THEN m.team_id END AS recipient
            FROM clarifications m
            JOIN contests c ON c.id=m.contest_id AND c.history_source_contest_id IS NULL
            WHERE m.contest_id=$1 AND ($2 OR m.published OR m.team_id=$3)
              AND (NOT $11 OR m.published OR (m.team_id IS NOT NULL AND m.from_team IS NOT NULL))
            UNION ALL
            SELECT NULL::uuid, m.external_id, m.external_id, m.problem_id, m.reply_external_id,
                   m.text, m.occurred_at, m.contest_time, m.from_team_id, m.to_team_id
            FROM contest_archive_clarifications m
            JOIN contests c ON c.id=m.contest_id AND c.history_source_contest_id=m.source_contest_id
            WHERE m.contest_id=$1 AND ($2 OR (m.from_team_id IS NULL AND m.to_team_id IS NULL)
                      OR m.from_team_id=$3 OR m.to_team_id=$3)
         ), projected AS (
            SELECT m.id, m.row_key, m.canonical_id, m.sender, m.recipient, p.canonical_id AS reply, m.problem_id, m.body, m.created_at, m.contest_time
            FROM visible m LEFT JOIN visible p ON p.row_key=m.parent_key
         )
         SELECT m.id, m.canonical_id, m.sender, m.recipient, m.reply, m.problem_id, m.body, m.created_at, c.start_time, m.contest_time
         FROM projected m JOIN contests c ON c.id=$1
         WHERE (cardinality($4::text[])=0 OR m.canonical_id=ANY($4))
           AND ($5::text IS NULL OR m.sender::text IS NOT DISTINCT FROM NULLIF($5,''))
           AND ($6::text IS NULL OR m.recipient::text IS NOT DISTINCT FROM NULLIF($6,''))
           AND ($7::text IS NULL OR m.reply IS NOT DISTINCT FROM NULLIF($7,''))
           AND ($8::text IS NULL OR m.problem_id::text IS NOT DISTINCT FROM NULLIF($8,''))
           AND ($9::text IS NULL OR m.problem_id::text=$9)
           AND ($10::uuid[] IS NULL OR m.id=ANY($10))
         ORDER BY m.created_at, m.row_key",
    )
    .bind(scope.contest)
    .bind(scope.staff)
    .bind(scope.team)
    .bind(ids)
    .bind(filter.from_team)
    .bind(filter.to_team)
    .bind(filter.reply_to)
    .bind(filter.problem)
    .bind(filter.legacy_problem)
    .bind(filter.internal_ids)
    .bind(filter.archive)
    .fetch_all(db)
    .await?;
    if expected != 0 && rows.len() != expected {
        return Err(NOT_FOUND);
    }
    Ok(rows.into_iter().map(|(internal_id, id, sender, recipient, reply, problem, text, time, start, contest_time)| {
        let mut record = json!({
            "id": id,
            "text": text,
            "time": time.to_rfc3339_opts(SecondsFormat::Millis, true),
            "contest_time": contest_time.unwrap_or_else(|| super::runs::relative(start.map_or(0, |start| (time - start).num_milliseconds()))),
        });
        for (key, value) in [("from_team_id", sender), ("to_team_id", recipient), ("problem_id", problem)] {
            if let Some(value) = value {
                record[key] = json!(value);
            }
        }
        if let Some(reply) = reply {
            record["reply_to_id"] = json!(reply);
        }
        (internal_id, record)
    }).collect())
}

pub(super) async fn collection(
    State(db): State<PgPool>,
    Extension(auth): Extension<AuthContext>,
    Path(external): Path<String>,
    RawQuery(query): RawQuery,
) -> Result<Json<Vec<Value>>, Error> {
    let scope = Scope::for_contest(&db, &external, &auth).await?;
    Ok(Json(
        records(&db, scope, Filter::parse(query.as_deref())?).await?,
    ))
}

pub(super) async fn object(
    State(db): State<PgPool>,
    Extension(auth): Extension<AuthContext>,
    Path((external, id)): Path<(String, String)>,
) -> Result<Json<Value>, Error> {
    let scope = Scope::for_contest(&db, &external, &auth).await?;
    Ok(Json(
        records(
            &db,
            scope,
            Filter {
                ids: BTreeSet::from([id]),
                ..Filter::default()
            },
        )
        .await?
        .into_iter()
        .next()
        .ok_or(NOT_FOUND)?,
    ))
}

pub(super) async fn staff_records(db: &PgPool, contest: Uuid) -> Result<Vec<Value>, Error> {
    records(db, Scope::staff(contest), Filter::default()).await
}

pub(super) async fn archive_records(db: &PgPool, contest: Uuid) -> Result<Vec<Value>, Error> {
    // No team IDs means broadcast to native CCS consumers. Only an explicitly
    // published record can have that meaning in a portable archive.
    records(
        db,
        Scope::staff(contest),
        Filter {
            archive: true,
            ..Filter::default()
        },
    )
    .await
}

pub(super) async fn staff_event_records(
    db: &PgPool,
    contest: Uuid,
    ids: Vec<Uuid>,
) -> Result<std::collections::HashMap<Uuid, Value>, Error> {
    let rows = projected_records(
        db,
        Scope::staff(contest),
        Filter {
            internal_ids: Some(ids),
            ..Default::default()
        },
    )
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(id, row)| id.map(|id| (id, row)))
        .collect())
}

async fn projected_write(db: &PgPool, scope: Scope, id: Uuid) -> Result<Option<Value>, Error> {
    Ok(records(
        db,
        scope,
        Filter {
            internal_ids: Some(vec![id]),
            ..Default::default()
        },
    )
    .await?
    .pop())
}

#[derive(Deserialize)]
struct Write {
    text: String,
    #[serde(alias = "problemId")]
    problem_id: Option<Uuid>,
    #[serde(alias = "replyToId")]
    reply_to_id: Option<String>,
    #[serde(alias = "fromTeamId")]
    from_team_id: Option<Uuid>,
    #[serde(alias = "toTeamId")]
    to_team_id: Option<Uuid>,
    id: Option<String>,
    time: Option<DateTime<Utc>>,
    contest_time: Option<String>,
}

const BAD_BODY: Error = Error(StatusCode::BAD_REQUEST, "invalid_clarification_body");

async fn parse_write(request: Request, db: &PgPool) -> Result<(Write, bool), Error> {
    let content_type = request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");
    if content_type.starts_with("multipart/form-data") {
        let mut fields = Multipart::from_request(request, db)
            .await
            .map_err(|_| BAD_BODY)?;
        let mut values = Map::new();
        while let Some(field) = fields.next_field().await.map_err(|_| BAD_BODY)? {
            let key = field.name().ok_or(BAD_BODY)?.to_owned();
            let value = field.text().await.map_err(|_| BAD_BODY)?;
            if empty_optional_form_field(&key, &value) {
                continue;
            }
            if values.insert(key, Value::String(value)).is_some() {
                return Err(BAD_BODY);
            }
        }
        return Ok((
            serde_json::from_value(Value::Object(values)).map_err(|_| BAD_BODY)?,
            true,
        ));
    }
    if content_type.starts_with("application/x-www-form-urlencoded") {
        let values = Form::<HashMap<String, String>>::from_request(request, db)
            .await
            .map_err(|_| BAD_BODY)?
            .0
            .into_iter()
            .filter(|(key, value)| !empty_optional_form_field(key, value))
            .map(|(key, value)| (key, Value::String(value)))
            .collect();
        return Ok((
            serde_json::from_value(Value::Object(values)).map_err(|_| BAD_BODY)?,
            true,
        ));
    }
    Ok((
        Json::<Write>::from_request(request, db)
            .await
            .map_err(|_| BAD_BODY)?
            .0,
        false,
    ))
}

fn empty_optional_form_field(key: &str, value: &str) -> bool {
    key != "text" && value.is_empty()
}

pub(super) async fn post(
    State(db): State<PgPool>,
    Extension(auth): Extension<AuthContext>,
    Path(external): Path<String>,
    request: Request,
) -> Result<Response, Error> {
    write(db, auth, external, None, request).await
}

pub(super) async fn put(
    State(db): State<PgPool>,
    Extension(auth): Extension<AuthContext>,
    Path((external, id)): Path<(String, String)>,
    request: Request,
) -> Result<Response, Error> {
    write(db, auth, external, Some(id), request).await
}

async fn write(
    db: PgPool,
    auth: AuthContext,
    external: String,
    path_id: Option<String>,
    request: Request,
) -> Result<Response, Error> {
    let user = require(&auth, &[Role::Team, Role::Admin, Role::ApiWriter])?;
    let staff = auth.has(Role::Admin) || auth.has(Role::ApiWriter);
    if path_id.is_some() && !staff {
        return Err(Error(
            StatusCode::FORBIDDEN,
            "clarification_id_writer_required",
        ));
    }
    let (input, native) = parse_write(request, &db).await?;
    let invalid = |code| Error(StatusCode::BAD_REQUEST, code);
    if input.contest_time.is_some() {
        return Err(invalid("clarification_contest_time_is_derived"));
    }
    match (&path_id, &input.id) {
        (None, Some(_)) => return Err(invalid("clarification_post_cannot_set_id")),
        (Some(route), Some(body)) if route != body => {
            return Err(invalid("clarification_id_mismatch"))
        }
        (Some(_), None) if !native => return Err(invalid("clarification_put_requires_id")),
        _ => {}
    }
    let (contest, team, from_team, published) = if staff {
        if input.from_team_id.is_some() && input.to_team_id.is_some() {
            return Err(invalid("clarification_cannot_connect_teams"));
        }
        if !native && input.time.is_none() {
            return Err(invalid("clarification_writer_requires_time"));
        }
        let contest = super::standard::resolve(&db, &external, true).await?;
        let team = input.from_team_id.or(input.to_team_id);
        (contest, team, input.from_team_id.is_some(), team.is_none())
    } else {
        if input.to_team_id.is_some() || input.time.is_some() {
            return Err(invalid("clarification_team_cannot_set_recipient_or_time"));
        }
        let scope = Scope::for_contest(&db, &external, &auth).await?;
        let team = scope
            .team
            .ok_or(Error(StatusCode::FORBIDDEN, "team_not_in_contest"))?;
        if input.from_team_id.is_some_and(|sender| sender != team) {
            return Err(invalid("clarification_wrong_sender"));
        }
        (scope.contest, Some(team), true, false)
    };
    let (id, _) = create_clarification(
        &db,
        contest,
        NewClarification {
            user,
            staff,
            team,
            body: input.text,
            problem: input.problem_id,
            parent: input.reply_to_id,
            published,
            from_team,
            external_id: path_id,
            time: input.time,
            canonical: true,
        },
    )
    .await?;
    let scope = Scope {
        contest,
        staff,
        team,
        scored: false,
        historical: false,
    };
    let record = projected_write(&db, scope, id).await?.ok_or(NOT_FOUND)?;
    let mut url = reqwest::Url::parse("http://localhost").expect("static resource URL base");
    url.path_segments_mut()
        .expect("HTTP URL allows path segments")
        .clear()
        .extend([
            "api",
            "ccs",
            "contests",
            &external,
            "clarifications",
            record["id"].as_str().ok_or(NOT_FOUND)?,
        ]);
    let location = HeaderValue::from_str(url.path()).map_err(|_| BAD_BODY)?;
    let status = if native {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((status, [(header::LOCATION, location)], Json(record)).into_response())
}
