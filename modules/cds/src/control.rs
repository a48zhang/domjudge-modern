use crate::{
    api::{admin, credential},
    digest, Cds, Error,
};
use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::sse::{Event, KeepAlive, Sse},
    routing::{get, post, put},
    Json, Router,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use chrono::{DateTime, Utc};
use rand::{rngs::OsRng, RngCore};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{convert::Infallible, time::Duration};
use uuid::Uuid;

pub(crate) fn routes() -> Router<Cds> {
    Router::new()
        .route(
            "/api/cds/contests/{contest}/media",
            get(media).post(create_media),
        )
        .route("/api/cds/contests/{contest}/awards", put(upsert_award))
        .route(
            "/api/cds/contests/{contest}/awards/derive",
            post(derive_awards),
        )
        .route(
            "/api/cds/contests/{contest}/commentary",
            post(create_commentary),
        )
        .route(
            "/api/cds/contests/{contest}/presentations",
            get(clients).post(register_client),
        )
        .route(
            "/api/cds/contests/{contest}/presentations/{id}/commands",
            post(command).get(command_stream),
        )
        .route(
            "/api/cds/contests/{contest}/presentations/{id}/ack",
            put(ack),
        )
}

#[derive(Deserialize)]
struct MediaInput {
    kind: String,
    owner_ref: Option<String>,
    name: String,
    url: String,
    public: bool,
}

async fn create_media(
    State(cds): State<Cds>,
    Path(contest): Path<String>,
    headers: HeaderMap,
    Json(input): Json<MediaInput>,
) -> Result<(StatusCode, Json<Value>), Error> {
    admin(&cds, &headers)?;
    if !matches!(
        input.kind.as_str(),
        "team_photo"
            | "organization_logo"
            | "banner"
            | "camera_stream"
            | "desktop_stream"
            | "reaction_video"
    ) {
        return Err(Error::Bad("invalid_media_kind"));
    }
    let url: reqwest::Url = input
        .url
        .parse()
        .map_err(|_| Error::Bad("invalid_media_url"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(Error::Bad("invalid_media_url"));
    }
    if input.public && matches!(input.kind.as_str(), "camera_stream" | "desktop_stream") {
        return Err(Error::Bad("private_stream_required"));
    }
    // Append an ordinary team notification in each surface where this team is
    // already published. Media URLs are projected per-reader, never in payloads.
    let row = sqlx::query_scalar::<_, Value>("WITH created AS (
       INSERT INTO media_assets (id,contest_id,kind,owner_ref,name,url,public)
       VALUES ($1,$2,$3,$4,$5,$6,$7)
       RETURNING id,contest_id,kind,owner_ref,name,url,public
    ), team_rows AS (
       SELECT e.contest_id,e.surface,e.external_id,e.body-'webcam'-'desktop' AS body,c.public AS published
       FROM created c JOIN cds_entities e ON e.contest_id=c.contest_id
         AND e.kind='teams' AND e.external_id=c.owner_ref
         AND e.surface IN ('public','restricted')
       WHERE c.kind IN ('camera_stream','desktop_stream')
    ), advanced AS (
       INSERT INTO cds_positions (contest_id,surface,version)
       SELECT contest_id,surface,1 FROM team_rows ORDER BY contest_id,surface
       ON CONFLICT (contest_id,surface) DO UPDATE SET version=cds_positions.version+1
       RETURNING contest_id,surface,version
    ), notices AS (
       INSERT INTO cds_events (id,contest_id,surface,position,payload)
       SELECT CASE WHEN r.surface='public' THEN $8::uuid ELSE $9::uuid END,
          r.contest_id,r.surface,a.version,
          jsonb_build_object('type','teams','id',r.external_id,'data',r.body)
          || CASE WHEN r.published THEN '{}'::jsonb
                  ELSE jsonb_build_object('_cds_private_team_media',r.external_id) END
       FROM team_rows r JOIN advanced a USING (contest_id,surface)
    ) SELECT to_jsonb(created)-'contest_id' FROM created")
        .bind(Uuid::now_v7()).bind(contest).bind(input.kind).bind(input.owner_ref).bind(input.name).bind(input.url)
        .bind(input.public).bind(Uuid::now_v7()).bind(Uuid::now_v7()).fetch_one(&cds.db).await?;
    Ok((StatusCode::CREATED, Json(row)))
}

async fn media(
    State(cds): State<Cds>,
    Path(contest): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Vec<Value>>, Error> {
    let auth = credential(&headers)?;
    let view = cds.view(auth.as_deref())?;
    let rows = sqlx::query_scalar("SELECT jsonb_build_object('id',id,'kind',kind,'owner_ref',owner_ref,'name',name,'url',url)
        FROM media_assets WHERE contest_id=$1 AND (public OR $2 OR ($3 AND kind IN ('camera_stream','desktop_stream','reaction_video')))
        ORDER BY id")
        .bind(contest).bind(view.restricted()).bind(matches!(view, crate::View::Presentation))
        .fetch_all(&cds.db).await?;
    Ok(Json(rows))
}

#[derive(Deserialize)]
struct AwardInput {
    id: String,
    citation: String,
    team_ids: Vec<String>,
    show: bool,
}

async fn upsert_award(
    State(cds): State<Cds>,
    Path(contest): Path<String>,
    headers: HeaderMap,
    Json(entry): Json<AwardInput>,
) -> Result<Json<Value>, Error> {
    admin(&cds, &headers)?;
    let row = save_award(&cds, &contest, entry).await?;
    Ok(Json(row))
}

async fn save_award(cds: &Cds, contest: &str, entry: AwardInput) -> Result<Value, Error> {
    Ok(sqlx::query_scalar("WITH updated AS (
       INSERT INTO awards (id,contest_id,external_id,citation,team_ids,show) VALUES ($1,$2,$3,$4,$5,$6)
       ON CONFLICT (contest_id,external_id) DO UPDATE SET citation=EXCLUDED.citation,team_ids=EXCLUDED.team_ids,show=EXCLUDED.show
       RETURNING external_id,citation,team_ids,show),
      head AS (
       INSERT INTO cds_positions (contest_id,surface,version)
       SELECT $2,v.surface,1 FROM (VALUES ('public'),('restricted')) v(surface) CROSS JOIN updated
       ON CONFLICT (contest_id,surface) DO UPDATE SET version=cds_positions.version+1 RETURNING surface,version
      ), logged AS (
       INSERT INTO cds_events (id,contest_id,surface,position,payload)
       SELECT CASE WHEN h.surface='public' THEN $7 ELSE $8 END, $2, h.surface, h.version,
         jsonb_build_object('type','awards','id',u.external_id,'data',
            CASE WHEN u.show OR h.surface='restricted'
            THEN jsonb_build_object('id',u.external_id,'citation',u.citation,'team_ids',u.team_ids)
            ELSE NULL END)
         FROM head h CROSS JOIN updated u
      )
       SELECT jsonb_build_object('id',external_id,'citation',citation,'team_ids',team_ids) FROM updated")
       .bind(Uuid::now_v7()).bind(contest).bind(entry.id).bind(entry.citation).bind(entry.team_ids).bind(entry.show)
       .bind(Uuid::now_v7()).bind(Uuid::now_v7()).fetch_one(&cds.db).await?)
}

#[derive(Deserialize)]
struct AwardRules {
    gold: usize,
    silver: usize,
    bronze: usize,
    fastest_problem: bool,
    show: bool,
}

async fn derive_awards(
    State(cds): State<Cds>,
    Path(contest): Path<String>,
    headers: HeaderMap,
    Json(rules): Json<AwardRules>,
) -> Result<Json<Vec<Value>>, Error> {
    admin(&cds, &headers)?;
    let (_, board) = crate::feed::scoreboard(&cds.db, &contest, "restricted").await?;
    let state = board.get("state").ok_or(Error::Bad("invalid_scoreboard"))?;
    if state.get("finalized").and_then(Value::as_str).is_none() {
        return Err(Error::Bad("scoreboard_not_finalized"));
    }
    let rows = board
        .get("rows")
        .and_then(Value::as_array)
        .ok_or(Error::Bad("invalid_scoreboard"))?;
    let mut result = vec![];
    for entry in award_entries(rows, rules) {
        result.push(save_award(&cds, &contest, entry).await?);
    }
    Ok(Json(result))
}

fn award_entries(rows: &[Value], rules: AwardRules) -> Vec<AwardInput> {
    let mut result = vec![];
    let mut rows_iter = rows
        .iter()
        .filter_map(|row| row.get("team_id").and_then(Value::as_str))
        .map(str::to_owned);
    for (id, citation, count) in [
        ("gold", "Gold Medal", rules.gold),
        ("silver", "Silver Medal", rules.silver),
        ("bronze", "Bronze Medal", rules.bronze),
    ] {
        let team_ids = rows_iter.by_ref().take(count).collect::<Vec<_>>();
        if !team_ids.is_empty() {
            result.push(AwardInput {
                id: id.to_owned(),
                citation: citation.to_owned(),
                team_ids,
                show: rules.show,
            });
        }
    }
    if rules.fastest_problem {
        let mut fastest = std::collections::BTreeMap::<&str, (u64, Vec<String>)>::new();
        for row in rows {
            let Some(team) = row.get("team_id").and_then(Value::as_str) else {
                continue;
            };
            let Some(problems) = row.get("problems").and_then(Value::as_array) else {
                continue;
            };
            for problem in problems {
                let Some(id) = problem.get("problem_id").and_then(Value::as_str) else {
                    continue;
                };
                let Some(time) = problem.get("time").and_then(Value::as_u64) else {
                    continue;
                };
                if problem.get("solved").and_then(Value::as_bool) != Some(true) {
                    continue;
                }
                fastest
                    .entry(id)
                    .and_modify(|(min, ids)| {
                        if time < *min {
                            *min = time;
                            *ids = vec![team.to_owned()];
                        } else if time == *min {
                            ids.push(team.to_owned());
                        }
                    })
                    .or_insert_with(|| (time, vec![team.to_owned()]));
            }
        }
        result.extend(
            fastest
                .into_iter()
                .map(|(problem, (_, team_ids))| AwardInput {
                    id: format!("first-to-solve-{problem}"),
                    citation: format!("First to solve {problem}"),
                    team_ids,
                    show: rules.show,
                }),
        );
    }
    result
}

#[derive(Deserialize)]
struct CommentaryInput {
    message: String,
    #[serde(default)]
    team_ids: Vec<String>,
    #[serde(default)]
    problem_ids: Vec<String>,
    public: bool,
}

async fn create_commentary(
    State(cds): State<Cds>,
    Path(contest): Path<String>,
    headers: HeaderMap,
    Json(entry): Json<CommentaryInput>,
) -> Result<(StatusCode, Json<Value>), Error> {
    admin(&cds, &headers)?;
    let row = sqlx::query_scalar("WITH created AS (
       INSERT INTO commentary (id,contest_id,message,team_ids,problem_ids,public) VALUES ($1,$2,$3,$4,$5,$6)
       RETURNING id,message,team_ids,problem_ids,created_at,public),
      head AS (
       INSERT INTO cds_positions (contest_id,surface,version)
       SELECT $2,v.surface,1 FROM (VALUES ('public'),('restricted')) v(surface) CROSS JOIN created c
         WHERE c.public OR v.surface='restricted'
       ON CONFLICT (contest_id,surface) DO UPDATE SET version=cds_positions.version+1 RETURNING surface,version
      ), logged AS (
       INSERT INTO cds_events (id,contest_id,surface,position,payload)
       SELECT CASE WHEN h.surface='public' THEN $7 ELSE $8 END, $2, h.surface, h.version,
         jsonb_build_object('type','commentary','id',c.id,'data',
            jsonb_build_object('id',c.id,'message',c.message,'team_ids',c.team_ids,'problem_ids',c.problem_ids,'time',c.created_at))
       FROM head h CROSS JOIN created c
      ) SELECT to_jsonb(created) FROM created")
       .bind(Uuid::now_v7()).bind(contest).bind(entry.message).bind(entry.team_ids).bind(entry.problem_ids)
       .bind(entry.public).bind(Uuid::now_v7()).bind(Uuid::now_v7()).fetch_one(&cds.db).await?;
    Ok((StatusCode::CREATED, Json(row)))
}

pub(crate) async fn local_entities(
    cds: &Cds,
    contest: &str,
    kind: &str,
    restricted: bool,
) -> Result<Vec<Value>, Error> {
    let query = match kind {
        "awards" => "SELECT jsonb_build_object('id',external_id,'citation',citation,'team_ids',team_ids)
                     FROM awards WHERE contest_id=$1 AND (show OR $2) ORDER BY external_id",
        "commentary" => "SELECT jsonb_build_object('id',id,'message',message,'team_ids',team_ids,'problem_ids',problem_ids,'time',created_at)
                         FROM commentary WHERE contest_id=$1 AND (public OR $2) ORDER BY created_at,id",
        _ => return Ok(vec![]),
    };
    Ok(sqlx::query_scalar(query)
        .bind(contest)
        .bind(restricted)
        .fetch_all(&cds.db)
        .await?)
}

#[derive(Deserialize)]
struct Registration {
    name: String,
}

async fn register_client(
    State(cds): State<Cds>,
    Path(contest): Path<String>,
    headers: HeaderMap,
    Json(input): Json<Registration>,
) -> Result<(StatusCode, Json<Value>), Error> {
    admin(&cds, &headers)?;
    let id = Uuid::now_v7();
    let mut bytes = [0; 32];
    OsRng.fill_bytes(&mut bytes);
    let token = URL_SAFE_NO_PAD.encode(bytes);
    sqlx::query(
        "INSERT INTO presentation_clients (id,contest_id,name,token_hash) VALUES ($1,$2,$3,$4)",
    )
    .bind(id)
    .bind(contest)
    .bind(input.name)
    .bind(digest(&token).to_vec())
    .execute(&cds.db)
    .await?;
    Ok((StatusCode::CREATED, Json(json!({"id":id,"token":token}))))
}

async fn clients(
    State(cds): State<Cds>,
    Path(contest): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Vec<Value>>, Error> {
    admin(&cds, &headers)?;
    let rows = sqlx::query_scalar("SELECT jsonb_build_object('id',id,'name',name,'sequence',sequence,'acknowledged',acknowledged,'seen_at',seen_at)
        FROM presentation_clients WHERE contest_id=$1 ORDER BY id").bind(contest).fetch_all(&cds.db).await?;
    Ok(Json(rows))
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum PresentationCommand {
    Show { presentation: String },
    SetProperty { name: String, value: Value },
    Blank,
    Restart,
    PlayReaction { media_id: Uuid },
}

async fn command(
    State(cds): State<Cds>,
    Path((contest, id)): Path<(String, Uuid)>,
    headers: HeaderMap,
    Json(input): Json<PresentationCommand>,
) -> Result<(StatusCode, Json<Value>), Error> {
    admin(&cds, &headers)?;
    let body = serde_json::to_value(input)?;
    let sequence: i64 = sqlx::query_scalar("WITH next AS (
        UPDATE presentation_clients SET sequence=sequence+1 WHERE contest_id=$1 AND id=$2 RETURNING sequence
      ), written AS (
        INSERT INTO presentation_commands (id,client_id,sequence,body)
        SELECT $3,$2,sequence,$4 FROM next RETURNING sequence
      ) SELECT sequence FROM written")
        .bind(contest).bind(id).bind(Uuid::now_v7()).bind(body).fetch_optional(&cds.db).await?.ok_or(Error::Missing)?;
    Ok((StatusCode::ACCEPTED, Json(json!({"sequence":sequence}))))
}

async fn authenticate_client(
    cds: &Cds,
    headers: &HeaderMap,
    contest: &str,
    id: Uuid,
) -> Result<i64, Error> {
    let token = credential(headers)?.ok_or(Error::Unauthorized)?;
    sqlx::query_scalar("UPDATE presentation_clients SET seen_at=now() WHERE contest_id=$1 AND id=$2 AND token_hash=$3 RETURNING acknowledged")
        .bind(contest).bind(id).bind(digest(&token).to_vec()).fetch_optional(&cds.db).await?.ok_or(Error::Unauthorized)
}

async fn command_stream(
    State(cds): State<Cds>,
    Path((contest, id)): Path<(String, Uuid)>,
    headers: HeaderMap,
) -> Result<Sse<impl futures_util::Stream<Item = Result<Event, Infallible>>>, Error> {
    let mut cursor = authenticate_client(&cds, &headers, &contest, id).await?;
    if let Some(last) = headers
        .get("last-event-id")
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.parse::<i64>().ok())
    {
        cursor = cursor.max(last);
    }
    let stream = async_stream::stream! {
        loop {
            let rows = sqlx::query_as::<_, (i64,Value,DateTime<Utc>)>("SELECT sequence,body,created_at FROM presentation_commands
                 WHERE client_id=$1 AND sequence>$2 ORDER BY sequence LIMIT 100").bind(id).bind(cursor).fetch_all(&cds.db).await;
            let Ok(rows) = rows else { break; };
            for (sequence,body,created_at) in rows {
                cursor = sequence;
                let data = json!({"sequence":sequence,"command":body,"created_at":created_at});
                yield Ok(Event::default().id(sequence.to_string()).event("command").data(data.to_string()));
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    };
    Ok(Sse::new(stream).keep_alive(KeepAlive::default().interval(Duration::from_secs(15))))
}

#[derive(Deserialize)]
struct Ack {
    sequence: i64,
}

async fn ack(
    State(cds): State<Cds>,
    Path((contest, id)): Path<(String, Uuid)>,
    headers: HeaderMap,
    Json(input): Json<Ack>,
) -> Result<StatusCode, Error> {
    let token = credential(&headers)?.ok_or(Error::Unauthorized)?;
    let count = sqlx::query(
        "UPDATE presentation_clients SET acknowledged=GREATEST(acknowledged,$1),seen_at=now()
      WHERE contest_id=$2 AND id=$3 AND token_hash=$4 AND $1 BETWEEN 1 AND sequence",
    )
    .bind(input.sequence)
    .bind(contest)
    .bind(id)
    .bind(digest(&token).to_vec())
    .execute(&cds.db)
    .await?
    .rows_affected();
    if count == 1 {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(Error::Forbidden)
    }
}
