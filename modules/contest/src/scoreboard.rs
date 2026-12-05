use axum::{
    extract::{Path, Query, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Extension, Json, Router,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Row};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

use crate::{
    require,
    scoreboard_projection_repo::{Audience, Scope},
    setup::team_for,
    Error,
};
use identity::{AuthContext, Role};

#[path = "scoreboard_category_projection.rs"]
mod category_projection;

#[path = "scoreboard_team_overlay.rs"]
pub(crate) mod team_overlay;

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Interval {
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum View {
    Public,
    Team(Uuid),
    Jury,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScoringMode {
    Icpc,
    Ioi,
}
#[derive(Clone, Debug, Deserialize)]
pub struct Team {
    pub id: Uuid,
    pub name: String,
    pub hidden: bool,
    pub unofficial: bool,
    pub affiliation: Option<Uuid>,
    pub category: Option<Uuid>,
}
#[derive(Clone, Debug, Deserialize)]
pub struct Problem {
    pub id: Uuid,
    pub label: String,
    pub points: u32,
}
#[derive(Clone, Debug)]
pub struct Submission {
    pub id: Uuid,
    pub team: Uuid,
    pub problem: Uuid,
    pub time: DateTime<Utc>,
    pub verdict: Option<String>,
    pub score: Option<f64>,
}
#[derive(Clone, Debug)]
pub struct Rules {
    pub mode: ScoringMode,
    pub start: DateTime<Utc>,
    pub end: Option<DateTime<Utc>>,
    pub freeze: Option<DateTime<Utc>>,
    pub unfreeze: Option<DateTime<Utc>>,
    pub excluded: Vec<Interval>,
    pub penalty_minutes: u64,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Cell {
    pub attempts: u32,
    #[serde(skip)]
    penalty_attempts: u32,
    pub pending: u32,
    pub solved: bool,
    pub time: Option<u64>,
    pub score: f64,
    pub first_to_solve: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct BoardRow {
    pub rank: Option<u32>,
    pub team_id: Uuid,
    pub name: String,
    pub affiliation_id: Option<Uuid>,
    pub hidden: bool,
    pub unofficial: bool,
    pub solved_count: u32,
    pub points: f64,
    pub penalty: u64,
    pub cells: Vec<Cell>,
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Board {
    pub problems: Vec<BoardProblem>,
    pub rows: Vec<BoardRow>,
}
#[derive(Serialize, utoipa::ToSchema)]
struct TeamBoard {
    own_team_id: Uuid,
    problems: Vec<BoardProblem>,
    rows: Vec<BoardRow>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct BoardProblem {
    pub id: Uuid,
    pub label: String,
}

pub fn elapsed_minutes(start: DateTime<Utc>, end: DateTime<Utc>, removed: &[Interval]) -> u64 {
    if end <= start {
        return 0;
    }
    let mut intervals: Vec<_> = removed
        .iter()
        .filter_map(|r| {
            let a = r.start.max(start);
            let b = r.end.min(end);
            (a < b).then_some((a, b))
        })
        .collect();
    intervals.sort_unstable();
    let mut cursor = start;
    let mut excluded_ms = 0;
    for (a, b) in intervals {
        if cursor < b {
            excluded_ms += (b - cursor.max(a)).num_milliseconds();
            cursor = b;
        }
    }
    (((end - start).num_milliseconds() - excluded_ms).max(0) / 60_000) as u64
}

pub fn calculate(
    rules: &Rules,
    teams: &[Team],
    problems: &[Problem],
    submissions: &[Submission],
    view: View,
    now: DateTime<Utc>,
) -> Board {
    let mut submissions: Vec<_> = submissions.iter().collect();
    submissions.sort_unstable_by_key(|s| (s.time, s.id));
    calculate_ordered(
        rules,
        teams,
        problems,
        submissions
            .into_iter()
            .map(|s| (s.team, s.problem, s.time, s.verdict.as_deref(), s.score)),
        view,
        now,
    )
}

type ScoringAttempt<'a> = (Uuid, Uuid, DateTime<Utc>, Option<&'a str>, Option<f64>);
type StoredAttempt = (Uuid, Uuid, DateTime<Utc>, Option<String>, Option<f64>);

fn team_visible(team: &Team, view: View) -> bool {
    !team.hidden || view == View::Jury || view == View::Team(team.id)
}

fn accepted(verdict: &str) -> bool {
    matches!(verdict, "AC" | "accepted" | "correct")
}

struct ScoreWindow<'a> {
    rules: &'a Rules,
    now: DateTime<Utc>,
    frozen: bool,
}

impl<'a> ScoreWindow<'a> {
    fn new(rules: &'a Rules, now: DateTime<Utc>) -> Self {
        let frozen =
            rules.freeze.is_some_and(|f| now >= f) && rules.unfreeze.is_none_or(|u| now < u);
        Self { rules, now, frozen }
    }

    fn includes(&self, submitted: DateTime<Utc>) -> bool {
        submitted >= self.rules.start
            && self.rules.end.is_none_or(|e| submitted < e)
            && submitted <= self.now
    }

    fn shows_verdict(&self, submitted: DateTime<Utc>, team: Uuid, view: View) -> bool {
        !(self.frozen
            && self.rules.freeze.is_some_and(|f| submitted >= f)
            && view != View::Jury
            && view != View::Team(team))
    }
}

fn calculate_ordered<'a>(
    rules: &Rules,
    teams: &[Team],
    problems: &[Problem],
    attempts: impl IntoIterator<Item = ScoringAttempt<'a>>,
    view: View,
    now: DateTime<Utc>,
) -> Board {
    score_pass(
        rules,
        teams,
        problems,
        attempts.into_iter().enumerate(),
        view,
        now,
    )
    .board
}

struct ScorePass {
    board: Board,
    last_solve: HashMap<Uuid, u64>,
    firsts: Vec<Option<(usize, Uuid)>>,
}

fn score_pass<'a>(
    rules: &Rules,
    teams: &[Team],
    problems: &[Problem],
    attempts: impl IntoIterator<Item = (usize, ScoringAttempt<'a>)>,
    view: View,
    now: DateTime<Utc>,
) -> ScorePass {
    let mut rows: Vec<_> = teams
        .iter()
        .filter(|t| team_visible(t, view))
        .map(|t| BoardRow {
            rank: None,
            team_id: t.id,
            name: t.name.clone(),
            affiliation_id: t.affiliation,
            hidden: t.hidden,
            unofficial: t.unofficial,
            solved_count: 0,
            points: 0.,
            penalty: 0,
            cells: vec![Cell::default(); problems.len()],
        })
        .collect();
    let team_index: HashMap<_, _> = rows
        .iter()
        .enumerate()
        .map(|(i, r)| (r.team_id, i))
        .collect();
    let problem_index: HashMap<_, _> = problems
        .iter()
        .enumerate()
        .map(|(i, p)| (p.id, i))
        .collect();
    let mut firsts = vec![None; problems.len()];
    let window = ScoreWindow::new(rules, now);
    let mut last_solve = HashMap::new();
    for (ordinal, (team, problem, submitted, verdict, score)) in attempts {
        if !window.includes(submitted) {
            continue;
        }
        let (Some(&row), Some(&col)) = (team_index.get(&team), problem_index.get(&problem)) else {
            continue;
        };
        let row = &mut rows[row];
        let cell = &mut row.cells[col];
        if rules.mode == ScoringMode::Icpc && cell.solved {
            continue;
        }
        let Some(verdict) = verdict.filter(|_| window.shows_verdict(submitted, team, view)) else {
            cell.pending += 1;
            continue;
        };
        if rules.mode == ScoringMode::Ioi {
            cell.attempts += 1;
            let score = score.filter(|v| v.is_finite()).unwrap_or_default();
            if score > cell.score {
                let time = elapsed_minutes(rules.start, submitted, &rules.excluded);
                cell.score = score;
                cell.time = Some(time);
                last_solve.insert(team, time);
            }
            if !cell.solved && accepted(verdict) {
                cell.solved = true;
                row.solved_count += 1;
                if cell.time.is_none() {
                    cell.time = Some(elapsed_minutes(rules.start, submitted, &rules.excluded));
                }
                if !row.unofficial && firsts[col].is_none() {
                    cell.first_to_solve = true;
                    firsts[col] = Some((ordinal, team));
                }
            }
            continue;
        }
        if accepted(verdict) {
            let time = elapsed_minutes(rules.start, submitted, &rules.excluded);
            cell.solved = true;
            cell.time = Some(time);
            row.solved_count += 1;
            row.points += f64::from(problems[col].points);
            row.penalty += time + u64::from(cell.penalty_attempts) * rules.penalty_minutes;
            last_solve.insert(team, time);
            if !row.unofficial && firsts[col].is_none() {
                cell.first_to_solve = true;
                firsts[col] = Some((ordinal, team));
            }
            cell.attempts += 1;
        } else {
            cell.attempts += 1;
            if !matches!(
                verdict,
                "CE" | "compiler-error"
                    | "compiler_error"
                    | "compile-error"
                    | "compile_error"
                    | "JE"
                    | "judge-error"
                    | "internal-error"
            ) {
                cell.penalty_attempts += 1;
            }
        }
    }
    if rules.mode == ScoringMode::Ioi {
        for r in &mut rows {
            r.points = r.cells.iter().map(|c| c.score).sum();
        }
    }
    let key = |row: &BoardRow| {
        team_overlay::RankKey::from_row(row, last_solve.get(&row.team_id).copied())
    };
    let order = |a: &BoardRow, b: &BoardRow| key(a).cmp(key(b));
    rows.sort_by(|a, b| {
        order(a, b)
            .then(a.name.cmp(&b.name))
            .then(a.team_id.cmp(&b.team_id))
    });
    let mut count = 0;
    let mut last_official: Option<usize> = None;
    for i in 0..rows.len() {
        if rows[i].unofficial {
            continue;
        }
        count += 1;
        let rank = last_official
            .filter(|&p| order(&rows[p], &rows[i]).is_eq())
            .and_then(|p| rows[p].rank)
            .unwrap_or(count);
        rows[i].rank = Some(rank);
        last_official = Some(i);
    }
    let board = Board {
        problems: problems
            .iter()
            .map(|p| BoardProblem {
                id: p.id,
                label: p.label.clone(),
            })
            .collect(),
        rows,
    };
    ScorePass {
        board,
        last_solve,
        firsts,
    }
}

#[derive(Default, Deserialize)]
pub(crate) struct Filters {
    category: Option<Uuid>,
    affiliation: Option<Uuid>,
}

impl Filters {
    pub(crate) fn for_group(category: Option<Uuid>) -> Self {
        Self {
            category,
            affiliation: None,
        }
    }
}
pub(crate) async fn load(
    pool: &PgPool,
    contest: Uuid,
    view: View,
    filter: Filters,
    now: DateTime<Utc>,
) -> Result<Board, Error> {
    let access = match view {
        View::Public => BoardAccess::Public,
        View::Team(_) => BoardAccess::Started,
        View::Jury => BoardAccess::Staff,
    };
    load_projection(pool, contest, view, filter, now, access).await
}

/// The balloon route already authorized the operator for this contest. Use the
/// public scoring projection so the marker never includes hidden or frozen solves.
pub(crate) async fn balloon_first_solves(
    pool: &PgPool,
    contest: Uuid,
    now: DateTime<Utc>,
) -> Result<HashSet<(Uuid, Uuid)>, Error> {
    let input = scoring_input(pool, contest, now, BoardAccess::Staff, None).await?;
    Ok(first_solves_ordered(
        &input.rules,
        &input.teams,
        &input.problems,
        input.attempts(),
        now,
    ))
}

pub(crate) async fn balloon_first_solves_for(
    pool: &PgPool,
    contest: Uuid,
    problem_ids: &[Uuid],
    now: DateTime<Utc>,
) -> Result<HashSet<(Uuid, Uuid)>, Error> {
    if problem_ids.is_empty() {
        return Ok(HashSet::new());
    }
    let input = scoring_input(pool, contest, now, BoardAccess::Staff, Some(problem_ids)).await?;
    Ok(first_solves_ordered(
        &input.rules,
        &input.teams,
        &input.problems,
        input.attempts(),
        now,
    ))
}

fn first_solves_ordered<'a>(
    rules: &Rules,
    teams: &[Team],
    problems: &[Problem],
    attempts: impl IntoIterator<Item = ScoringAttempt<'a>>,
    now: DateTime<Utc>,
) -> HashSet<(Uuid, Uuid)> {
    let officials: HashSet<_> = teams
        .iter()
        .filter(|team| team_visible(team, View::Public) && !team.unofficial)
        .map(|team| team.id)
        .collect();
    let mut remaining: HashSet<_> = problems.iter().map(|p| p.id).collect();
    let mut winners = HashSet::new();
    let window = ScoreWindow::new(rules, now);
    for (team, problem, submitted, verdict, _) in attempts {
        if verdict.is_some_and(accepted)
            && window.includes(submitted)
            && window.shows_verdict(submitted, team, View::Public)
            && officials.contains(&team)
            && remaining.remove(&problem)
        {
            winners.insert((team, problem));
            if remaining.is_empty() {
                break;
            }
        }
    }
    winners
}

#[derive(Clone, Copy)]
enum BoardAccess {
    Staff,
    Started,
    Public,
}

#[derive(Deserialize)]
struct ProjectionInput {
    start_time: Option<DateTime<Utc>>,
    public_board_open: bool,
    team_board_open: bool,
    start_time_enabled: bool,
    end_time: Option<DateTime<Utc>>,
    freeze_time: Option<DateTime<Utc>>,
    unfreeze_time: Option<DateTime<Utc>>,
    scoring_mode: String,
    removed_intervals: Vec<Interval>,
    penalty_time: u64,
    teams: Vec<Team>,
    problems: Vec<Problem>,
}

// A header and typed attempt rows share one PostgreSQL statement snapshot.
// The header comes first even for a contest without any attempts.
const SCOREBOARD_PROJECTION: &str = r#"
WITH eligibility AS (
    SELECT c.*, (browsing_open AND start_time_enabled AND start_time<=$4) IS TRUE AS board_open
    FROM contests c WHERE id=$1
), scope AS MATERIALIZED (
    SELECT * FROM eligibility WHERE $2 OR (board_open AND (public OR NOT $3))
), input AS (
    SELECT 0 AS kind, jsonb_build_object(
        'start_time',c.start_time,'end_time',c.end_time,'freeze_time',c.freeze_time,
        'unfreeze_time',c.unfreeze_time,'scoring_mode',c.scoring_mode,
        'removed_intervals',c.removed_intervals,'penalty_time',c.penalty_time,
        'public_board_open',c.board_open AND c.public,'team_board_open',c.board_open,
        'start_time_enabled',c.start_time_enabled,
        'teams', COALESCE((
            SELECT jsonb_agg(jsonb_build_object(
                'id',t.id,'name',t.name,'affiliation',t.affiliation_id,'category',t.category_id,
                'hidden',COALESCE(g.hidden,false),'unofficial',COALESCE(g.unofficial,false)
            ))
            FROM teams t LEFT JOIN team_categories g ON g.id=t.category_id WHERE t.contest_id=c.id
        ), '[]'::jsonb),
        'problems', COALESCE((
            SELECT jsonb_agg(jsonb_build_object('id',p.problem_id,'label',p.short_name,'points',p.points)
                             ORDER BY p.ordinal,p.short_name)
            FROM contest_problems p WHERE p.contest_id=c.id
              AND ($5::uuid[] IS NULL OR p.problem_id=ANY($5))
        ), '[]'::jsonb)
    ) AS setup, NULL::uuid AS team_id, NULL::uuid AS problem_id, NULL::timestamptz AS submitted_at,
        NULL::text AS verdict, NULL::double precision AS score,
        NULL::uuid AS live_order, NULL::text AS source_order
    FROM scope c

    UNION ALL

    SELECT 1,NULL,s.team_id,s.problem_id,s.created_at,j.verdict,j.score::double precision,s.id,NULL
    FROM scope c JOIN submissions s ON s.contest_id=c.id
    LEFT JOIN judgings j ON j.id=s.active_judging_id
    WHERE c.history_source_contest_id IS NULL AND s.valid AND s.team_id IS NOT NULL
      AND ($5::uuid[] IS NULL OR s.problem_id=ANY($5))

    UNION ALL

    SELECT 1,NULL,s.team_id,s.problem_id,s.submitted_at,j.verdict,j.score,NULL,s.external_id COLLATE "C"
    FROM scope c JOIN judging_history_submissions s
        ON s.contest_id=c.id AND s.source_contest_id=c.history_source_contest_id
    LEFT JOIN judging_history_judgements j ON j.contest_id=s.contest_id
        AND j.source_contest_id=s.source_contest_id AND j.submission_id=s.external_id
        AND j.external_id=s.effective_judgement_id
    WHERE ($5::uuid[] IS NULL OR s.problem_id=ANY($5))
)
SELECT setup,team_id,problem_id,submitted_at,verdict,score FROM input
ORDER BY kind,submitted_at,live_order,source_order
"#;

struct ScoringInput {
    rules: Rules,
    public_board_open: bool,
    team_board_open: bool,
    start_clock: Option<DateTime<Utc>>,
    teams: Vec<Team>,
    problems: Vec<Problem>,
    attempts: Vec<StoredAttempt>,
}

impl ScoringInput {
    fn attempts(&self) -> impl Iterator<Item = ScoringAttempt<'_>> {
        self.attempts
            .iter()
            .map(|(team, problem, time, verdict, score)| {
                (*team, *problem, *time, verdict.as_deref(), *score)
            })
    }
}

async fn scoring_input(
    pool: &PgPool,
    contest: Uuid,
    now: DateTime<Utc>,
    access: BoardAccess,
    problem_ids: Option<&[Uuid]>,
) -> Result<ScoringInput, Error> {
    let mut data = sqlx::query(SCOREBOARD_PROJECTION)
        .bind(contest)
        .bind(matches!(access, BoardAccess::Staff))
        .bind(matches!(access, BoardAccess::Public))
        .bind(now)
        .bind(problem_ids)
        .fetch_all(pool)
        .await?
        .into_iter();
    let header = data.next().ok_or(sqlx::Error::RowNotFound)?;
    let sqlx::types::Json(input): sqlx::types::Json<ProjectionInput> = header.try_get("setup")?;
    let ProjectionInput {
        start_time,
        public_board_open,
        team_board_open,
        start_time_enabled,
        end_time,
        freeze_time,
        unfreeze_time,
        scoring_mode,
        removed_intervals,
        penalty_time,
        teams,
        problems,
    } = input;
    let rules = Rules {
        mode: if scoring_mode == "ioi" {
            ScoringMode::Ioi
        } else {
            ScoringMode::Icpc
        },
        start: start_time.unwrap_or(DateTime::<Utc>::MAX_UTC),
        end: end_time,
        freeze: freeze_time,
        unfreeze: unfreeze_time,
        excluded: removed_intervals,
        penalty_minutes: penalty_time,
    };
    let attempts = data
        .map(|row| -> Result<StoredAttempt, sqlx::Error> {
            Ok((
                row.try_get("team_id")?,
                row.try_get("problem_id")?,
                row.try_get("submitted_at")?,
                row.try_get("verdict")?,
                row.try_get("score")?,
            ))
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(ScoringInput {
        rules,
        public_board_open,
        team_board_open,
        start_clock: start_time.filter(|_| start_time_enabled),
        teams,
        problems,
        attempts,
    })
}

pub(crate) struct TeamLiveSnapshot {
    pub baseline: Board,
    pub overlays: Vec<(Uuid, Option<team_overlay::TeamOverlay>)>,
}

impl ScoringInput {
    fn team_projection<'a>(
        &'a self,
        viewers: &[Uuid],
        roster: &'a [Team],
        attempts: impl Iterator<Item = ScoringAttempt<'a>>,
        now: DateTime<Utc>,
    ) -> Option<TeamLiveSnapshot> {
        if viewers.is_empty() || !self.team_board_open {
            return None;
        }
        let context =
            team_overlay::Context::new(&self.rules, roster, &self.problems, attempts, now);
        let overlays = viewers
            .iter()
            .map(|&team| (team, context.for_team(team)))
            .collect();
        Some(TeamLiveSnapshot {
            baseline: context.baseline,
            overlays,
        })
    }
}

pub(crate) struct LiveBoardSnapshots {
    pub boards: Vec<(Scope, Option<Board>)>,
    pub team: Vec<(Option<Uuid>, Option<TeamLiveSnapshot>)>,
    pub next_clock_at: Option<DateTime<Utc>>,
}

/// One authoritative DB snapshot, shared across the requested live scopes.
pub(crate) async fn live_board_snapshots(
    db: &PgPool,
    contest: Uuid,
    now: DateTime<Utc>,
    scopes: &[Scope],
    team_scopes: &[(Option<Uuid>, Vec<Uuid>)],
) -> Result<LiveBoardSnapshots, Error> {
    let input = scoring_input(db, contest, now, BoardAccess::Staff, None).await?;
    let board = |view| {
        calculate_ordered(
            &input.rules,
            &input.teams,
            &input.problems,
            input.attempts(),
            view,
            now,
        )
    };
    let next_clock_at = [
        input.start_clock,
        input.rules.end,
        input.rules.freeze,
        input.rules.unfreeze,
    ]
    .into_iter()
    .flatten()
    .filter(|time| *time > now)
    .min();
    let requests = scopes
        .iter()
        .filter_map(|scope| {
            Some(category_projection::CategoryRequest {
                category: scope.category?,
                public: scope.audience == Audience::Public,
                jury: scope.audience == Audience::Jury,
            })
        })
        .collect::<Vec<_>>();
    let mut categories =
        category_projection::project_categories(&input, &requests, team_scopes, now);
    let boards = scopes
        .iter()
        .copied()
        .map(|scope| {
            let snapshot = match (scope.category, scope.audience) {
                (Some(id), Audience::Public) => categories
                    .get_mut(&id)
                    .and_then(|group| group.public.take()),
                (Some(id), Audience::Jury) => {
                    categories.get_mut(&id).and_then(|group| group.jury.take())
                }
                (None, Audience::Public) => input.public_board_open.then(|| board(View::Public)),
                (None, Audience::Jury) => Some(board(View::Jury)),
            };
            (scope, snapshot)
        })
        .collect();
    Ok(LiveBoardSnapshots {
        boards,
        team: team_scopes
            .iter()
            .map(|(category, viewers)| {
                let snapshot = match category {
                    Some(id) => categories.get_mut(id).and_then(|group| group.team.take()),
                    None => input.team_projection(viewers, &input.teams, input.attempts(), now),
                };
                (*category, snapshot)
            })
            .collect(),
        next_clock_at,
    })
}

async fn load_projection(
    pool: &PgPool,
    contest: Uuid,
    view: View,
    filter: Filters,
    now: DateTime<Utc>,
    access: BoardAccess,
) -> Result<Board, Error> {
    let input = scoring_input(pool, contest, now, access, None).await?;
    Ok(project_board(&input, view, filter, now))
}

fn project_board(input: &ScoringInput, view: View, filter: Filters, now: DateTime<Utc>) -> Board {
    let ranked_teams: Vec<_> = input
        .teams
        .iter()
        .filter(|t| filter.category.is_none_or(|g| t.category == Some(g)))
        .cloned()
        .collect();
    let mut board = calculate_ordered(
        &input.rules,
        &ranked_teams,
        &input.problems,
        input.attempts(),
        view,
        now,
    );
    if let Some(affiliation) = filter.affiliation {
        board
            .rows
            .retain(|row| row.affiliation_id == Some(affiliation));
    }
    board
}

/// The representation token is shared by authoritative GETs and derived deltas.
pub(crate) fn board_version(board: &Board) -> Result<String, Error> {
    content_version(board)
}

pub(crate) fn content_version<T: Serialize>(value: &T) -> Result<String, Error> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let bytes = serde_json::to_vec(value)
        .map_err(|_| Error(StatusCode::INTERNAL_SERVER_ERROR, "encode_error"))?;
    let mut h = DefaultHasher::new();
    bytes.hash(&mut h);
    Ok(format!("\"{:016x}\"", h.finish()))
}

#[utoipa::path(get, path="/api/contests/{id}/scoreboard", tag="contest", params(("id" = Uuid, Path), ("category" = Option<Uuid>, Query), ("affiliation" = Option<Uuid>, Query)), responses((status=200, description="Success", body=Board))) ]
async fn public_board(
    State(pool): State<PgPool>,
    Path(id): Path<Uuid>,
    Query(filter): Query<Filters>,
    headers: HeaderMap,
) -> Result<Response, Error> {
    let board = load(&pool, id, View::Public, filter, Utc::now()).await?;
    let etag = board_version(&board)?;
    let mut response = if headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|v| v.trim() == etag || v.trim() == "*"))
    {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        Json(board).into_response()
    };
    if let Ok(v) = HeaderValue::from_str(&etag) {
        response.headers_mut().insert(header::ETAG, v);
    }
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=5"),
    );
    Ok(response)
}

#[utoipa::path(get, path="/api/contests/{id}/scoreboard/team", tag="contest", params(("id" = Uuid, Path), ("category" = Option<Uuid>, Query), ("affiliation" = Option<Uuid>, Query)), responses((status=200, description="Success", body=TeamBoard))) ]
async fn team_board(
    State(db): State<PgPool>,
    Extension(auth): Extension<AuthContext>,
    Path(id): Path<Uuid>,
    Query(filter): Query<Filters>,
) -> Result<Response, Error> {
    let user = require(&auth, &[Role::Team])?;
    let team = team_for(&db, id, user).await?;
    let Board { problems, rows } = load(&db, id, View::Team(team), filter, Utc::now()).await?;
    Ok((
        [(header::CACHE_CONTROL, "private, no-store")],
        Json(TeamBoard {
            own_team_id: team,
            problems,
            rows,
        }),
    )
        .into_response())
}
#[derive(Serialize, utoipa::ToSchema)]
struct TeamProjection {
    baseline: Board,
    baseline_version: String,
    #[schema(required = true)]
    overlay: Option<team_overlay::TeamOverlay>,
    overlay_version: String,
}

#[derive(Deserialize)]
struct TeamProjectionQuery {
    category: Option<Uuid>,
}

pub(crate) fn team_overlay_version(
    contest: Uuid,
    team: Uuid,
    category: Option<Uuid>,
    base: &str,
    descriptor: &str,
) -> Result<String, Error> {
    match category {
        Some(category) => content_version(&(contest, team, category, base, descriptor)),
        None => content_version(&(contest, team, base, descriptor)),
    }
}

#[utoipa::path(get, path="/api/contests/{id}/scoreboard/team/projection", tag="contest",
    params(("id" = Uuid, Path), ("category" = Option<Uuid>, Query)),
    responses((status=200, description="Private team scoreboard and compact own row overlay", body=TeamProjection),
              (status=403, description="No team membership"), (status=404, description="Board closed")))]
async fn team_board_projection(
    State(db): State<PgPool>,
    Extension(auth): Extension<AuthContext>,
    Path(id): Path<Uuid>,
    Query(query): Query<TeamProjectionQuery>,
) -> Result<Response, Error> {
    let user = require(&auth, &[Role::Team])?;
    let team = team_for(&db, id, user).await?;
    let now = Utc::now();
    let input = scoring_input(&db, id, now, BoardAccess::Started, None).await?;
    let projection = match query.category {
        Some(category) => category_projection::project_categories(
            &input,
            &[],
            &[(Some(category), vec![team])],
            now,
        )
        .remove(&category)
        .and_then(|group| group.team),
        None => input.team_projection(&[team], &input.teams, input.attempts(), now),
    };
    let TeamLiveSnapshot {
        baseline,
        mut overlays,
    } = projection.ok_or(Error(StatusCode::NOT_FOUND, "not_found"))?;
    let (_, overlay) = overlays
        .pop()
        .ok_or(Error(StatusCode::FORBIDDEN, "team_not_in_contest"))?;
    let baseline_version = board_version(&baseline)?;
    let descriptor_hash = content_version(&overlay)?;
    let overlay_version = team_overlay_version(
        id,
        team,
        query.category,
        &baseline_version,
        &descriptor_hash,
    )?;
    Ok((
        [(header::CACHE_CONTROL, "private, no-store")],
        Json(TeamProjection {
            baseline,
            baseline_version,
            overlay,
            overlay_version,
        }),
    )
        .into_response())
}

#[derive(Deserialize)]
struct JuryBoardQuery {
    #[serde(flatten)]
    filter: Filters,
    #[serde(default)]
    public_preview: bool,
}
#[utoipa::path(get, path="/api/contests/{id}/scoreboard/jury", tag="contest", params(("id" = Uuid, Path), ("category" = Option<Uuid>, Query), ("affiliation" = Option<Uuid>, Query), ("public_preview" = Option<bool>, Query)), responses((status=200, description="Success", body=Board))) ]
async fn jury_board(
    State(db): State<PgPool>,
    Extension(auth): Extension<AuthContext>,
    Path(id): Path<Uuid>,
    Query(query): Query<JuryBoardQuery>,
) -> Result<Response, Error> {
    require(&auth, &[Role::Admin, Role::Jury])?;
    let (view, access) = if query.public_preview {
        (View::Public, BoardAccess::Started)
    } else {
        (View::Jury, BoardAccess::Staff)
    };
    let board = load_projection(&db, id, view, query.filter, Utc::now(), access).await?;
    let version = board_version(&board)?;
    let mut response =
        ([(header::CACHE_CONTROL, "private, no-store")], Json(board)).into_response();
    if let Ok(tag) = HeaderValue::from_str(&version) {
        response.headers_mut().insert(header::ETAG, tag);
    }
    Ok(response)
}
pub(crate) fn routes() -> Router<PgPool> {
    Router::new()
        .route("/api/contests/{id}/scoreboard", get(public_board))
        .route(
            "/api/contests/{id}/scoreboard/filters",
            get(available_filters),
        )
        .route("/api/contests/{id}/scoreboard/team", get(team_board))
        .route(
            "/api/contests/{id}/scoreboard/team/projection",
            get(team_board_projection),
        )
        .route("/api/contests/{id}/scoreboard/jury", get(jury_board))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, TimeZone};
    fn at(min: i64) -> DateTime<Utc> {
        Utc.timestamp_opt(0, 0).unwrap() + Duration::minutes(min)
    }
    #[test]
    fn overlapping_removed_intervals_count_once() {
        assert_eq!(
            elapsed_minutes(
                at(0),
                at(60),
                &[
                    Interval {
                        start: at(-5),
                        end: at(10)
                    },
                    Interval {
                        start: at(5),
                        end: at(15)
                    },
                    Interval {
                        start: at(45),
                        end: at(85)
                    }
                ]
            ),
            30
        );
    }
    #[test]
    fn hidden_team_metadata_follows_scoreboard_visibility() {
        let t = Team {
            id: Uuid::from_u128(1),
            name: "Hidden official team".into(),
            hidden: true,
            unofficial: false,
            category: None,
            affiliation: None,
        };
        let rules = Rules {
            mode: ScoringMode::Icpc,
            start: at(0),
            end: None,
            freeze: None,
            unfreeze: None,
            excluded: vec![],
            penalty_minutes: 20,
        };
        let teams = [t];
        assert!(calculate(&rules, &teams, &[], &[], View::Public, at(1))
            .rows
            .is_empty());
        let jury = calculate(&rules, &teams, &[], &[], View::Jury, at(1));
        assert!(jury.rows[0].hidden && !jury.rows[0].unofficial);
        let own = calculate(&rules, &teams, &[], &[], View::Team(teams[0].id), at(1));
        assert!(own.rows[0].hidden);
    }
    #[test]
    fn sparse_public_first_solves_match_the_full_board_in_source_order() {
        let [a, b, hidden, guest, p, q, outside, omitted] =
            std::array::from_fn::<_, 8, _>(|i| Uuid::from_u128(i as u128 + 1));
        let teams = [
            (a, false, false),
            (b, false, false),
            (hidden, true, false),
            (guest, false, true),
        ]
        .map(|(id, hidden, unofficial)| Team {
            id,
            name: id.to_string(),
            hidden,
            unofficial,
            category: None,
            affiliation: None,
        });
        let problems = [p, q, outside].map(|id| Problem {
            id,
            label: id.to_string(),
            points: 1,
        });
        // Among tied solve times, B's submission occurs first in the source projection.
        let attempts = [
            (a, outside, at(0), Some("AC"), None),
            (hidden, p, at(11), Some("AC"), None),
            (guest, p, at(12), Some("correct"), None),
            (a, omitted, at(13), Some("AC"), None),
            (a, p, at(14), Some("WA"), Some(100.0)),
            (b, p, at(18), Some("accepted"), None),
            (a, p, at(18), Some("AC"), None),
            (a, q, at(30), Some("AC"), None),
            (b, outside, at(60), Some("AC"), None),
        ];
        for mode in [ScoringMode::Icpc, ScoringMode::Ioi] {
            let rules = Rules {
                mode,
                start: at(10),
                end: Some(at(60)),
                freeze: Some(at(30)),
                unfreeze: Some(at(70)),
                excluded: vec![],
                penalty_minutes: 20,
            };
            for (now, expected) in [
                (at(20), HashSet::from([(b, p)])),
                (at(40), HashSet::from([(b, p)])),
                (at(70), HashSet::from([(b, p), (a, q)])),
            ] {
                let winners = first_solves_ordered(&rules, &teams, &problems, attempts, now);
                let board =
                    calculate_ordered(&rules, &teams, &problems, attempts, View::Public, now);
                let mut full = HashSet::new();
                for row in &board.rows {
                    for (cell, problem) in row.cells.iter().zip(&board.problems) {
                        if cell.first_to_solve {
                            full.insert((row.team_id, problem.id));
                        }
                    }
                }
                assert_eq!(winners, expected);
                assert_eq!(winners, full);
            }
        }
    }

    #[test]
    fn affiliation_only_matches_authoritative_global_order_and_membership_delta() {
        use crate::scoreboard_delta::{diff, Decision};
        use serde_json::to_value;

        let [first, mover, last, hidden, selected, other, problem] =
            std::array::from_fn::<_, 7, _>(|i| Uuid::from_u128(i as u128 + 1));
        let mut input = ScoringInput {
            rules: Rules {
                mode: ScoringMode::Icpc,
                start: at(0),
                end: None,
                freeze: None,
                unfreeze: None,
                excluded: vec![],
                penalty_minutes: 20,
            },
            public_board_open: true,
            team_board_open: true,
            start_clock: Some(at(0)),
            teams: [
                (first, other),
                (mover, other),
                (last, selected),
                (hidden, selected),
            ]
            .into_iter()
            .map(|(id, affiliation)| Team {
                id,
                name: id.to_string(),
                hidden: id == hidden,
                unofficial: false,
                category: None,
                affiliation: Some(affiliation),
            })
            .collect(),
            problems: vec![Problem {
                id: problem,
                label: "A".into(),
                points: 1,
            }],
            attempts: [(hidden, 1), (first, 2), (mover, 3), (last, 4)]
                .into_iter()
                .map(|(team, time)| (team, problem, at(time), Some("AC".to_owned()), None))
                .collect(),
        };
        let filter = || Filters {
            affiliation: Some(selected),
            category: None,
        };
        for (view, global_rank) in [(View::Public, 3), (View::Jury, 4)] {
            let before = project_board(&input, view, Filters::default(), at(5));
            let authoritative = project_board(&input, view, filter(), at(5));
            let expected = before
                .rows
                .iter()
                .filter(|row| row.affiliation_id == Some(selected))
                .collect::<Vec<_>>();
            assert_eq!(
                to_value(&authoritative.rows).unwrap(),
                to_value(expected).unwrap()
            );
            let last_row = authoritative
                .rows
                .iter()
                .find(|row| row.team_id == last)
                .unwrap();
            assert_eq!(last_row.rank, Some(global_rank));
            assert!(!last_row.cells[0].first_to_solve);
            assert_eq!(
                authoritative.rows.iter().any(|row| row.team_id == hidden),
                view == View::Jury
            );

            input.teams[1].affiliation = Some(selected);
            let after = project_board(&input, view, Filters::default(), at(5));
            let filtered = project_board(&input, view, filter(), at(5));
            let base = board_version(&before).unwrap();
            let version = board_version(&after).unwrap();
            assert_ne!(base, version);
            let Decision::Patch(delta) =
                diff(Some((&base, &before)), &version, &after, 4096).unwrap()
            else {
                panic!("affiliation-only move must change the shared projection");
            };
            assert!(delta.placement.is_none());
            assert!(delta.remove.is_empty());
            assert_eq!(delta.upserts.len(), 1);
            assert_eq!(delta.upserts[0].team_id, mover);
            assert_eq!(delta.upserts[0].affiliation_id, Some(selected));

            let mut patched = before;
            patched
                .rows
                .iter_mut()
                .find(|row| row.team_id == mover)
                .unwrap()
                .clone_from(delta.upserts[0]);
            patched
                .rows
                .retain(|row| row.affiliation_id == Some(selected));
            assert_eq!(to_value(patched).unwrap(), to_value(filtered).unwrap());
            input.teams[1].affiliation = Some(other);
        }
    }

    #[test]
    fn freeze_separates_views_and_ce_has_no_penalty() {
        let a = Uuid::from_u128(1);
        let b = Uuid::from_u128(2);
        let p = Uuid::from_u128(3);
        let teams = [
            Team {
                id: a,
                name: "A".into(),
                hidden: false,
                unofficial: false,
                affiliation: None,
                category: None,
            },
            Team {
                id: b,
                name: "B".into(),
                hidden: false,
                unofficial: false,
                affiliation: None,
                category: None,
            },
        ];
        let problems = [Problem {
            id: p,
            label: "A".into(),
            points: 2,
        }];
        let rules = Rules {
            mode: ScoringMode::Icpc,
            start: at(0),
            end: Some(at(120)),
            freeze: Some(at(50)),
            unfreeze: Some(at(150)),
            excluded: vec![],
            penalty_minutes: 20,
        };
        let sub = |id, team, t, v: &str| Submission {
            id: Uuid::from_u128(id),
            team,
            problem: p,
            time: at(t),
            verdict: Some(v.into()),
            score: None,
        };
        let input = [
            sub(1, a, 30, "CE"),
            sub(2, a, 40, "WA"),
            sub(3, b, 52, "AC"),
            sub(4, a, 55, "AC"),
        ];
        let public = calculate(&rules, &teams, &problems, &input, View::Public, at(60));
        assert!(public
            .rows
            .iter()
            .all(|r| r.points == 0. && r.cells[0].pending == 1));
        let team = calculate(&rules, &teams, &problems, &input, View::Team(a), at(60));
        assert_eq!(team.rows[0].penalty, 75);
        assert_eq!(team.rows[0].cells[0].attempts, 3);
        assert_eq!(team.rows[0].points, 2.);
        let jury = calculate(&rules, &teams, &problems, &input, View::Jury, at(60));
        assert_eq!(jury.rows[0].team_id, b);
        assert!(jury.rows[0].cells[0].first_to_solve);

        let before_thaw = calculate(&rules, &teams, &problems, &input, View::Public, at(149));
        assert!(before_thaw
            .rows
            .iter()
            .all(|r| r.solved_count == 0 && r.cells[0].pending == 1));
        let at_thaw = calculate(&rules, &teams, &problems, &input, View::Public, at(150));
        assert_eq!(
            at_thaw
                .rows
                .iter()
                .map(|r| (
                    r.team_id,
                    r.rank,
                    r.solved_count,
                    r.penalty,
                    r.cells[0].pending
                ))
                .collect::<Vec<_>>(),
            [(b, Some(1), 1, 52, 0), (a, Some(2), 1, 75, 0)]
        );
    }
}

#[derive(Serialize, utoipa::ToSchema)]
struct AvailableFilters {
    categories: Vec<FilterOption>,
    affiliations: Vec<FilterOption>,
}
#[derive(Serialize, utoipa::ToSchema)]
struct FilterOption {
    id: Uuid,
    name: String,
}
#[utoipa::path(get,path="/api/contests/{id}/scoreboard/filters",tag="contest",params(("id"=Uuid,Path)),responses((status=200,description="Available score filters",body=AvailableFilters)))]
async fn available_filters(
    State(db): State<PgPool>,
    Extension(auth): Extension<AuthContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<AvailableFilters>, Error> {
    let jury = auth.has(Role::Jury) || auth.has(Role::Admin);
    let visible:bool=sqlx::query_scalar("SELECT EXISTS(SELECT FROM contests c WHERE c.id=$1 AND ($2 OR (c.browsing_open AND c.start_time_enabled AND c.start_time<=now() AND (c.public OR EXISTS(SELECT FROM teams t WHERE t.contest_id=c.id AND t.user_id=$3)))))")
        .bind(id).bind(jury).bind(auth.user_id).fetch_one(&db).await?;
    if !visible {
        return Err(Error(StatusCode::NOT_FOUND, "not_found"));
    }
    let group:Vec<(Uuid,String)>=sqlx::query_as("SELECT id,name FROM team_categories WHERE contest_id=$1 AND ($2 OR NOT hidden) ORDER BY name,id")
        .bind(id).bind(jury).fetch_all(&db).await?;
    let org: Vec<(Uuid, String)> =
        sqlx::query_as("SELECT id,name FROM affiliations WHERE contest_id=$1 ORDER BY name,id")
            .bind(id)
            .fetch_all(&db)
            .await?;
    let convert = |(id, name)| FilterOption { id, name };
    Ok(Json(AvailableFilters {
        categories: group.into_iter().map(convert).collect(),
        affiliations: org.into_iter().map(convert).collect(),
    }))
}
