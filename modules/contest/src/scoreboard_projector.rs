//! Shared publisher for opt-in scoreboard scopes.
use axum::http::StatusCode;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use uuid::Uuid;

use crate::{
    scoreboard::{self, team_overlay::TeamOverlay, Board, BoardRow},
    scoreboard_delta::{self, Decision},
    scoreboard_projection_repo::{
        self as repo, Lease, ProposedTeamBaseline, ProposedTeamOverlay, Replay, Scope,
        ScopedProposedHead, StoredHead, TeamInputs, TeamPublication,
    },
    Error,
};

const PATCH_BYTES: usize = 64 * 1024;
const PUBLIC_CLOSED: &str = "closed";

#[derive(Deserialize, Serialize, utoipa::ToSchema)]
pub(crate) struct ScoreboardPatch {
    base: String,
    next: String,
    upserts: Vec<BoardRow>,
    remove: Vec<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Vec<(Uuid, Option<u32>)>, required = false)]
    placement: Option<Vec<(Uuid, Option<u32>)>>,
}

#[derive(Serialize, utoipa::ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum ScoreboardUpdate {
    Patch { patch: ScoreboardPatch },
    Reset { version: String },
}

#[derive(Serialize, utoipa::ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum TeamScoreboardUpdate {
    Pair {
        baseline_from: String,
        baseline_version: String,
        baseline_patches: Vec<ScoreboardPatch>,
        overlay_version: String,
        #[schema(required = true)]
        overlay: Option<TeamOverlay>,
    },
    Reset {
        baseline_version: String,
        overlay_version: Option<String>,
    },
}

fn encoding(_: serde_json::Error) -> Error {
    Error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "scoreboard_projection_encoding",
    )
}

async fn publish(db: &PgPool, lease: &Lease, hint: Option<Uuid>) -> Result<(), Error> {
    let previous = repo::scoped_heads_for_lease(db, lease).await?;
    if previous.is_empty() {
        return Ok(());
    }
    let Some(team_inputs) = repo::team_inputs_for_lease(db, lease).await? else {
        return Ok(());
    };
    let scopes = previous.iter().map(|(scope, _)| *scope).collect::<Vec<_>>();
    let team_scopes = team_inputs
        .iter()
        .map(|input| {
            (
                input.category,
                input.teams.iter().map(|team| team.team_id).collect(),
            )
        })
        .collect::<Vec<_>>();
    let snapshot =
        scoreboard::live_board_snapshots(db, lease.contest_id, Utc::now(), &scopes, &team_scopes)
            .await?;
    let mut values = Vec::with_capacity(scopes.len());
    for ((_, old), (scope, board)) in previous.iter().zip(snapshot.boards) {
        if let Some(head) = replacement(old.as_ref(), board)? {
            values.push(ScopedProposedHead {
                scope,
                expected_base: head.expected_base,
                hash: head.hash,
                head: head.head,
                patch: head.patch,
            });
        }
    }
    let team = team_inputs
        .into_iter()
        .zip(snapshot.team)
        .map(|(input, (_, board))| team_publication(input, board))
        .collect::<Result<Vec<_>, _>>()?;
    // A lost lease leaves another publisher in charge of the next version.
    repo::publish_with_team(db, lease, hint, snapshot.next_clock_at, &values, &team).await?;
    Ok(())
}

fn team_publication(
    demanded: TeamInputs,
    snapshot: Option<scoreboard::TeamLiveSnapshot>,
) -> Result<TeamPublication, Error> {
    let (baseline, overlays) = match snapshot {
        Some(snapshot) => (Some(snapshot.baseline), snapshot.overlays),
        None => (None, Vec::new()),
    };
    let old = demanded.baseline.as_ref();
    let baseline = match replacement(old, baseline)? {
        Some(next) => next,
        None => {
            let old = old.expect("an unchanged head has a previous version");
            ProposedTeamBaseline {
                expected_base: Some(old.hash.clone()),
                hash: old.hash.clone(),
                head: old.head.clone(),
                patch: None,
            }
        }
    };
    let generations = demanded
        .teams
        .into_iter()
        .map(|demand| (demand.team_id, demand.generation))
        .collect::<std::collections::HashMap<_, _>>();
    let overlays = overlays
        .into_iter()
        .map(|(team_id, overlay)| {
            let hash = scoreboard::content_version(&overlay)?;
            Ok(ProposedTeamOverlay {
                team_id,
                generation: generations[&team_id],
                hash,
                descriptor: serde_json::to_value(overlay).map_err(encoding)?,
            })
        })
        .collect::<Result<_, Error>>()?;
    Ok(TeamPublication {
        category: demanded.category,
        baseline,
        overlays,
    })
}

fn replacement(
    previous: Option<&StoredHead>,
    board: Option<Board>,
) -> Result<Option<ProposedTeamBaseline>, Error> {
    let hash = match &board {
        Some(board) => scoreboard::board_version(board)?,
        None => PUBLIC_CLOSED.into(),
    };
    let expected_base = previous.map(|p| p.hash.clone());
    if expected_base.as_deref() == Some(&hash) {
        return Ok(None);
    }
    let (hash, patch) = match (&board, previous.filter(|p| !p.head.is_null())) {
        (Some(board), Some(old)) => {
            let old_board: Board = serde_json::from_value(old.head.clone()).map_err(encoding)?;
            match scoreboard_delta::diff(Some((&old.hash, &old_board)), &hash, board, PATCH_BYTES)
                .map_err(encoding)?
            {
                Decision::Patch(delta) => (
                    delta.next.to_owned(),
                    Some(serde_json::to_string(&delta).map_err(encoding)?),
                ),
                Decision::Unchanged => return Ok(None),
                Decision::Reset { next } => (next.to_owned(), None),
            }
        }
        _ => (hash, None),
    };
    Ok(Some(ProposedTeamBaseline {
        expected_base,
        hash,
        head: serde_json::to_value(board).map_err(encoding)?,
        patch,
    }))
}

pub(crate) async fn updates(
    db: &PgPool,
    contest: Uuid,
    scope: Scope,
    hint: Option<Uuid>,
    known: &mut Option<String>,
) -> Result<Vec<ScoreboardUpdate>, Error> {
    if let Some(lease) = repo::claim(db, contest, hint).await? {
        publish(db, &lease, hint).await?;
    }
    match repo::load_scoped(db, contest, scope, known.as_deref()).await? {
        Replay::Missing => Ok(Vec::new()),
        Replay::Current { hash, patches } => {
            *known = Some(hash.clone());
            match patches {
                None => Ok(vec![ScoreboardUpdate::Reset { version: hash }]),
                Some(wire) => wire
                    .into_iter()
                    .map(|patch| {
                        Ok(ScoreboardUpdate::Patch {
                            patch: serde_json::from_str(&patch).map_err(encoding)?,
                        })
                    })
                    .collect(),
            }
        }
    }
}

pub(crate) async fn team_updates(
    db: &PgPool,
    contest: Uuid,
    team: Uuid,
    category: Option<Uuid>,
    hint: Option<Uuid>,
    known_base: &mut Option<String>,
    known_overlay: &mut Option<String>,
) -> Result<Option<TeamScoreboardUpdate>, Error> {
    if let Some(lease) = repo::claim(db, contest, hint).await? {
        publish(db, &lease, hint).await?;
    }
    let Some(replay) = repo::load_team(db, contest, team, category, known_base.as_deref()).await?
    else {
        return Ok(None);
    };
    let overlay_version = replay
        .overlay
        .as_ref()
        .map(|own| {
            scoreboard::team_overlay_version(contest, team, category, &replay.hash, &own.hash)
        })
        .transpose()?;
    if known_base.as_ref() == Some(&replay.hash) && *known_overlay == overlay_version {
        return Ok(None);
    }
    let baseline_from = known_base.replace(replay.hash.clone());
    *known_overlay = overlay_version.clone();
    let reset = || TeamScoreboardUpdate::Reset {
        baseline_version: replay.hash.clone(),
        overlay_version: overlay_version.clone(),
    };
    let (Some(baseline_from), Some(wire), Some(own), Some(version)) = (
        baseline_from,
        replay.patches,
        replay.overlay,
        overlay_version.as_ref(),
    ) else {
        return Ok(Some(reset()));
    };
    let pair = TeamScoreboardUpdate::Pair {
        baseline_from,
        baseline_version: replay.hash.clone(),
        baseline_patches: wire
            .into_iter()
            .map(|patch| serde_json::from_str(&patch))
            .collect::<Result<_, _>>()
            .map_err(encoding)?,
        overlay_version: version.clone(),
        overlay: serde_json::from_value(own.descriptor).map_err(encoding)?,
    };
    Ok(Some(
        if serde_json::to_vec(&pair).map_err(encoding)?.len() > PATCH_BYTES {
            reset()
        } else {
            pair
        },
    ))
}
