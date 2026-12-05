//! Staff view of immutable reference sources joined to their effective judging.
use crate::api::{App, Error, NOT_FOUND, jury_actor};
use crate::reference_messages::{MessageExpectation, by_testcase};
use axum::{
    Extension, Json,
    extract::{Path, State},
    http::StatusCode,
};
use identity::AuthContext;
use object_store::path::Path as ObjectPath;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use uuid::Uuid;

#[derive(Deserialize)]
struct Manifest {
    #[serde(default)]
    reference_submissions: Vec<Reference>,
}

#[derive(Deserialize)]
struct Reference {
    path: String,
    expected_verdicts: Vec<String>,
    expected_score: Option<ScoreRange>,
    #[serde(default)]
    testcase_expectations: Vec<CaseExpectation>,
    #[serde(default)]
    group_score_expectations: Vec<GroupScoreExpectation>,
    #[serde(default)]
    message_expectations: Vec<MessageExpectation>,
    #[serde(default)]
    unverified_expectations: Vec<UnverifiedExpectation>,
}

#[derive(Clone, Copy, Deserialize, Serialize, utoipa::ToSchema)]
pub(crate) struct ScoreRange {
    min: f64,
    max: f64,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "UPPERCASE")]
pub(crate) enum CaseVerdict {
    Ac,
    Wa,
    Tle,
    Rte,
}

#[derive(Deserialize)]
struct CaseExpectation {
    scope: Option<String>,
    testcase_ids: Vec<String>,
    permitted: Option<Vec<CaseVerdict>>,
    required: Option<Vec<CaseVerdict>>,
}

#[derive(Deserialize, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum UnverifiedKind {
    GroupScore,
    JudgeMessage,
}

#[derive(Deserialize, Serialize, utoipa::ToSchema)]
pub(crate) struct UnverifiedExpectation {
    scope: Option<String>,
    kind: UnverifiedKind,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct CaseVerification {
    scope: Option<String>,
    testcase_count: usize,
    permitted: Option<Vec<CaseVerdict>>,
    required: Option<Vec<CaseVerdict>>,
    disposition: Disposition,
}

#[derive(Deserialize)]
struct GroupScoreExpectation {
    scope: String,
    groups: Vec<String>,
    expected_score: ScoreRange,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct GroupScoreVerification {
    scope: String,
    group: Option<String>,
    expected_score: ScoreRange,
    actual_score: Option<f64>,
    disposition: Disposition,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct MessageVerification {
    scope: Option<String>,
    testcase_count: usize,
    disposition: Disposition,
}

#[derive(Deserialize)]
struct Outcome {
    path: String,
    submission_id: Uuid,
    judging_id: Option<Uuid>,
    status: Option<String>,
    verdict: Option<String>,
    score: Option<f64>,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Disposition {
    Match,
    Mismatch,
    Pending,
    Unavailable,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct ReferenceResult {
    path: String,
    expected_verdicts: Vec<String>,
    submission_id: Option<Uuid>,
    actual_verdict: Option<String>,
    expected_score: Option<ScoreRange>,
    actual_score: Option<f64>,
    testcase_expectations: Vec<CaseVerification>,
    group_score_expectations: Vec<GroupScoreVerification>,
    message_expectations: Vec<MessageVerification>,
    unverified_expectations: Vec<UnverifiedExpectation>,
    disposition: Disposition,
}

// DOMjudge 9.0.2 SubmissionService::PROBLEM_RESULT_REMAP and worker verdict codes.
fn expected_code(label: &str) -> &str {
    match label {
        "CORRECT" | "ACCEPTED" => "AC",
        "WRONG-ANSWER" | "WRONG_ANSWER" => "WA",
        "TIMELIMIT" | "TIME-LIMIT" | "TIME-LIMIT-EXCEEDED" | "TIME_LIMIT_EXCEEDED" => "TLE",
        "RUN-ERROR" | "RUNTIME-ERROR" | "RUN_TIME_ERROR" => "RTE",
        "MEMORY-LIMIT" | "MEMORY-LIMIT-EXCEEDED" => "MLE",
        "OUTPUT-LIMIT" | "OUTPUT-LIMIT-EXCEEDED" | "OUTPUT_LIMIT" => "OLE",
        "COMPILER-ERROR" | "COMPILE-ERROR" | "COMPILER_ERROR" => "CE",
        "JUDGE-ERROR" | "INTERNAL-ERROR" => "JE",
        _ => label,
    }
}

#[utoipa::path(
    get, path = "/api/judging/problems/{problem_id}/versions/{version_id}/references",
    params(("problem_id" = Uuid, Path), ("version_id" = Uuid, Path)),
    responses(
        (status = 200, description = "Reference results for the immutable problem version", body = [ReferenceResult]),
        (status = 403, description = "Jury or administrator required"),
        (status = 404, description = "Problem version not found"),
        (status = 503, description = "Problem manifest unavailable")
    ),
    tag = "judging"
)]
pub(crate) async fn list(
    State(app): State<App>,
    Extension(auth): Extension<AuthContext>,
    Path((problem, version)): Path<(Uuid, Uuid)>,
) -> Result<Json<Vec<ReferenceResult>>, Error> {
    jury_actor(&auth)?;
    let (hash, sqlx::types::Json(outcomes)) =
        sqlx::query_as::<_, (String, sqlx::types::Json<Vec<Outcome>>)>(
            r#"SELECT v.manifest_hash, COALESCE((
                 SELECT jsonb_agg(jsonb_build_object(
                     'path', s.reference_path, 'submission_id', s.id,
                     'judging_id', j.id, 'status', j.status, 'verdict', j.verdict, 'score', j.score))
                 FROM submissions s
                 LEFT JOIN judgings j ON j.id=s.active_judging_id
                 WHERE s.problem_version_id=v.id AND s.scope_type='reference'
                   AND s.reference_path IS NOT NULL
               ), '[]'::jsonb)
               FROM problem_versions v WHERE v.id=$2 AND v.problem_id=$1"#,
        )
        .bind(problem)
        .bind(version)
        .fetch_optional(&app.pool)
        .await?
        .ok_or(NOT_FOUND)?;

    const UNAVAILABLE: Error = Error(
        StatusCode::SERVICE_UNAVAILABLE,
        "problem_manifest_unavailable",
    );
    let bytes = app
        .store
        .as_ref()
        .ok_or(UNAVAILABLE)?
        .get(&ObjectPath::from(format!("blobs/sha256/{hash}")))
        .await
        .map_err(|_| UNAVAILABLE)?
        .bytes()
        .await
        .map_err(|_| UNAVAILABLE)?;
    let manifest: Manifest = serde_json::from_slice(&bytes).map_err(|_| {
        Error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "invalid_problem_manifest",
        )
    })?;
    let mut outcomes: HashMap<_, _> = outcomes
        .into_iter()
        .map(|row| (row.path.clone(), row))
        .collect();

    // Select only case IDs required for explicit scopes, from the exact
    // effective judging IDs captured in the first read. Do not reread active
    // pointers if a rejudge applies concurrently.
    let mut selection = Vec::new();
    let mut score_selection = Vec::new();
    for reference in &manifest.reference_submissions {
        let Some(outcome) = outcomes
            .get(&reference.path)
            .filter(|o| o.status.as_deref() == Some("done"))
        else {
            continue;
        };
        let Some(judging_id) = outcome.judging_id else {
            continue;
        };
        if outcome.score.is_some() {
            let groups: BTreeSet<_> = reference
                .group_score_expectations
                .iter()
                .flat_map(|expectation| expectation.groups.iter().map(String::as_str))
                .collect();
            if !groups.is_empty() {
                score_selection.push(serde_json::json!({"judging_id":judging_id,"groups":groups}));
            }
        }
        let testcase_ids: BTreeSet<_> = reference
            .testcase_expectations
            .iter()
            .flat_map(|expectation| expectation.testcase_ids.iter().map(String::as_str))
            .chain(
                reference
                    .message_expectations
                    .iter()
                    .flat_map(|rule| rule.testcase_ids.iter().map(String::as_str)),
            )
            .collect();
        if !testcase_ids.is_empty() {
            selection.push(
                serde_json::json!({"judging_id":judging_id,"testcase_ids":testcase_ids,
                "message_evidence":!reference.message_expectations.is_empty()}),
            );
        }
    }
    let mut runs: HashMap<Uuid, HashMap<String, CaseVerdict>> = HashMap::new();
    let mut messages: HashMap<Uuid, HashMap<String, Vec<bool>>> = HashMap::new();
    if !selection.is_empty() {
        type RunEvidence = (Uuid, String, String, Option<sqlx::types::Json<Vec<bool>>>);
        let observed: Vec<RunEvidence> = sqlx::query_as(
            r#"SELECT r.judging_id,r.testcase_id,r.verdict,q.result->'judge_message_matches'
               FROM runs r
               JOIN jsonb_to_recordset($1::jsonb) s(judging_id uuid,testcase_ids text[],message_evidence bool)
                 ON r.judging_id=s.judging_id AND r.testcase_id=ANY(s.testcase_ids)
               LEFT JOIN judge_tasks q ON s.message_evidence AND q.id=r.task_id"#,
        )
        .bind(serde_json::json!(selection))
        .fetch_all(&app.pool)
        .await?;
        for (judging_id, testcase_id, verdict, evidence) in observed {
            if let Some(sqlx::types::Json(evidence)) = evidence {
                messages
                    .entry(judging_id)
                    .or_default()
                    .insert(testcase_id.clone(), evidence);
            }
            if let Some(class) = case_verdict(&verdict) {
                runs.entry(judging_id)
                    .or_default()
                    .insert(testcase_id, class);
            }
        }
    }

    let mut group_scores: HashMap<Uuid, HashMap<String, f64>> = HashMap::new();
    if !score_selection.is_empty() {
        // Same aggregate used by completion. The root's score is already
        // persisted. Never derive or default a score for an unscored outcome.
        let observed: Vec<(Uuid, String, Option<f64>)> = sqlx::query_as(
            r#"
            SELECT j.id,g.group_id,CASE WHEN g.group_id='data/secret' THEN j.score
                    ELSE scoring_group_value(j.id,g.group_id,j.score_config) END
            FROM jsonb_to_recordset($1::jsonb) s(judging_id uuid,groups text[])
            JOIN judgings j ON j.id=s.judging_id
            CROSS JOIN LATERAL unnest(s.groups) g(group_id)
            WHERE j.status='done' AND j.score IS NOT NULL
              AND (g.group_id='data/secret' OR j.score_config ? g.group_id)
        "#,
        )
        .bind(serde_json::json!(score_selection))
        .fetch_all(&app.pool)
        .await?;
        for (judging, group, score) in observed {
            if let Some(score) = score {
                group_scores
                    .entry(judging)
                    .or_default()
                    .insert(group, score);
            }
        }
    }

    Ok(Json(
        manifest
            .reference_submissions
            .into_iter()
            .map(|reference| {
                let outcome = outcomes.remove(&reference.path);
                let status = outcome.as_ref().and_then(|row| row.status.as_deref());
                let terminal = outcome
                    .as_ref()
                    .filter(|row| row.status.as_deref() == Some("done"));
                let actual_verdict = terminal.and_then(|row| row.verdict.clone());
                let actual_score = terminal.and_then(|row| row.score);
                let terminal_runs = terminal
                    .and_then(|row| row.judging_id)
                    .and_then(|id| runs.get(&id));
                let cases: Vec<_> = reference
                    .testcase_expectations
                    .iter()
                    .map(|expectation| CaseVerification {
                        scope: expectation.scope.clone(),
                        testcase_count: expectation.testcase_ids.len(),
                        permitted: expectation.permitted.clone(),
                        required: expectation.required.clone(),
                        disposition: match status {
                            Some("pending" | "running") => Disposition::Pending,
                            Some("done") => verify_cases(expectation, terminal_runs),
                            _ => Disposition::Unavailable,
                        },
                    })
                    .collect();

                let observed = terminal
                    .and_then(|row| row.judging_id)
                    .and_then(|id| group_scores.get(&id));
                let mut groups = Vec::new();
                for expected in &reference.group_score_expectations {
                    if expected.groups.is_empty() {
                        groups.push(GroupScoreVerification {
                            scope: expected.scope.clone(),
                            group: None,
                            expected_score: expected.expected_score,
                            actual_score: None,
                            disposition: Disposition::Unavailable,
                        });
                    }
                    for group in &expected.groups {
                        let actual = observed.and_then(|scores| scores.get(group).copied());
                        let disposition = match (status, actual) {
                            (Some("pending" | "running"), _) => Disposition::Pending,
                            (Some("done"), Some(score))
                                if (expected.expected_score.min..=expected.expected_score.max)
                                    .contains(&score) =>
                            {
                                Disposition::Match
                            }
                            (Some("done"), Some(_)) => Disposition::Mismatch,
                            _ => Disposition::Unavailable,
                        };
                        groups.push(GroupScoreVerification {
                            scope: expected.scope.clone(),
                            group: Some(group.clone()),
                            expected_score: expected.expected_score,
                            actual_score: actual,
                            disposition,
                        });
                    }
                }

                let messages = verify_messages(
                    &reference.message_expectations,
                    terminal
                        .and_then(|row| row.judging_id)
                        .and_then(|id| messages.get(&id)),
                    status,
                );
                let base = match (status, actual_verdict.as_deref()) {
                    (Some("pending" | "running"), _) => Disposition::Pending,
                    (Some("done"), Some(verdict)) => {
                        if !reference.expected_verdicts.is_empty()
                            && !reference
                                .expected_verdicts
                                .iter()
                                .any(|v| expected_code(v) == verdict)
                        {
                            Disposition::Mismatch
                        } else {
                            match (reference.expected_score, actual_score) {
                                (None, _) => Disposition::Match,
                                (Some(range), Some(score))
                                    if (range.min..=range.max).contains(&score) =>
                                {
                                    Disposition::Match
                                }
                                (Some(_), Some(_)) => Disposition::Mismatch,
                                (Some(_), None) => Disposition::Unavailable,
                            }
                        }
                    }
                    _ => Disposition::Unavailable,
                };
                let disposition = if base == Disposition::Mismatch
                    || cases.iter().any(|c| c.disposition == Disposition::Mismatch)
                    || groups
                        .iter()
                        .any(|g| g.disposition == Disposition::Mismatch)
                    || messages
                        .iter()
                        .any(|m| m.disposition == Disposition::Mismatch)
                {
                    Disposition::Mismatch
                } else if base == Disposition::Pending {
                    Disposition::Pending
                } else if base == Disposition::Unavailable
                    || cases
                        .iter()
                        .any(|c| c.disposition == Disposition::Unavailable)
                    || groups
                        .iter()
                        .any(|g| g.disposition == Disposition::Unavailable)
                    || messages
                        .iter()
                        .any(|m| m.disposition == Disposition::Unavailable)
                    || !reference.unverified_expectations.is_empty()
                {
                    Disposition::Unavailable
                } else {
                    Disposition::Match
                };
                ReferenceResult {
                    path: reference.path,
                    expected_verdicts: reference.expected_verdicts,
                    submission_id: outcome.map(|row| row.submission_id),
                    expected_score: reference.expected_score,
                    actual_score,
                    actual_verdict,
                    testcase_expectations: cases,
                    group_score_expectations: groups,
                    message_expectations: messages,
                    unverified_expectations: reference.unverified_expectations,
                    disposition,
                }
            })
            .collect(),
    ))
}

fn case_verdict(actual: &str) -> Option<CaseVerdict> {
    match actual {
        "AC" => Some(CaseVerdict::Ac),
        "WA" | "OLE" => Some(CaseVerdict::Wa),
        "TLE" => Some(CaseVerdict::Tle),
        "RTE" | "MLE" => Some(CaseVerdict::Rte),
        _ => None,
    }
}

fn verify_cases(
    rule: &CaseExpectation,
    runs: Option<&HashMap<String, CaseVerdict>>,
) -> Disposition {
    if rule.testcase_ids.is_empty() {
        return Disposition::Unavailable;
    }
    let mut missing = false;
    let mut witnessed = false;
    for id in &rule.testcase_ids {
        let Some(actual) = runs.and_then(|rows| rows.get(id)) else {
            missing = true;
            continue;
        };
        if rule
            .permitted
            .as_ref()
            .is_some_and(|list| !list.contains(actual))
        {
            return Disposition::Mismatch;
        }
        witnessed |= rule
            .required
            .as_ref()
            .is_some_and(|list| list.contains(actual));
    }
    if missing && (rule.permitted.is_some() || rule.required.is_some() && !witnessed) {
        Disposition::Unavailable
    } else if rule.required.is_some() && !witnessed {
        Disposition::Mismatch
    } else {
        Disposition::Match
    }
}

fn verify_messages(
    rules: &[MessageExpectation],
    evidence: Option<&HashMap<String, Vec<bool>>>,
    status: Option<&str>,
) -> Vec<MessageVerification> {
    let mut seen = vec![(0, false); rules.len()];
    if let Some(evidence) = evidence {
        for (case, probes) in by_testcase(rules) {
            let Some(values) = evidence
                .get(case)
                .filter(|values| values.len() == probes.len())
            else {
                continue;
            };
            for ((index, _), matched) in probes.into_iter().zip(values) {
                seen[index].0 += 1;
                seen[index].1 |= *matched;
            }
        }
    }
    rules
        .iter()
        .zip(seen)
        .map(|(rule, (count, matched))| {
            let disposition = match status {
                Some("pending" | "running") => Disposition::Pending,
                Some("done") if matched => Disposition::Match,
                Some("done") if count > 0 && count == rule.testcase_ids.len() => {
                    Disposition::Mismatch
                }
                _ => Disposition::Unavailable,
            };
            MessageVerification {
                scope: rule.scope.clone(),
                testcase_count: rule.testcase_ids.len(),
                disposition,
            }
        })
        .collect()
}
