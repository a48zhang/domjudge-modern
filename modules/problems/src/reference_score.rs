//! 2025-09 example-submission score and testcase verdict expectations.
use crate::logic::Error;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub struct ScoreRange {
    pub min: f64,
    pub max: f64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct GroupScoreExpectation {
    pub scope: String,
    pub groups: Vec<String>,
    pub expected_score: ScoreRange,
}

impl GroupScoreExpectation {
    pub fn refresh(&mut self, declared_groups: &[&str]) -> Result<(), Error> {
        let selector = selector_regex(&self.scope)?;
        self.groups = selected_groups(&selector, declared_groups);
        Ok(())
    }
}

fn selected_groups(selector: &Regex, declared_groups: &[&str]) -> Vec<String> {
    declared_groups
        .iter()
        .copied()
        .filter(|group| selector.is_match(group.strip_prefix("data/").unwrap_or(group)))
        .map(str::to_owned)
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum CaseVerdict {
    Ac,
    Wa,
    Tle,
    Rte,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CaseExpectation {
    pub scope: Option<String>,
    pub testcase_ids: Vec<String>,
    pub permitted: Option<Vec<CaseVerdict>>,
    pub required: Option<Vec<CaseVerdict>>,
}

impl CaseExpectation {
    pub(crate) fn predefined(category: &str, testcase_ids: &[&str]) -> Option<Self> {
        use CaseVerdict::{Ac, Rte, Tle, Wa};
        const ANY: &[CaseVerdict] = &[Ac, Wa, Tle, Rte];
        let (permitted, required): (&[CaseVerdict], &[CaseVerdict]) = match category {
            "accepted" => (&[Ac], ANY),
            "rejected" => (ANY, &[Rte, Tle, Wa]),
            "wrong_answer" => (&[Ac, Wa], &[Wa]),
            "time_limit_exceeded" => (&[Ac, Tle], &[Tle]),
            "run_time_error" => (&[Ac, Rte], &[Rte]),
            "brute_force" => (&[Ac, Rte, Tle], &[Rte, Tle]),
            _ => return None,
        };
        Some(Self {
            scope: None,
            testcase_ids: selected_case_ids(None, testcase_ids),
            permitted: Some(permitted.to_vec()),
            required: Some(required.to_vec()),
        })
    }

    pub fn refresh(&mut self, testcase_ids: &[&str]) -> Result<(), Error> {
        let selector = self.scope.as_deref().map(selector_regex).transpose()?;
        self.testcase_ids = selected_case_ids(selector.as_ref(), testcase_ids);
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct MessageExpectation {
    pub scope: Option<String>,
    pub testcase_ids: Vec<String>,
    pub needle: String,
}

impl MessageExpectation {
    pub fn refresh(&mut self, testcase_ids: &[&str]) -> Result<(), Error> {
        let selector = self.scope.as_deref().map(selector_regex).transpose()?;
        self.testcase_ids = selected_case_ids(selector.as_ref(), testcase_ids);
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UnverifiedKind {
    GroupScore,
    JudgeMessage,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct UnverifiedExpectation {
    pub scope: Option<String>,
    pub kind: UnverifiedKind,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Threshold {
    Exact(f64),
    Range([f64; 2]),
}

#[derive(Default, Deserialize)]
struct VerdictRule {
    permitted: Option<Vec<CaseVerdict>>,
    required: Option<Vec<CaseVerdict>>,
}

impl VerdictRule {
    fn any(&self) -> bool {
        self.permitted.is_some() || self.required.is_some()
    }
    fn resolve(&self, scope: Option<String>, testcase_ids: Vec<String>) -> CaseExpectation {
        CaseExpectation {
            scope,
            testcase_ids,
            permitted: self.permitted.clone(),
            required: self.required.clone(),
        }
    }
}

#[derive(Deserialize)]
struct Rule {
    language: Option<String>,
    main_file: Option<String>,
    score: Option<Threshold>,
    judge_message: Option<String>,
    permitted: Option<Vec<CaseVerdict>>,
    required: Option<Vec<CaseVerdict>>,
    #[serde(flatten)]
    details: BTreeMap<String, serde_yaml::Value>,
}

struct ScopeRule {
    scope: String,
    selector: Regex,
    verdicts: VerdictRule,
    group_score: Option<ScoreRange>,
    judge_message: Option<String>,
}

struct CompiledRule {
    submission_selector: Regex,
    language: Option<String>,
    main_file: Option<String>,
    score: Option<ScoreRange>,
    verdicts: VerdictRule,
    judge_message: Option<String>,
    scopes: Vec<ScopeRule>,
}

#[derive(Default)]
pub(crate) struct Expectations {
    pub language: Option<String>,
    pub main_file: Option<String>,
    pub score: Option<ScoreRange>,
    pub cases: Vec<CaseExpectation>,
    pub group_scores: Vec<GroupScoreExpectation>,
    pub messages: Vec<MessageExpectation>,
}

#[derive(Default)]
pub(crate) struct ReferenceRules(Vec<CompiledRule>);

impl ReferenceRules {
    pub fn parse(source: &[u8]) -> Result<Self, Error> {
        let rules: Option<BTreeMap<String, Rule>> = serde_yaml::from_slice(source)?;
        let mut out = Vec::new();
        for (selector, rule) in rules.into_iter().flatten() {
            let score = rule
                .score
                .map(|score| score_range(score, &selector))
                .transpose()?;
            let mut scopes = Vec::new();
            for (scope, value) in rule.details {
                let Some(mapping) = value.as_mapping() else {
                    continue;
                };
                let group_score = mapping
                    .get("score")
                    .filter(|v| !v.is_null())
                    .map(|v| -> Result<_, Error> {
                        score_range(
                            serde_yaml::from_value(v.clone())?,
                            &format!("{selector}: {scope}"),
                        )
                    })
                    .transpose()?;
                let judge_message = mapping
                    .get("judge_message")
                    .filter(|v| !v.is_null())
                    .map(|v| serde_yaml::from_value::<String>(v.clone()))
                    .transpose()?;
                if group_score.is_none()
                    && judge_message.is_none()
                    && !mapping.contains_key("permitted")
                    && !mapping.contains_key("required")
                {
                    continue;
                }
                let verdicts: VerdictRule = serde_yaml::from_value(value)?;
                scopes.push(ScopeRule {
                    selector: selector_regex(&scope)?,
                    scope,
                    verdicts,
                    group_score,
                    judge_message,
                });
            }
            let verdicts = VerdictRule {
                permitted: rule.permitted,
                required: rule.required,
            };
            if rule.language.is_some()
                || rule.main_file.is_some()
                || score.is_some()
                || verdicts.any()
                || rule.judge_message.is_some()
                || !scopes.is_empty()
            {
                out.push(CompiledRule {
                    submission_selector: selector_regex(&selector)?,
                    language: rule.language,
                    main_file: rule.main_file,
                    score,
                    verdicts,
                    judge_message: rule.judge_message,
                    scopes,
                });
            }
        }
        Ok(Self(out))
    }

    pub fn expected(
        &self,
        path: &str,
        testcase_ids: &[&str],
        declared_groups: &[&str],
    ) -> Result<Expectations, Error> {
        let path = path.strip_prefix("submissions/").unwrap_or(path);
        let mut out = Expectations::default();
        for rule in self
            .0
            .iter()
            .filter(|r| matches_parent(&r.submission_selector, path))
        {
            set_submission_field(&mut out.language, &rule.language, "language", path)?;
            set_submission_field(&mut out.main_file, &rule.main_file, "main_file", path)?;
            if let Some(next) = rule.score {
                out.score = Some(match out.score {
                    Some(previous) => ScoreRange {
                        min: previous.min.max(next.min),
                        max: previous.max.min(next.max),
                    },
                    None => next,
                });
            }
            if rule.verdicts.any() {
                out.cases.push(
                    rule.verdicts
                        .resolve(None, selected_case_ids(None, testcase_ids)),
                );
            }
            if let Some(needle) = &rule.judge_message {
                out.messages.push(MessageExpectation {
                    scope: None,
                    testcase_ids: selected_case_ids(None, testcase_ids),
                    needle: needle.clone(),
                });
            }
            for scope in &rule.scopes {
                if scope.verdicts.any() {
                    out.cases.push(scope.verdicts.resolve(
                        Some(scope.scope.clone()),
                        selected_case_ids(Some(&scope.selector), testcase_ids),
                    ));
                }
                if let Some(expected_score) = scope.group_score {
                    out.group_scores.push(GroupScoreExpectation {
                        scope: scope.scope.clone(),
                        groups: selected_groups(&scope.selector, declared_groups),
                        expected_score,
                    });
                }
                if let Some(needle) = &scope.judge_message {
                    out.messages.push(MessageExpectation {
                        scope: Some(scope.scope.clone()),
                        testcase_ids: selected_case_ids(Some(&scope.selector), testcase_ids),
                        needle: needle.clone(),
                    });
                }
            }
        }
        if out.score.is_some_and(|range| range.min > range.max) {
            return Err(Error::Invalid(format!(
                "conflicting score expectations in submissions.yaml for '{path}'"
            )));
        }
        Ok(out)
    }
}

// Glob rules have no override precedence. A repeated value adds no
// constraint; differing explicit values cannot describe the same program.
fn set_submission_field(
    field: &mut Option<String>,
    value: &Option<String>,
    name: &str,
    path: &str,
) -> Result<(), Error> {
    let Some(value) = value else { return Ok(()) };
    match field {
        Some(previous) if previous != value => Err(Error::Invalid(format!(
            "conflicting {name} values in submissions.yaml for '{path}'"
        ))),
        Some(_) => Ok(()),
        None => {
            *field = Some(value.clone());
            Ok(())
        }
    }
}

fn score_range(score: Threshold, location: &str) -> Result<ScoreRange, Error> {
    let [min, max] = match score {
        Threshold::Exact(score) => [score, score],
        Threshold::Range(bounds) => bounds,
    };
    if !min.is_finite() || !max.is_finite() || min > max {
        return Err(Error::Invalid(format!(
            "invalid score expectation in submissions.yaml for '{location}'"
        )));
    }
    Ok(ScoreRange { min, max })
}

fn selected_case_ids(selector: Option<&Regex>, testcase_ids: &[&str]) -> Vec<String> {
    testcase_ids
        .iter()
        .copied()
        .filter(|id| {
            selector.is_none_or(|re| matches_parent(re, id.strip_prefix("data/").unwrap_or(id)))
        })
        .map(str::to_owned)
        .collect()
}

fn matches_parent(selector: &Regex, mut path: &str) -> bool {
    loop {
        if selector.is_match(path) {
            return true;
        }
        let Some((parent, _)) = path.rsplit_once('/') else {
            return false;
        };
        path = parent;
    }
}

fn selector_regex(selector: &str) -> Result<Regex, Error> {
    let bad = || Error::Invalid(format!("invalid submissions.yaml selector '{selector}'"));
    if selector.starts_with('/')
        || selector.contains("**")
        || selector.contains(['[', ']', '?', '\\'])
    {
        return Err(bad());
    }
    let mut alternatives = Vec::new();
    let mut pattern = String::from(r"\A");
    for ch in selector.chars() {
        match ch {
            '*' => pattern.push_str("[^/]*"),
            '{' => {
                pattern.push_str("(?:");
                alternatives.push(false);
            }
            '}' => {
                if alternatives.pop() != Some(true) {
                    return Err(bad());
                }
                pattern.push(')');
            }
            ',' if !alternatives.is_empty() => {
                *alternatives.last_mut().unwrap() = true;
                pattern.push('|');
            }
            _ => pattern.push_str(&regex::escape(&ch.to_string())),
        }
    }
    if !alternatives.is_empty() {
        return Err(bad());
    }
    pattern.push_str(r"\z");
    Regex::new(&pattern).map_err(|_| bad())
}
