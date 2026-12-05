//! Internal overlay over one public-shape scoreboard. Gate/cache the contest
//! cohort externally; this module receives the already scoped own team ID.
use super::{score_pass, Board, BoardRow, Problem, Rules, ScoringAttempt, View};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::{cmp::Ordering, collections::HashMap};
use uuid::Uuid;

#[derive(Clone, Copy)]
pub(crate) struct RankKey {
    points: f64,
    penalty: u64,
    last: Option<u64>,
}

impl RankKey {
    pub(super) fn from_row(row: &BoardRow, last: Option<u64>) -> Self {
        Self {
            points: row.points,
            penalty: row.penalty,
            last,
        }
    }

    pub(super) fn cmp(self, other: Self) -> Ordering {
        other
            .points
            .total_cmp(&self.points)
            .then(self.penalty.cmp(&other.penalty))
            .then(self.last.cmp(&other.last))
    }
}

pub(crate) struct Context<'a> {
    pub(crate) baseline: Board,
    rules: &'a Rules,
    teams: HashMap<Uuid, &'a super::Team>,
    problems: &'a [Problem],
    now: DateTime<Utc>,
    indices: HashMap<Uuid, usize>,
    keys: Vec<RankKey>,
    official: Vec<RankKey>,
    firsts: Vec<Option<(usize, Uuid)>>,
    attempts: HashMap<Uuid, Vec<(usize, ScoringAttempt<'a>)>>,
}

#[derive(Clone, Debug, Deserialize, Serialize, utoipa::ToSchema)]
pub(crate) struct RankShift {
    /// Inclusive, zero-based index in the original baseline.
    pub(crate) from: usize,
    /// Exclusive index in the original baseline.
    pub(crate) to: usize,
    /// Add this to existing non-null ranks within the interval.
    pub(crate) by: i8,
}

#[derive(Clone, Debug, Deserialize, Serialize, utoipa::ToSchema)]
pub(crate) struct TeamOverlay {
    /// Index in the original baseline; null for a hidden own team.
    pub(crate) remove: Option<usize>,
    /// Index in the baseline after removal.
    pub(crate) insert: usize,
    pub(crate) own: BoardRow,
    pub(crate) shift: Option<RankShift>,
    /// Original baseline row and problem indices; own markers are in own.cells.
    pub(crate) clear_firsts: Vec<(usize, usize)>,
}

impl<'a> Context<'a> {
    pub(crate) fn new(
        rules: &'a Rules,
        teams: &'a [super::Team],
        problems: &'a [Problem],
        attempts: impl Iterator<Item = ScoringAttempt<'a>>,
        now: DateTime<Utc>,
    ) -> Self {
        let mut by_team = HashMap::<_, Vec<_>>::new();
        let pass = score_pass(
            rules,
            teams,
            problems,
            attempts.enumerate().inspect(|&(ordinal, attempt)| {
                by_team
                    .entry(attempt.0)
                    .or_default()
                    .push((ordinal, attempt));
            }),
            View::Public,
            now,
        );
        let keys: Vec<_> = pass
            .board
            .rows
            .iter()
            .map(|r| RankKey::from_row(r, pass.last_solve.get(&r.team_id).copied()))
            .collect();
        let indices = pass
            .board
            .rows
            .iter()
            .enumerate()
            .map(|(i, r)| (r.team_id, i))
            .collect();
        let official = pass
            .board
            .rows
            .iter()
            .zip(&keys)
            .filter_map(|(r, k)| (!r.unofficial).then_some(*k))
            .collect();
        Self {
            baseline: pass.board,
            rules,
            teams: teams.iter().map(|t| (t.id, t)).collect(),
            problems,
            now,
            indices,
            keys,
            official,
            firsts: pass.firsts,
            attempts: by_team,
        }
    }

    pub(crate) fn for_team(&self, team: Uuid) -> Option<TeamOverlay> {
        let entry = *self.teams.get(&team)?;
        let pass = score_pass(
            self.rules,
            std::slice::from_ref(entry),
            self.problems,
            self.attempts.get(&team).into_iter().flatten().copied(),
            View::Team(team),
            self.now,
        );
        let mut own = pass.board.rows.into_iter().next()?;
        let key = RankKey::from_row(&own, pass.last_solve.get(&team).copied());
        let remove = self.indices.get(&team).copied();
        let old_official = remove
            .filter(|i| !self.baseline.rows[*i].unofficial)
            .map(|i| self.keys[i]);
        let new_official = (!own.unofficial).then_some(key);
        own.rank = new_official.map(|key| {
            let better = self
                .official
                .partition_point(|other| other.cmp(key).is_lt());
            (better + 1 - usize::from(old_official.is_some_and(|old| old.cmp(key).is_lt()))) as u32
        });

        let insertion = self
            .baseline
            .rows
            .binary_search_by(|row| {
                self.keys[self.indices[&row.team_id]]
                    .cmp(key)
                    .then(row.name.cmp(&own.name))
                    .then(row.team_id.cmp(&team))
            })
            .unwrap_or_else(|i| i);
        let insert = insertion - usize::from(remove.is_some_and(|i| i < insertion));

        // Removing an official team decrements all strictly worse ranks;
        // insertion increments them. Only the interval between the two
        // thresholds survives cancellation, including for tied groups.
        let first_worse = |own: Option<RankKey>| {
            own.map_or(self.keys.len(), |own| {
                self.keys.partition_point(|other| !own.cmp(*other).is_lt())
            })
        };
        let (old, new) = (first_worse(old_official), first_worse(new_official));
        let shift = (old != new).then(|| RankShift {
            from: old.min(new),
            to: old.max(new),
            by: if new < old { 1 } else { -1 },
        });

        let mut clear_firsts = Vec::new();
        for (i, (cell, first)) in own.cells.iter_mut().zip(pass.firsts).enumerate() {
            cell.first_to_solve = first.is_some_and(|(ordinal, _)| {
                self.firsts[i].is_none_or(|(other, holder)| holder == team || ordinal < other)
            });
            if cell.first_to_solve {
                if let Some((_, holder)) = self.firsts[i].filter(|(_, holder)| *holder != team) {
                    clear_firsts.push((self.indices[&holder], i));
                }
            }
        }
        Some(TeamOverlay {
            remove,
            insert,
            own,
            shift,
            clear_firsts,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scoreboard::{calculate_ordered, ScoringMode, Team};
    use chrono::TimeZone;

    fn at(minute: i64) -> DateTime<Utc> {
        Utc.timestamp_opt(minute * 60, 0).unwrap()
    }

    #[test]
    fn exact_team_overlays_for_frozen_hidden_unofficial_and_ioi_rows() {
        let teams: Vec<_> = ["A", "B", "C", "D", "E"]
            .iter()
            .enumerate()
            .map(|(i, name)| Team {
                id: Uuid::from_u128(i as u128 + 1),
                name: (*name).into(),
                hidden: i == 2,
                unofficial: i == 3,
                affiliation: None,
                category: None,
            })
            .collect();
        let problems = [
            Problem {
                id: Uuid::from_u128(11),
                label: "P".into(),
                points: 100,
            },
            Problem {
                id: Uuid::from_u128(12),
                label: "Q".into(),
                points: 100,
            },
        ];
        let mk = |team: usize, problem: usize, minute, verdict, score| {
            (
                teams[team].id,
                problems[problem].id,
                at(minute),
                verdict,
                score,
            )
        };
        // The hidden team's pre-freeze solve wins the stable equal-time order
        // only on its own board. Unofficial D is never a first-solve candidate.
        let attempts = [
            mk(3, 0, 1, Some("AC"), Some(50.)),
            mk(2, 0, 2, Some("AC"), Some(50.)),
            mk(1, 0, 2, Some("AC"), Some(50.)),
            mk(0, 0, 2, Some("WA"), Some(50.)),
            mk(0, 1, 4, Some("AC"), Some(0.)), // not an IOI improvement
            mk(0, 0, 5, Some("AC"), Some(50.)), // frozen in baseline
            mk(1, 1, 6, Some("AC"), Some(0.)),
        ];
        for mode in [ScoringMode::Icpc, ScoringMode::Ioi] {
            let rules = Rules {
                mode,
                start: at(0),
                end: None,
                freeze: Some(at(5)),
                unfreeze: Some(at(10)),
                excluded: vec![],
                penalty_minutes: 20,
            };
            for now in [at(7), at(11)] {
                let ctx = Context::new(&rules, &teams, &problems, attempts.into_iter(), now);
                for team in &teams {
                    let wire = serde_json::to_value(ctx.for_team(team.id).unwrap()).unwrap();
                    let overlay: TeamOverlay = serde_json::from_value(wire).unwrap();
                    let mut actual = ctx.baseline.clone();
                    // Independently check the wire interval against the exact
                    // pairwise rank contribution for each original official row.
                    let pass = score_pass(
                        &rules,
                        std::slice::from_ref(team),
                        &problems,
                        ctx.attempts.get(&team.id).into_iter().flatten().copied(),
                        View::Team(team.id),
                        now,
                    );
                    let own_key =
                        RankKey::from_row(&overlay.own, pass.last_solve.get(&team.id).copied());
                    for (i, row) in actual.rows.iter_mut().enumerate() {
                        let Some(rank) = row.rank else { continue };
                        if Some(i) == overlay.remove {
                            continue;
                        }
                        let key = ctx.keys[i];
                        let independent = i8::from(!team.unofficial && own_key.cmp(key).is_lt())
                            - i8::from(overlay.remove.is_some_and(|j| {
                                !ctx.baseline.rows[j].unofficial && ctx.keys[j].cmp(key).is_lt()
                            }));
                        let wire_shift = overlay
                            .shift
                            .as_ref()
                            .filter(|shift| (shift.from..shift.to).contains(&i))
                            .map_or(0, |shift| shift.by);
                        assert_eq!(wire_shift, independent);
                        row.rank = Some(rank.checked_add_signed(i32::from(wire_shift)).unwrap());
                    }
                    for (row, column) in overlay.clear_firsts {
                        actual.rows[row].cells[column].first_to_solve = false;
                    }
                    if let Some(index) = overlay.remove {
                        actual.rows.remove(index);
                    }
                    actual.rows.insert(overlay.insert, overlay.own);
                    let expected = calculate_ordered(
                        &rules,
                        &teams,
                        &problems,
                        attempts,
                        View::Team(team.id),
                        now,
                    );
                    assert_eq!(
                        serde_json::to_value(actual).unwrap(),
                        serde_json::to_value(expected).unwrap(),
                        "{mode:?} {now} {}",
                        team.name
                    );
                }
            }
        }
    }
}
