use chrono::{DateTime, Duration, Utc};
use contest::scoreboard::{calculate, Board, Problem, Rules, ScoringMode, Submission, Team, View};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::process::ExitCode;
use uuid::Uuid;

#[derive(Deserialize)]
struct Fixture {
    contest: String,
    team_count: usize,
    problem_labels: Vec<String>,
    duration_ms: i64,
    freeze_ms: i64,
    penalty_minutes: u64,
    verdict_rules: BTreeMap<String, (bool, bool)>,
    attempts: Vec<(usize, usize, i64, String)>,
    final_rows: Vec<(u32, u32, u64)>,
    frozen_rows: Vec<(u32, u32, u64)>,
    frozen_pending: Vec<Vec<u32>>,
}
fn id(index: usize) -> Uuid {
    Uuid::from_u128(index as u128 + 1)
}
fn check_board(board: &Board, expected: &[(u32, u32, u64)], kind: &str) -> usize {
    let mut wrong = 0;
    for row in &board.rows {
        let idx = row.team_id.as_u128() as usize - 1;
        let got = (row.rank.unwrap_or_default(), row.solved_count, row.penalty);
        if got != expected[idx] {
            if wrong < 12 {
                eprintln!(
                    "{kind} team {idx}: got {got:?}; expected {:?}",
                    expected[idx]
                );
            }
            wrong += 1;
        }
    }
    if board.rows.len() != expected.len() {
        eprintln!(
            "{kind} contains {} rows, expected {}",
            board.rows.len(),
            expected.len()
        );
        wrong += board.rows.len().abs_diff(expected.len());
    }
    println!("{kind}: {} score rows; {wrong} mismatches", expected.len());
    wrong
}

fn main() -> ExitCode {
    let fixture: Fixture = match std::env::args_os().nth(1) {
        Some(path) => {
            serde_json::from_reader(std::fs::File::open(path).expect("open replay fixture"))
                .expect("read replay fixture")
        }
        None => serde_json::from_str(include_str!("../nwerc2025-score-replay.json"))
            .expect("read embedded replay fixture"),
    };
    assert_eq!(fixture.team_count, fixture.final_rows.len());
    let origin = DateTime::<Utc>::UNIX_EPOCH;
    let end = origin + Duration::milliseconds(fixture.duration_ms);
    let rules = Rules {
        mode: ScoringMode::Icpc,
        start: origin,
        end: Some(end),
        freeze: Some(origin + Duration::milliseconds(fixture.freeze_ms)),
        unfreeze: None,
        excluded: vec![],
        penalty_minutes: fixture.penalty_minutes,
    };
    let teams: Vec<_> = (0..fixture.team_count)
        .map(|i| Team {
            id: id(i),
            name: format!("team {i:04}"),
            hidden: false,
            unofficial: false,
            affiliation: None,
            category: None,
        })
        .collect();
    let problems: Vec<_> = fixture
        .problem_labels
        .iter()
        .enumerate()
        .map(|(i, label)| Problem {
            id: id(i),
            label: label.clone(),
            points: 1,
        })
        .collect();
    let submissions: Vec<_> = fixture
        .attempts
        .iter()
        .enumerate()
        .map(|(i, (t, p, time, v))| {
            let (solved, penalty) = fixture
                .verdict_rules
                .get(v)
                .copied()
                .expect("missing captured verdict rule");
            // These are the native rules implemented for all verdicts present in the historical capture.
            assert_eq!(
                (solved, penalty),
                (
                    v == "AC",
                    matches!(v.as_str(), "WA" | "TLE" | "MLE" | "OLE" | "RTE")
                )
            );
            Submission {
                id: id(i),
                team: id(*t),
                problem: id(*p),
                time: origin + Duration::milliseconds(*time),
                verdict: Some(v.clone()),
                score: None,
            }
        })
        .collect();
    println!(
        "{}: {} submissions, {} teams, {} problems",
        fixture.contest,
        submissions.len(),
        teams.len(),
        problems.len()
    );
    let frozen = calculate(&rules, &teams, &problems, &submissions, View::Public, end);
    let final_board = calculate(&rules, &teams, &problems, &submissions, View::Jury, end);
    let mut wrong = check_board(&frozen, &fixture.frozen_rows, "frozen public")
        + check_board(&final_board, &fixture.final_rows, "organizer final");
    let mut pending_diff = 0;
    for row in &frozen.rows {
        let idx = row.team_id.as_u128() as usize - 1;
        for (j, c) in row.cells.iter().enumerate() {
            if c.pending != fixture.frozen_pending[idx][j] {
                if pending_diff < 12 {
                    eprintln!(
                        "frozen team {idx} problem {}: {} pending vs {}",
                        fixture.problem_labels[j], c.pending, fixture.frozen_pending[idx][j]
                    );
                }
                pending_diff += 1;
            }
        }
    }
    println!(
        "frozen public pending: {} cells; {pending_diff} mismatches",
        teams.len() * problems.len()
    );
    wrong += pending_diff;
    if wrong == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
