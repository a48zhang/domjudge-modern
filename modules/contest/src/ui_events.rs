use std::{
    collections::{BTreeMap, BTreeSet},
    convert::Infallible,
    time::Duration,
};

use axum::{
    extract::{Path, Query, State},
    http::{header, HeaderMap, HeaderName, StatusCode},
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse, Response,
    },
    routing::get,
    Extension, Router,
};
use chrono::{DateTime, Utc};
use identity::{AuthContext, Role};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use uuid::Uuid;

use crate::{
    ops::{self, BalloonDto},
    require, scoreboard,
    scoreboard_projection_repo::{self, Audience as ScoreboardAudience, Scope as ScoreboardScope},
    scoreboard_projector::{self, ScoreboardUpdate, TeamScoreboardUpdate},
    setup::team_for,
    Error,
};

#[derive(Clone, Copy, Default, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum UiView {
    #[default]
    Public,
    Team,
    Jury,
    Ops,
}

#[derive(Deserialize)]
struct StreamQuery {
    #[serde(default)]
    view: UiView,
    since_token: Option<Uuid>,
    scoreboard_version: Option<String>,
    scoreboard_category: Option<Uuid>,
    team_overlay_version: Option<String>,
}

#[derive(Clone, Copy)]
struct Scope {
    public: bool,
    board: bool,
    team: Option<Uuid>,
    jury: bool,
    submission_changes: bool,
    balloons: bool,
    prints: bool,
}

impl Scope {
    async fn resolve(
        db: &PgPool,
        id: Uuid,
        view: UiView,
        auth: &AuthContext,
    ) -> Result<Self, Error> {
        let mut scope = Self {
            public: false,
            board: false,
            team: None,
            jury: false,
            submission_changes: false,
            balloons: false,
            prints: false,
        };
        match view {
            UiView::Public => {
                scope.public = true;
                scope.board = true;
            }
            UiView::Team => {
                let user = require(auth, &[Role::Team])?;
                scope.team = Some(team_for(db, id, user).await?);
                scope.board = true;
                scope.prints = true;
                return Ok(scope);
            }
            UiView::Jury => {
                require(auth, &[Role::Jury, Role::Admin])?;
                scope.jury = true;
                scope.submission_changes = true;
                scope.board = true;
                scope.balloons = true;
                scope.prints = true;
            }
            UiView::Ops => {
                require(auth, &[Role::Jury, Role::Admin, Role::Balloon, Role::Print])?;
                scope.jury = auth.has(Role::Jury) || auth.has(Role::Admin);
                scope.balloons = scope.jury || auth.has(Role::Balloon);
                scope.prints = scope.jury || auth.has(Role::Print);
            }
        }
        let found: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT FROM contests WHERE id=$1 AND (NOT $2 OR (public AND browsing_open)))",
        )
        .bind(id)
        .bind(scope.public)
        .fetch_one(db)
        .await?;
        if !found {
            return Err(Error(StatusCode::NOT_FOUND, "not_found"));
        }
        Ok(scope)
    }

    fn initial(self) -> Vec<&'static str> {
        let mut sections = vec!["contest"];
        if self.board {
            sections.extend(["scoreboard", "problems"]);
        }
        if self.team.is_some() || self.jury {
            sections.extend(["submissions", "clarifications"]);
        }
        if self.jury {
            sections.extend(["judgehosts", "rejudgings"]);
        }
        if self.balloons {
            sections.push("balloons");
        }
        if self.prints {
            sections.push("prints");
        }
        sections
    }

    fn sections(self, kind: &str, affected: &Affected) -> Vec<&'static str> {
        let mut sections = Vec::with_capacity(3);
        match kind {
            "contests" | "state" => {
                sections.push("contest");
                if self.board {
                    sections.push("scoreboard");
                }
                if self.balloons {
                    sections.push("balloons");
                }
            }
            "problems" | "contest_problems" | "languages" if self.board || self.jury => {
                sections.push("problems");
                if self.board {
                    sections.push("scoreboard");
                }
            }
            "teams" | "groups" | "organizations" if self.board && affected.scoreboard => {
                sections.push("scoreboard");
            }
            "submissions" | "judgings" | "judgements" => {
                if self.jury || affected.own {
                    sections.push("submissions");
                }
                if self.board && (self.jury || affected.own || affected.scoreboard) {
                    sections.push("scoreboard");
                }
            }
            "runs" | "judge_tasks" if self.jury || affected.own => sections.push("submissions"),
            "clarifications"
                if self.jury || (self.team.is_some() && (affected.own || affected.broadcast)) =>
            {
                sections.push("clarifications");
            }
            "balloons" if self.balloons => sections.push("balloons"),
            "print_jobs" | "prints" if self.prints && (self.team.is_none() || affected.own) => {
                sections.push("prints")
            }
            "judgehosts" | "internal_errors" if self.jury => sections.push("judgehosts"),
            "rejudgings" if self.jury => sections.push("rejudgings"),
            _ => (),
        }
        if self.balloons && (matches!(kind, "teams" | "groups" | "contest_problems")) {
            sections.push("balloons");
        }
        sections
    }
}

struct Affected {
    own: bool,
    broadcast: bool,
    scoreboard: bool,
    balloon_candidate: bool,
    balloon_winner_problem: Option<Uuid>,
    balloon_row: Option<BalloonDto>,
    heartbeat: Option<Heartbeat>,
    balloon_delivery: Option<BalloonDelivery>,
    submission_change: Option<SubmissionChange>,
}

#[derive(Deserialize, Serialize, utoipa::ToSchema)]
struct Heartbeat {
    id: Uuid,
    last_heartbeat: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    active_slots: Option<u32>,
}

#[derive(Deserialize, Serialize, utoipa::ToSchema)]
struct BalloonDelivery {
    id: Uuid,
    delivered_at: DateTime<Utc>,
}

#[derive(Serialize, utoipa::ToSchema)]
struct BalloonFirstSolve {
    problem_id: Uuid,
    #[schema(required = true)]
    team_id: Option<Uuid>,
}

#[derive(Deserialize, Serialize, utoipa::ToSchema)]
struct SubmissionChange {
    id: Uuid,
    #[schema(required = true)]
    active_judging_id: Option<Uuid>,
    #[schema(required = true)]
    verdict: Option<String>,
    #[schema(required = true)]
    score: Option<f64>,
    #[schema(required = true)]
    status: Option<String>,
    valid: bool,
}

#[derive(Default, Serialize, utoipa::ToSchema)]
struct UpdateFrame {
    sections: Vec<&'static str>,
    token: Option<Uuid>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[schema(inline, required = false)]
    heartbeats: Vec<Heartbeat>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[schema(inline, required = false)]
    balloon_deliveries: Vec<BalloonDelivery>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[schema(required = false)]
    balloon_upserts: Vec<BalloonDto>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[schema(inline, required = false)]
    balloon_first_solves: Vec<BalloonFirstSolve>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[schema(inline, required = false)]
    submission_changes: Vec<SubmissionChange>,
    #[serde(skip_serializing_if = "Option::is_none")]
    scoreboard_incremental: Option<bool>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[schema(required = false)]
    scoreboard_updates: Vec<ScoreboardUpdate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    team_scoreboard_update: Option<TeamScoreboardUpdate>,
}

/// A short-lived, resumable UI stream of cache invalidations for a single contest.
#[utoipa::path(
    get, path="/api/contests/{id}/updates", tag="contest",
    params(("id" = Uuid, Path), ("view" = Option<UiView>, Query), ("since_token" = Option<Uuid>, Query), ("scoreboard_version" = Option<String>, Query), ("scoreboard_category" = Option<Uuid>, Query), ("team_overlay_version" = Option<String>, Query)),
    responses((status=200, description="SSE update frames", body=UpdateFrame, content_type="text/event-stream"),
              (status=401, description="Authentication required"), (status=403, description="View not available"),
              (status=404, description="Contest not visible"))
)]
async fn updates(
    State(db): State<PgPool>,
    Extension(auth): Extension<AuthContext>,
    Path(id): Path<Uuid>,
    Query(query): Query<StreamQuery>,
    headers: HeaderMap,
) -> Result<Response, Error> {
    let scope = Scope::resolve(&db, id, query.view, &auth).await?;
    let since = match (query.since_token, headers.get("last-event-id")) {
        (Some(id), _) => Some(id),
        (None, Some(header)) if !header.as_bytes().is_empty() => Some(
            header
                .to_str()
                .ok()
                .and_then(|raw| raw.parse().ok())
                .ok_or(Error(StatusCode::BAD_REQUEST, "invalid_since_token"))?,
        ),
        _ => None,
    };
    let cursor = if let Some(since) = since {
        since
    } else {
        // The initial frame refreshes the current view; older event history need not be replayed.
        sqlx::query_scalar("SELECT id FROM events
           WHERE contest_id=$1 OR ($2 AND contest_id IS NULL AND entity_type IN ('judgehosts','internal_errors','rejudgings'))
           ORDER BY id DESC LIMIT 1")
            .bind(id).bind(scope.jury).fetch_optional(&db).await?.unwrap_or_else(Uuid::nil)
    };
    let scoreboard_audience = query.scoreboard_version.as_ref().and(match query.view {
        UiView::Public => Some(ScoreboardAudience::Public),
        UiView::Jury => Some(ScoreboardAudience::Jury),
        _ => None,
    });
    let mut scoreboard_scope = scoreboard_audience.map(|audience| ScoreboardScope {
        audience,
        category: query.scoreboard_category,
    });
    if let Some(demand) = scoreboard_scope {
        if !scoreboard_projection_repo::register_demand(&db, id, demand).await? {
            scoreboard_scope = None;
        }
    }
    let mut scoreboard_team = query
        .scoreboard_version
        .as_ref()
        .and(query.team_overlay_version.as_ref())
        .and(scope.team);
    if let Some(team) = scoreboard_team {
        if !scoreboard_projection_repo::register_team_demand(
            &db,
            id,
            team,
            query.scoreboard_category,
        )
        .await?
        {
            scoreboard_team = None;
        }
    }
    let scoreboard_incremental =
        (scoreboard_scope.is_some() || scoreboard_team.is_some()).then_some(true);
    let mut scoreboard_version = query.scoreboard_version.filter(|tag| !tag.is_empty());
    let mut team_overlay_version = query.team_overlay_version.filter(|tag| !tag.is_empty());
    let deadline = tokio::time::Instant::now() + Duration::from_secs(50);
    let stream = async_stream::stream! {
        let mut after = cursor;
        let mut scoreboard_hint = None;
        if since.is_none() {
            yield Ok::<_, Infallible>(frame(UpdateFrame { sections: scope.initial(), scoreboard_incremental, ..Default::default() }));
        } else if scoreboard_incremental.is_some() {
            yield Ok::<_, Infallible>(frame(UpdateFrame { scoreboard_incremental, ..Default::default() }));
        } else {
            yield Ok::<_, Infallible>(Event::default().comment("resumed"));
        }
        while tokio::time::Instant::now() < deadline {
            let Ok(rows) = changes(&db,id,scope,after).await else { break; };
            let full = rows.len() == 200;
            let mut candidates = Vec::new();
            let mut problems = BTreeSet::new();
            let mut balloons = BTreeMap::new();
            let mut sections = Vec::new();
            let mut heartbeats = BTreeMap::<Uuid, Heartbeat>::new();
            let mut deliveries = BTreeMap::<Uuid, BalloonDelivery>::new();
            let mut submissions = BTreeMap::<Uuid, SubmissionChange>::new();
            let mut visible_token = None;
            let mut candidate_token = None;
            for (event,entity,kind,mut affected) in rows {
                after=event;
                if let Some(heartbeat) = affected.heartbeat {
                    let id = heartbeat.id;
                    if heartbeats.get(&id).is_none_or(|previous| previous.last_heartbeat <= heartbeat.last_heartbeat) {
                        heartbeats.insert(id,heartbeat);
                    }
                    visible_token=Some(event);
                    continue;
                }
                if let Some(delivery) = affected.balloon_delivery {
                    deliveries.insert(delivery.id,delivery);
                    visible_token=Some(event);
                    continue;
                }
                let mut changed=scope.sections(&kind,&affected);
                if let Some(problem) = affected.balloon_winner_problem {
                    problems.insert(problem);
                    visible_token=Some(event);
                }
                if affected.balloon_candidate {
                    candidates.push(entity);
                    candidate_token=Some(event);
                }
                if let Some(balloon) = affected.balloon_row.take() {
                    problems.insert(balloon.problem_id);
                    balloons.insert(balloon.id,balloon);
                    changed.retain(|section| *section != "balloons");
                    visible_token=Some(event);
                }
                let patched = affected.submission_change.is_some();
                if let Some(submission) = affected.submission_change {
                    submissions.insert(submission.id, submission);
                    visible_token=Some(event);
                }
                if scoreboard_incremental.is_some() && changed.iter().any(|part| matches!(*part, "scoreboard" | "contest" | "problems")) {
                    scoreboard_hint = Some(event);
                }
                if !changed.is_empty() {
                    visible_token=Some(event);
                    for item in changed {
                        // Events such as a new admission still invalidate the live head.
                        if !(patched && item == "submissions") && !sections.contains(&item) {
                            sections.push(item);
                        }
                    }
                }
            }
            let Ok(winner_only) = ops::materialize_balloon_candidates(&db,id,&candidates).await else { break; };
            if !winner_only.is_empty() {
                visible_token=visible_token.max(candidate_token);
                problems.extend(winner_only);
            }
            let problems = problems.into_iter().collect::<Vec<_>>();
            let Ok(winners) = scoreboard::balloon_first_solves_for(&db,id,&problems,Utc::now()).await else { break; };
            let winners = winners.into_iter().map(|(team,problem)|(problem,team)).collect::<BTreeMap<_,_>>();
            for balloon in balloons.values_mut() {
                balloon.first_to_solve = winners.get(&balloon.problem_id)==Some(&balloon.team_id);
            }
            if let Some(token) = visible_token {
                yield Ok(frame(UpdateFrame {
                    sections, token: Some(token),
                    heartbeats: heartbeats.into_values().collect(),
                    balloon_deliveries: deliveries.into_values().collect(),
                    balloon_upserts: balloons.into_values().collect(),
                    balloon_first_solves: problems.into_iter().map(|problem_id| BalloonFirstSolve {
                        problem_id,team_id:winners.get(&problem_id).copied()
                    }).collect(),
                    submission_changes: submissions.into_values().collect(),
                    scoreboard_incremental,
                    ..Default::default()
                }));
            }
            if let Some(actor) = scoreboard_scope {
                let Ok(updates) = scoreboard_projector::updates(&db, id, actor, scoreboard_hint, &mut scoreboard_version).await else { break; };
                for update in updates {
                    yield Ok(frame(UpdateFrame {
                        scoreboard_incremental, scoreboard_updates: vec![update], ..Default::default()
                    }));
                }
            }
            if let Some(team) = scoreboard_team {
                let Ok(update) = scoreboard_projector::team_updates(&db, id, team, query.scoreboard_category, scoreboard_hint, &mut scoreboard_version, &mut team_overlay_version).await else { break; };
                if update.is_some() {
                    yield Ok(frame(UpdateFrame {
                        scoreboard_incremental, team_scoreboard_update: update, ..Default::default()
                    }));
                }
            }
            if !full && candidates.is_empty() { tokio::time::sleep(Duration::from_secs(1)).await; }
        }
    };
    Ok((
        [
            (header::CACHE_CONTROL, "private, no-store"),
            (header::VARY, "Authorization"),
            (HeaderName::from_static("x-accel-buffering"), "no"),
        ],
        Sse::new(stream).keep_alive(
            KeepAlive::new()
                .interval(Duration::from_secs(15))
                .text("keepalive"),
        ),
    )
        .into_response())
}

fn frame(update: UpdateFrame) -> Event {
    let event = Event::default().event("update");
    let event = if let Some(token) = update.token {
        event.id(token.to_string())
    } else {
        event
    };
    event
        .json_data(update)
        .expect("static event fields are serializable")
}

async fn changes(
    db: &PgPool,
    id: Uuid,
    scope: Scope,
    after: Uuid,
) -> Result<Vec<(Uuid, Uuid, String, Affected)>, sqlx::Error> {
    let rows: Vec<(Uuid,Uuid,String,bool,bool,bool,bool,Option<Uuid>,Option<sqlx::types::Json<BalloonDto>>,Option<sqlx::types::Json<Heartbeat>>,Option<sqlx::types::Json<BalloonDelivery>>,Option<sqlx::types::Json<SubmissionChange>>)> = sqlx::query_as(r#"
       SELECT e.id, e.entity_id, e.entity_type,
           COALESCE(s.team_id=$3 OR q.team_id=$3 OR p.team_id=$3,false) AS own,
           COALESCE(q.published,false) AS broadcast,
           COALESCE(CASE
             WHEN e.entity_type='teams' THEN displayed.id IS NOT NULL AND NOT COALESCE(displayed_group.hidden,false)
             WHEN e.entity_type IN ('groups','organizations') THEN true
             WHEN e.entity_type IN ('submissions','judgings','judgements') THEN
               s.id IS NOT NULL AND NOT COALESCE(g.hidden,false) AND s.created_at>=c.start_time
                 AND (c.end_time IS NULL OR s.created_at<c.end_time)
                 AND (e.entity_type='submissions' OR (s.valid AND j.id=s.active_judging_id
                   AND (c.freeze_time IS NULL OR c.freeze_time>now() OR c.unfreeze_time<=now() OR s.created_at<c.freeze_time)))
             ELSE false
           END,false) AS board,
           COALESCE($6 AND e.entity_type='judgings' AND e.op='update'
             AND e.payload->>'verdict'='AC' AND j.id=s.active_judging_id,false) AS balloon_candidate,
           CASE WHEN $6 AND s.valid IS NOT NULL AND e.op='update' AND (
              (e.entity_type='submissions' AND e.payload ? 'valid')
              OR (e.entity_type='judgings' AND e.payload->>'verdict' <> 'AC' AND j.id=s.active_judging_id)
           ) THEN s.problem_id END AS balloon_winner_problem,
           CASE WHEN b.id IS NOT NULL AND bp.problem_id IS NOT NULL AND bt.id IS NOT NULL
             THEN (to_jsonb(b)-'tenant_id') || jsonb_build_object('team_name',bt.name,'location',bt.location,'problem_label',bp.short_name,'color',bp.color)
           END AS balloon_row,
           CASE WHEN $4 AND e.contest_id IS NULL AND e.entity_type='judgehosts' AND e.op='heartbeat'
             THEN jsonb_build_object('id',e.entity_id,'last_heartbeat',e.payload->'last_heartbeat','active_slots',e.payload->'active_slots')
           END AS heartbeat,
           CASE WHEN $6 AND e.contest_id=c.id AND e.entity_type='balloons' AND e.op='update'
                    AND e.payload->>'delivered_at' IS NOT NULL
             THEN jsonb_build_object('id',e.entity_id,'delivered_at',e.payload->'delivered_at')
           END AS balloon_delivery,
           CASE WHEN $7 AND ((e.op='update' AND e.entity_type IN ('submissions','judgings','judgements'))
                      OR (e.op='create' AND e.entity_type='judgings' AND j.id=s.active_judging_id))
                     AND s.id IS NOT NULL AND s.scope_type='contest'
             THEN jsonb_build_object('id',s.id,'active_judging_id',s.active_judging_id,
               'valid',s.valid,'verdict',effective.verdict,'score',effective.score,'status',
               CASE WHEN effective.status='pending' AND compile.first_claim_at IS NOT NULL
                    THEN 'running' ELSE effective.status END)
           END AS submission_change
       FROM events e
       JOIN contests c ON c.id=$1 AND (
            ($3::uuid IS NULL AND NOT $5)
            OR (c.browsing_open AND (c.public OR NOT $5))
            OR (e.contest_id=c.id AND e.entity_type='contests' AND e.payload->>'lifecycle'='inactive'))
       LEFT JOIN judgings j ON e.entity_type IN ('judgings','judgements') AND j.id=e.entity_id
       LEFT JOIN submissions s ON s.contest_id=c.id
          AND s.id=CASE WHEN e.entity_type='submissions' THEN e.entity_id ELSE j.submission_id END
       LEFT JOIN judgings effective ON $7 AND effective.id=s.active_judging_id
          AND (e.op='update' OR (e.op='create' AND e.entity_type='judgings' AND j.id=s.active_judging_id))
       LEFT JOIN judge_tasks compile ON compile.judging_id=effective.id AND compile.testcase_id IS NULL
       LEFT JOIN teams t ON t.id=s.team_id AND t.contest_id=c.id
       LEFT JOIN team_categories g ON g.id=t.category_id
       LEFT JOIN teams displayed ON e.entity_type='teams' AND displayed.contest_id=c.id AND displayed.id=e.entity_id
       LEFT JOIN team_categories displayed_group ON displayed_group.id=displayed.category_id
       LEFT JOIN balloons b ON $6 AND e.entity_type='balloons' AND e.op='create' AND b.id=e.entity_id AND b.contest_id=c.id
       LEFT JOIN teams bt ON bt.id=b.team_id
       LEFT JOIN contest_problems bp ON bp.contest_id=b.contest_id AND bp.problem_id=b.problem_id
       LEFT JOIN clarifications q ON e.entity_type='clarifications' AND q.id=e.entity_id AND q.contest_id=c.id
       LEFT JOIN print_jobs p ON e.entity_type IN ('print_jobs','prints') AND p.id=e.entity_id AND p.contest_id=c.id
       WHERE e.id>$2 AND (e.contest_id=c.id OR ($4 AND e.contest_id IS NULL
          AND e.entity_type IN ('judgehosts','internal_errors','rejudgings')))
       ORDER BY e.id LIMIT 200
    "#).bind(id).bind(after).bind(scope.team).bind(scope.jury).bind(scope.public).bind(scope.balloons).bind(scope.submission_changes).fetch_all(db).await?;
    Ok(rows
        .into_iter()
        .map(
            |(
                id,
                entity,
                kind,
                own,
                broadcast,
                scoreboard,
                balloon_candidate,
                balloon_winner_problem,
                balloon_row,
                heartbeat,
                delivery,
                submission,
            )| {
                (
                    id,
                    entity,
                    kind,
                    Affected {
                        own,
                        broadcast,
                        scoreboard,
                        balloon_candidate,
                        balloon_winner_problem,
                        balloon_row: balloon_row.map(|value| value.0),
                        heartbeat: heartbeat.map(|value| value.0),
                        balloon_delivery: delivery.map(|value| value.0),
                        submission_change: submission.map(|value| value.0),
                    },
                )
            },
        )
        .collect())
}

pub(crate) fn routes() -> Router<PgPool> {
    Router::new().route("/api/contests/{id}/updates", get(updates))
}
