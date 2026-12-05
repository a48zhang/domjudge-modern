use std::collections::HashMap;

use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct MessageExpectation {
    pub scope: Option<String>,
    pub testcase_ids: Vec<String>,
    pub needle: String,
}

pub(crate) fn by_testcase(rules: &[MessageExpectation]) -> HashMap<&str, Vec<(usize, &str)>> {
    let mut cases = HashMap::<&str, Vec<(usize, &str)>>::new();
    for (index, rule) in rules.iter().enumerate() {
        for case in &rule.testcase_ids {
            cases.entry(case).or_default().push((index, &rule.needle));
        }
    }
    cases
}
