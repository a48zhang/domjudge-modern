//! Batch category projections from the scorer's one ordered authoritative input.
use super::{
    calculate_ordered, team_visible, Board, ScoringAttempt, ScoringInput, Team, TeamLiveSnapshot,
    View,
};
use chrono::{DateTime, Utc};
use std::collections::{BTreeMap, HashMap};
use uuid::Uuid;

#[derive(Clone, Copy)]
pub(super) struct CategoryRequest {
    pub category: Uuid,
    pub public: bool,
    pub jury: bool,
}

pub(super) struct CategoryBoards {
    pub public: Option<Board>,
    pub jury: Option<Board>,
    pub team: Option<TeamLiveSnapshot>,
}

#[derive(Default)]
struct Bucket<'a> {
    public: bool,
    jury: bool,
    viewers: &'a [Uuid],
    teams: Vec<Team>,
    attempts: Vec<ScoringAttempt<'a>>,
}

/// Assign roster rows and already-ordered attempts once. Disjoint buckets preserve the
/// source tie-break order while using the same scorer as an individual category GET.
pub(super) fn project_categories(
    input: &ScoringInput,
    requests: &[CategoryRequest],
    team_scopes: &[(Option<Uuid>, Vec<Uuid>)],
    now: DateTime<Utc>,
) -> BTreeMap<Uuid, CategoryBoards> {
    if requests.is_empty() && !team_scopes.iter().any(|(category, _)| category.is_some()) {
        return BTreeMap::new();
    }
    let mut indices = HashMap::new();
    let mut buckets = Vec::<(Uuid, Bucket<'_>)>::new();
    for &request in requests {
        let index = *indices.entry(request.category).or_insert_with(|| {
            let index = buckets.len();
            buckets.push((request.category, Bucket::default()));
            index
        });
        let bucket = &mut buckets[index].1;
        bucket.public |= request.public && input.public_board_open;
        bucket.jury |= request.jury;
    }

    if input.team_board_open {
        for (category, viewers) in team_scopes {
            if let Some(category) = category {
                let index = *indices.entry(*category).or_insert_with(|| {
                    let index = buckets.len();
                    buckets.push((*category, Bucket::default()));
                    index
                });
                buckets[index].1.viewers = viewers;
            }
        }
    }

    let mut members = HashMap::new();
    for team in &input.teams {
        if let Some(&index) = team.category.as_ref().and_then(|id| indices.get(id)) {
            let bucket = &mut buckets[index].1;
            if bucket.jury
                || !bucket.viewers.is_empty()
                || (bucket.public && team_visible(team, View::Public))
            {
                members.insert(team.id, index);
                bucket.teams.push(team.clone());
            }
        }
    }
    for attempt in input.attempts() {
        if let Some(&index) = members.get(&attempt.0) {
            buckets[index].1.attempts.push(attempt);
        }
    }

    buckets
        .into_iter()
        .map(|(id, bucket)| {
            let score = |view| {
                calculate_ordered(
                    &input.rules,
                    &bucket.teams,
                    &input.problems,
                    bucket.attempts.iter().copied(),
                    view,
                    now,
                )
            };
            let team = input.team_projection(
                bucket.viewers,
                &bucket.teams,
                bucket.attempts.iter().copied(),
                now,
            );
            (
                id,
                CategoryBoards {
                    public: bucket.public.then(|| match &team {
                        Some(board) => board.baseline.clone(),
                        None => score(View::Public),
                    }),
                    jury: bucket.jury.then(|| score(View::Jury)),
                    team,
                },
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::{project_board, Filters, Problem, Rules, ScoringMode};
    use super::*;
    use chrono::{Duration, TimeZone};

    #[test]
    fn category_batch_matches_get_with_hidden_winners_and_ordered_tied_attempts() {
        let [a, b, hidden, d, omitted_team, x, y, omitted, p] =
            std::array::from_fn::<_, 9, _>(|i| Uuid::from_u128(i as u128 + 1));
        let at = |minute| Utc.timestamp_opt(0, 0).unwrap() + Duration::minutes(minute);
        let mut input = ScoringInput {
            rules: Rules {
                mode: ScoringMode::Icpc,
                start: at(0),
                end: None,
                freeze: Some(at(10)),
                unfreeze: Some(at(20)),
                excluded: vec![],
                penalty_minutes: 20,
            },
            public_board_open: true,
            team_board_open: true,
            start_clock: Some(at(0)),
            teams: [(a, x), (b, x), (hidden, x), (d, y), (omitted_team, omitted)]
                .into_iter()
                .map(|(id, category)| Team {
                    id,
                    name: id.to_string(),
                    hidden: id == hidden,
                    unofficial: false,
                    affiliation: None,
                    category: Some(category),
                })
                .collect(),
            problems: vec![Problem {
                id: p,
                label: "A".into(),
                points: 1,
            }],
            // B precedes A at the tied source timestamp even though display tie order is A then B.
            attempts: [(omitted_team, 1), (hidden, 2), (b, 3), (a, 3), (d, 11)]
                .into_iter()
                .map(|(team, time)| (team, p, at(time), Some("AC".into()), None))
                .collect(),
        };
        let requests = [
            CategoryRequest {
                category: x,
                public: true,
                jury: false,
            },
            CategoryRequest {
                category: y,
                public: true,
                jury: false,
            },
            CategoryRequest {
                category: x,
                public: false,
                jury: true,
            },
        ];
        let team_scopes = [(Some(x), vec![hidden, d]), (Some(y), vec![d, a])];
        for now in [at(15), at(21)] {
            let batch = project_categories(&input, &requests, &team_scopes, now);
            assert_eq!(batch.keys().copied().collect::<Vec<_>>(), vec![x, y]);
            for (category, view, actual) in [
                (x, View::Public, batch[&x].public.as_ref().unwrap()),
                (x, View::Jury, batch[&x].jury.as_ref().unwrap()),
                (y, View::Public, batch[&y].public.as_ref().unwrap()),
            ] {
                let authoritative =
                    project_board(&input, view, Filters::for_group(Some(category)), now);
                assert_eq!(
                    serde_json::to_vec(actual).unwrap(),
                    serde_json::to_vec(&authoritative).unwrap()
                );
            }
            let public = batch[&x].public.as_ref().unwrap();
            assert_eq!(public.rows[0].team_id, a);
            assert_eq!(public.rows[1].team_id, b);
            assert_eq!(public.rows[0].rank, public.rows[1].rank);
            assert!(public.rows[1].cells[0].first_to_solve);
            let jury = batch[&x].jury.as_ref().unwrap();
            assert_eq!(jury.rows[0].team_id, hidden);
            assert!(jury.rows[0].cells[0].first_to_solve);
            for (category, inside, outside) in [(x, hidden, d), (y, d, a)] {
                let team = batch[&category].team.as_ref().unwrap();
                assert_eq!(team.overlays[1].0, outside);
                assert!(team.overlays[1].1.is_none());
                let oracle = |viewer| {
                    project_board(
                        &input,
                        View::Team(viewer),
                        Filters::for_group(Some(category)),
                        now,
                    )
                };
                let json = |board: &Board| serde_json::to_value(board).unwrap();
                assert_eq!(json(&team.baseline), json(&oracle(outside)));
                let (who, overlay) = &team.overlays[0];
                assert_eq!(*who, inside);
                let overlay = overlay.as_ref().unwrap();
                let mut rendered = team.baseline.clone();
                for &(row, column) in &overlay.clear_firsts {
                    rendered.rows[row].cells[column].first_to_solve = false;
                }
                if let Some(shift) = &overlay.shift {
                    for row in &mut rendered.rows[shift.from..shift.to] {
                        row.rank = row
                            .rank
                            .map(|rank| rank.checked_add_signed(shift.by.into()).unwrap());
                    }
                }
                if let Some(remove) = overlay.remove {
                    rendered.rows.remove(remove);
                }
                rendered.rows.insert(overlay.insert, overlay.own.clone());
                assert_eq!(json(&rendered), json(&oracle(inside)));
            }
            assert!(batch[&y].jury.is_none());
        }
        input.public_board_open = false;
        let closed = project_categories(&input, &requests, &team_scopes, at(15));
        assert!(closed[&x].public.is_none());
        assert!(closed[&x].jury.is_some());
        assert!(closed[&x].team.is_some());
        input.team_board_open = false;
        let closed = project_categories(&input, &requests, &team_scopes, at(15));
        assert!(closed[&x].team.is_none());
    }
}
