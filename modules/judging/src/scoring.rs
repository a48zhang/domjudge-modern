//! ICPC 2025-09 test group metadata used by the task scheduler and score aggregator.
use serde_json::{json, Map, Value};

pub(crate) fn config(manifest: &Value) -> Option<Value> {
    let source = manifest.get("groups").and_then(Value::as_object);
    let declared_score = manifest.get("scoring").and_then(Value::as_bool) == Some(true)
        || source.is_some_and(|groups| {
            groups.values().any(|group| {
                group.get("score_aggregation").is_some() || group.get("max_score").is_some()
            })
        });
    if !declared_score {
        return None;
    }
    let mut groups = source.cloned().unwrap_or_default();
    groups.entry("data/secret").or_insert_with(|| json!({}));
    if let Some(cases) = manifest.get("testcases").and_then(Value::as_array) {
        for case in cases {
            if let Some(group) = case.get("group").and_then(Value::as_str) {
                if group == "data/secret" || group.starts_with("data/secret/") {
                    let mut current = group;
                    loop {
                        groups.entry(current).or_insert_with(|| json!({}));
                        let Some((head, _)) = current.rsplit_once('/') else {
                            break;
                        };
                        if head == "data" {
                            break;
                        }
                        current = head;
                    }
                }
            }
        }
    }
    let normalized: Map<String, Value> = groups
        .into_iter()
        .filter(|(key, _)| key == "data/secret" || key.starts_with("data/secret/"))
        .map(|(key, m)| {
            let root = key == "data/secret";
            let max = m
                .get("max_score")
                .and_then(Value::as_f64)
                .or_else(|| (root && m.get("max_score").is_none()).then_some(100.0));
            let aggregation = m
                .get("score_aggregation")
                .and_then(Value::as_str)
                .unwrap_or(if root { "sum" } else { "pass-fail" });
            let mode = m
                .get("score_mode")
                .and_then(Value::as_str)
                .unwrap_or(if max.is_some() { "none" } else { "absolute" });
            let deps = m
                .get("require_pass")
                .map(|d| {
                    if let Some(s) = d.as_str() {
                        vec![s]
                    } else {
                        d.as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                    }
                })
                .unwrap_or_default();
            let deps = deps
                .into_iter()
                .map(|d| {
                    if d.starts_with("data/") {
                        d.to_owned()
                    } else {
                        format!("data/{d}")
                    }
                })
                .collect::<Vec<_>>();
            (
                key,
                json!({"max":max,"aggregation":aggregation,"mode":mode,"requires":deps}),
            )
        })
        .collect();
    Some(Value::Object(normalized))
}
