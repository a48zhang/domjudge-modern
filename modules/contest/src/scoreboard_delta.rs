//! Difference between authoritative snapshots of the same scoreboard scope.
use crate::scoreboard::{Board, BoardRow, Cell};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

#[derive(Debug)]
pub(crate) enum Decision<'a> {
    Unchanged,
    Reset { next: &'a str },
    Patch(Delta<'a>),
}

#[derive(Debug, Serialize)]
pub(crate) struct Delta<'a> {
    pub base: &'a str,
    pub next: &'a str,
    pub upserts: Vec<&'a BoardRow>,
    pub remove: Vec<Uuid>,
    /// Complete display order and rank, including unranked rows. Omitted when both are unchanged.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub placement: Option<Vec<(Uuid, Option<u32>)>>,
}

// Rank is projected independently in placement. Cell's internal penalty counter is not a wire field.
fn same_row(a: &BoardRow, b: &BoardRow) -> bool {
    a.team_id == b.team_id
        && a.name == b.name
        && a.affiliation_id == b.affiliation_id
        && a.hidden == b.hidden
        && a.unofficial == b.unofficial
        && a.solved_count == b.solved_count
        && a.points == b.points
        && a.penalty == b.penalty
        && a.cells.len() == b.cells.len()
        && a.cells.iter().zip(&b.cells).all(|(a, b)| same_cell(a, b))
}

fn same_cell(a: &Cell, b: &Cell) -> bool {
    a.attempts == b.attempts
        && a.pending == b.pending
        && a.solved == b.solved
        && a.time == b.time
        && a.score == b.score
        && a.first_to_solve == b.first_to_solve
}

/// Compare two authoritative snapshots. The caller owns version identity and the audience scope.
/// The byte budget applies to the serialized delta, exclusive of its transport envelope.
pub(crate) fn diff<'a>(
    base: Option<(&'a str, &Board)>,
    next_version: &'a str,
    next: &'a Board,
    byte_budget: usize,
) -> Result<Decision<'a>, serde_json::Error> {
    let reset = || Decision::Reset { next: next_version };
    let Some((base, previous)) = base else {
        return Ok(reset());
    };
    if previous.problems != next.problems {
        return Ok(reset());
    }

    let previous_rows: HashMap<_, _> = previous.rows.iter().map(|row| (row.team_id, row)).collect();
    let next_ids: HashSet<_> = next.rows.iter().map(|row| row.team_id).collect();
    let upserts = next
        .rows
        .iter()
        .filter(|row| {
            previous_rows
                .get(&row.team_id)
                .is_none_or(|old| !same_row(old, row))
        })
        .collect::<Vec<_>>();
    let remove = previous
        .rows
        .iter()
        .filter(|row| !next_ids.contains(&row.team_id))
        .map(|row| row.team_id)
        .collect::<Vec<_>>();

    let place = |row: &BoardRow| (row.team_id, row.rank);
    let placement = previous
        .rows
        .iter()
        .map(place)
        .ne(next.rows.iter().map(place))
        .then(|| next.rows.iter().map(place).collect());
    if upserts.is_empty() && remove.is_empty() && placement.is_none() {
        return Ok(Decision::Unchanged);
    }
    let patch = Delta {
        base,
        next: next_version,
        upserts,
        remove,
        placement,
    };
    if serde_json::to_vec(&patch)?.len() > byte_budget {
        return Ok(reset());
    }
    Ok(Decision::Patch(patch))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scoreboard::BoardProblem;
    use serde_json::{json, to_value};

    fn row(id: u128, rank: Option<u32>, first: bool) -> BoardRow {
        let id = Uuid::from_u128(id);
        let mut cell = Cell::default();
        cell.first_to_solve = first;
        BoardRow {
            rank,
            team_id: id,
            name: id.to_string(),
            affiliation_id: None,
            hidden: false,
            unofficial: rank.is_none(),
            solved_count: 1,
            points: 1.0,
            penalty: 42,
            cells: vec![cell],
        }
    }

    #[test]
    fn applies_exact_order_rank_and_first_solve_or_requests_reset() {
        let before = Board {
            problems: vec![BoardProblem {
                id: Uuid::from_u128(99),
                label: "A".into(),
            }],
            rows: vec![
                row(1, Some(1), true),
                row(2, Some(2), false),
                row(3, Some(3), false),
                row(4, None, false),
                row(5, None, false),
                row(6, Some(4), false),
            ],
        };
        let after = Board {
            problems: before.problems.clone(),
            rows: vec![
                row(2, Some(1), true),
                row(1, Some(1), false),
                row(3, Some(1), false),
                row(5, None, false),
                row(4, None, false),
                row(7, Some(4), false),
            ],
        };
        let Decision::Patch(delta) = diff(Some(("v1", &before)), "v2", &after, 4096).unwrap()
        else {
            panic!("changed board requires a patch");
        };
        assert_eq!((delta.base, delta.next), ("v1", "v2"));
        assert_eq!(delta.remove, [Uuid::from_u128(6)]);
        assert_eq!(
            delta
                .upserts
                .iter()
                .map(|row| row.team_id.as_u128())
                .collect::<Vec<_>>(),
            [2, 1, 7]
        );
        let mut rows: HashMap<_, _> = before
            .rows
            .iter()
            .map(|row| (row.team_id, to_value(row).unwrap()))
            .collect();
        for id in &delta.remove {
            rows.remove(id);
        }
        for row in &delta.upserts {
            rows.insert(row.team_id, to_value(row).unwrap());
        }
        let restored = delta
            .placement
            .unwrap()
            .into_iter()
            .map(|(id, rank)| {
                let mut row = rows.remove(&id).unwrap();
                row["rank"] = json!(rank);
                row
            })
            .collect::<Vec<_>>();
        assert_eq!(json!(restored), json!(after.rows));

        assert!(matches!(
            diff(Some(("v1", &before)), "v1b", &before, 4096).unwrap(),
            Decision::Unchanged
        ));
        assert!(matches!(
            diff(Some(("v1", &before)), "v2", &after, 1).unwrap(),
            Decision::Reset { next: "v2" }
        ));
        assert!(matches!(
            diff(None, "v2", &after, 4096).unwrap(),
            Decision::Reset { next: "v2" }
        ));
        let mut structural = after;
        structural.problems[0].label = "Renamed".into();
        assert!(matches!(
            diff(Some(("v2", &before)), "v3", &structural, 4096).unwrap(),
            Decision::Reset { next: "v3" }
        ));
    }
}
