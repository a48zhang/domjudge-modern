//! Read-only reconciliation against an exported or relayed CCS NDJSON stream.
use crate::{
    archive, require,
    scoreboard::{self, View},
    Error,
};
use axum::{
    extract::{DefaultBodyLimit, Multipart, Path, State},
    http::StatusCode,
    routing::post,
    Extension, Json, Router,
};
use identity::{AuthContext, Role};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::PgPool;
use std::collections::{BTreeMap, HashMap};
use uuid::Uuid;

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub(crate) struct Input {
    event_feed: String,
    submission_ids: BTreeMap<String, Uuid>,
    #[serde(default)]
    team_ids: BTreeMap<String, Uuid>,
    external_board: Option<Vec<ExternalRank>>,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub(super) struct ExternalRank {
    team_id: String,
    rank: u32,
    #[serde(flatten)]
    score: ExternalScore,
}

#[derive(Deserialize)]
pub(super) struct RemoteBoard {
    rows: Vec<Row>,
}

#[derive(Deserialize)]
struct Row {
    team_id: String,
    rank: u32,
    score: ExternalScore,
}

/// Score variants in both CCS Contest API 2022-07 and 2023-06.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(untagged)]
enum ExternalScore {
    Points { score: f64 },
    PassFail { num_solved: u32, total_time: u64 },
}

impl RemoteBoard {
    pub(super) fn into_ranks(self) -> Vec<ExternalRank> {
        self.rows
            .into_iter()
            .map(|r| ExternalRank {
                team_id: r.team_id,
                rank: r.rank,
                score: r.score,
            })
            .collect()
    }
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct ShadowDiff {
    verdicts: Vec<VerdictDiff>,
    scores: Vec<ScoreDiff>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
struct VerdictDiff {
    external_submission_id: String,
    local_submission_id: Uuid,
    external_verdict: Option<String>,
    local_verdict: Option<String>,
    external_present: bool,
    local_present: bool,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
struct ScoreDiff {
    external_team_id: String,
    local_team_id: Uuid,
    external_rank: u32,
    local_rank: Option<u32>,
    #[serde(flatten)]
    result: ScoreValues,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
#[serde(untagged)]
enum ScoreValues {
    PassFail {
        external_solved: u32,
        local_solved: Option<u32>,
        external_penalty: u64,
        local_penalty: Option<u64>,
    },
    Points {
        external_score: f64,
        local_score: Option<f64>,
    },
}

#[derive(Deserialize)]
struct Event {
    #[serde(rename = "type")]
    kind: String,
    id: Option<String>,
    data: Value,
}

#[derive(Deserialize)]
struct RemoteJudgement {
    submission_id: String,
    judgement_type_id: Option<String>,
}

#[derive(Default)]
pub(super) struct RemoteState {
    sequence: u64,
    entries: HashMap<String, (u64, RemoteJudgement)>,
}
impl RemoteState {
    pub(super) fn feed(&mut self, line: &str, ids: &BTreeMap<String, Uuid>) -> Result<bool, Error> {
        if line.trim().is_empty() {
            return Ok(false);
        }
        let invalid = || Error(StatusCode::BAD_REQUEST, "invalid_external_ndjson");
        let event: Event = serde_json::from_str(line).map_err(|_| invalid())?;
        if event.kind != "judgements" {
            return Ok(false);
        }
        self.sequence += 1;
        if let Some(key) = event.id {
            if event.data.is_null() {
                return Ok(self.entries.remove(&key).is_some());
            }
            let judgement: RemoteJudgement =
                serde_json::from_value(event.data).map_err(|_| invalid())?;
            if ids.contains_key(&judgement.submission_id) {
                self.entries.insert(key, (self.sequence, judgement));
                return Ok(true);
            }
            return Ok(false);
        }
        let values = serde_json::from_value::<Vec<Value>>(event.data).map_err(|_| invalid())?;
        self.entries.clear();
        for r in values {
            let key = r["id"].as_str().ok_or_else(invalid)?.to_owned();
            let judgement: RemoteJudgement = serde_json::from_value(r).map_err(|_| invalid())?;
            if ids.contains_key(&judgement.submission_id) {
                self.entries.insert(key, (self.sequence, judgement));
            }
        }
        Ok(true)
    }
    pub(super) fn latest(&self) -> HashMap<String, Option<String>> {
        let mut last: HashMap<_, (u64, &str, &Option<String>)> = HashMap::new();
        for (id, (seq, record)) in &self.entries {
            let v = (*seq, id.as_str(), &record.judgement_type_id);
            if last
                .get(&record.submission_id)
                .is_none_or(|old| (&v.0, &v.1) > (&old.0, &old.1))
            {
                last.insert(record.submission_id.clone(), v);
            }
        }
        last.into_iter()
            .map(|(submission, (_, _, v))| (submission, v.clone()))
            .collect()
    }
}
fn fold(
    feed: &str,
    ids: &BTreeMap<String, Uuid>,
) -> Result<HashMap<String, Option<String>>, Error> {
    let mut state = RemoteState::default();
    for line in feed.lines() {
        state.feed(line, ids)?;
    }
    Ok(state.latest())
}

#[utoipa::path(post,path="/api/contests/{id}/shadow-differences",tag="contest",params(("id"=Uuid,Path)),request_body=Input,responses((status=200,description="Differences",body=ShadowDiff)))]
pub(crate) async fn compare(
    State(db): State<PgPool>,
    Extension(auth): Extension<AuthContext>,
    Path(contest): Path<Uuid>,
    Json(request): Json<Input>,
) -> Result<Json<ShadowDiff>, Error> {
    require(&auth, &[Role::Jury, Role::Admin])?;
    let remote = fold(&request.event_feed, &request.submission_ids)?;
    Ok(Json(
        reconcile(
            &db,
            contest,
            &request.submission_ids,
            &request.team_ids,
            &remote,
            request.external_board.as_deref(),
        )
        .await?,
    ))
}
#[derive(Deserialize)]
struct ArchiveMapping {
    submission_ids: BTreeMap<String, Uuid>,
    #[serde(default)]
    team_ids: BTreeMap<String, Uuid>,
}

#[utoipa::path(post,path="/api/contests/{id}/shadow-differences/archive",tag="contest",params(("id"=Uuid,Path)),request_body(content=String,content_type="multipart/form-data",description="archive: CCS ZIP; mapping: JSON with submission_ids and team_ids"),responses((status=200,description="Differences against canonical CCS ZIP",body=ShadowDiff)))]
pub(crate) async fn compare_archive(
    State(db): State<PgPool>,
    Extension(auth): Extension<AuthContext>,
    Path(contest): Path<Uuid>,
    mut form: Multipart,
) -> Result<Json<ShadowDiff>, Error> {
    require(&auth, &[Role::Jury, Role::Admin])?;
    let bad_form = Error(StatusCode::BAD_REQUEST, "invalid_shadow_archive_form");
    let mut zip = None;
    let mut mapping = None;
    while let Some(field) = form.next_field().await.map_err(|_| bad_form)? {
        match field.name() {
            Some("archive") if zip.is_none() => {
                zip = Some(field.bytes().await.map_err(|_| bad_form)?)
            }
            Some("mapping") if mapping.is_none() => {
                let body = field.bytes().await.map_err(|_| bad_form)?;
                mapping =
                    Some(serde_json::from_slice::<ArchiveMapping>(&body).map_err(|_| bad_form)?);
            }
            _ => return Err(bad_form),
        }
    }
    let zip = zip.ok_or(bad_form)?;
    let mapping = mapping.ok_or(bad_form)?;
    let (remote, board, mapping) = tokio::task::spawn_blocking(move || {
        let bundle = archive::decode_shadow_archive(&zip)?;
        let remote = fold(&bundle.event_feed, &mapping.submission_ids)?;
        let board = bundle
            .scoreboard
            .as_deref()
            .map(serde_json::from_slice::<RemoteBoard>)
            .transpose()
            .map_err(|_| Error(StatusCode::BAD_REQUEST, "invalid_external_scoreboard"))?
            .map(RemoteBoard::into_ranks);
        Ok::<_, Error>((remote, board, mapping))
    })
    .await
    .map_err(|_| {
        Error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "archive_parser_unavailable",
        )
    })??;
    Ok(Json(
        reconcile(
            &db,
            contest,
            &mapping.submission_ids,
            &mapping.team_ids,
            &remote,
            board.as_deref(),
        )
        .await?,
    ))
}

pub(super) async fn reconcile(
    db: &PgPool,
    contest: Uuid,
    submission_ids: &BTreeMap<String, Uuid>,
    team_ids: &BTreeMap<String, Uuid>,
    remote: &HashMap<String, Option<String>>,
    external_board: Option<&[ExternalRank]>,
) -> Result<ShadowDiff, Error> {
    let ids = submission_ids.values().copied().collect::<Vec<_>>();
    let local:HashMap<_,_>=sqlx::query_as::<_,(Uuid,Option<String>)>("SELECT s.id,j.verdict FROM submissions s LEFT JOIN judgings j ON j.id=s.active_judging_id WHERE s.contest_id=$1 AND s.id=ANY($2)").bind(contest).bind(ids).fetch_all(db).await?.into_iter().collect();
    let verdicts = submission_ids
        .iter()
        .filter_map(|(remote_id, local_id)| {
            let a = remote.get(remote_id);
            let b = local.get(local_id);
            if a == b && a.is_some() {
                return None;
            }
            Some(VerdictDiff {
                external_submission_id: remote_id.clone(),
                local_submission_id: *local_id,
                external_verdict: a.cloned().flatten(),
                local_verdict: b.cloned().flatten(),
                external_present: a.is_some(),
                local_present: b.is_some(),
            })
        })
        .collect();
    let scores = if let Some(remote) = external_board {
        let scored: bool =
            sqlx::query_scalar("SELECT scoring_mode='ioi' FROM contests WHERE id=$1")
                .bind(contest)
                .fetch_one(db)
                .await?;
        if remote
            .iter()
            .any(|row| matches!(row.score, ExternalScore::Points { .. }) != scored)
        {
            return Err(Error(
                StatusCode::BAD_REQUEST,
                "external_scoreboard_mode_mismatch",
            ));
        }
        let board = scoreboard::load(
            db,
            contest,
            View::Jury,
            Default::default(),
            chrono::Utc::now(),
        )
        .await?;
        let local: HashMap<_, _> = board.rows.into_iter().map(|r| (r.team_id, r)).collect();
        remote
            .iter()
            .filter_map(|r| {
                let team = *team_ids.get(&r.team_id)?;
                let own = local.get(&team);
                let local_rank = own.and_then(|x| x.rank);
                let (same_result, result) = match r.score {
                    ExternalScore::PassFail {
                        num_solved,
                        total_time,
                    } => (
                        own.is_some_and(|x| {
                            x.solved_count == num_solved && x.penalty == total_time
                        }),
                        ScoreValues::PassFail {
                            external_solved: num_solved,
                            local_solved: own.map(|x| x.solved_count),
                            external_penalty: total_time,
                            local_penalty: own.map(|x| x.penalty),
                        },
                    ),
                    ExternalScore::Points { score } => (
                        own.is_some_and(|x| x.points == score),
                        ScoreValues::Points {
                            external_score: score,
                            local_score: own.map(|x| x.points),
                        },
                    ),
                };
                (local_rank != Some(r.rank) || !same_result).then(|| ScoreDiff {
                    external_team_id: r.team_id.clone(),
                    local_team_id: team,
                    external_rank: r.rank,
                    local_rank,
                    result,
                })
            })
            .collect()
    } else {
        vec![]
    };
    Ok(ShadowDiff { verdicts, scores })
}
pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route(
            "/api/contests/{id}/shadow-differences/archive",
            post(compare_archive),
        )
        .layer(DefaultBodyLimit::max(archive::MAX_BYTES))
        .route("/api/contests/{id}/shadow-differences", post(compare))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn deleted_rejudge_restores_preceding_active_verdict() {
        let feed = r#"
{"type":"judgements","id":"a","data":{"id":"a","submission_id":"s","judgement_type_id":"WA"}}
{"type":"judgements","id":"b","data":{"id":"b","submission_id":"s","judgement_type_id":"AC"}}
{"type":"judgements","id":"b","data":null}
"#;
        assert_eq!(
            fold(feed, &BTreeMap::from([("s".to_owned(), Uuid::nil())]))
                .unwrap()
                .get("s"),
            Some(&Some("WA".to_owned()))
        );
    }
}
