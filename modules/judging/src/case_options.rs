//! Per-case arguments and working-directory inputs from an immutable manifest.
use crate::{api::Error, included_files::File};
use axum::http::StatusCode;
use serde_json::Value;

pub(crate) struct Options<'a> {
    pub args: Vec<&'a str>,
    pub validator_args: Vec<&'a str>,
    pub files: Vec<File<'a>>,
}

pub(crate) fn resolve<'a>(
    manifest: &'a Value,
    id: &str,
    group: Option<&str>,
) -> Result<Options<'a>, Error> {
    let case = &manifest["testcase_options"][id];
    let config = &case["config"];
    let groups = &manifest["groups"];
    let args = config
        .get("args")
        .or_else(|| group_value(groups, group, &["args"]));
    let flags = config
        .get("output_validator_args")
        .or_else(|| {
            group_value(
                groups,
                group,
                &["output_validator_args", "output_validator_flags"],
            )
        })
        .or_else(|| manifest.get("validator_flags"));
    let prefix = format!("{id}.files/");
    let files = case["files"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|file| {
            let name = file["path"]
                .as_str()
                .and_then(|path| path.strip_prefix(&prefix))
                .ok_or(INVALID)?;
            let sha256 = file["sha256"].as_str().ok_or(INVALID)?;
            Ok(File {
                name,
                sha256,
                executable: file["executable"].as_bool().unwrap_or(false),
            })
        })
        .collect::<Result<_, Error>>()?;
    Ok(Options {
        args: args.map(strings).transpose()?.unwrap_or_default(),
        // Historical validator flag fields may still be space-separated
        // strings; modern case args always arrive as typed string vectors.
        validator_args: match flags {
            Some(Value::String(text)) => text.split_whitespace().collect(),
            Some(flags) => strings(flags)?,
            None => Vec::new(),
        },
        files,
    })
}

const INVALID: Error = Error(
    StatusCode::UNPROCESSABLE_ENTITY,
    "invalid_problem_testcase_options",
);

fn strings(value: &Value) -> Result<Vec<&str>, Error> {
    value
        .as_array()
        .ok_or(INVALID)?
        .iter()
        .map(|v| v.as_str().ok_or(INVALID))
        .collect()
}

fn group_value<'a>(groups: &'a Value, mut group: Option<&str>, keys: &[&str]) -> Option<&'a Value> {
    while let Some(path) = group {
        if let Some(args) = keys.iter().find_map(|key| groups[path].get(key)) {
            return Some(args);
        }
        group = path.rsplit_once('/').map(|(parent, _)| parent);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn independently_inherits_case_args_and_validator_args_and_clears_inheritance() {
        let manifest = serde_json::json!({
            "groups": {
                "data/secret": {"args":["ancestor"], "output_validator_args":["--ancestor"]},
                "data/secret/group": {"args":["group two words"]}
            },
            "testcase_options": {
                "data/secret/group/a": {
                    "config":{"args":["case two words","--literal;echo"],"output_validator_args":["--case checker"]},
                    "files":[{"path":"data/secret/group/a.files/nested/input.in","sha256":"case-blob","executable":false}]
                },
                "data/secret/group/b":{"config":{"output_validator_args":[]}}
            }
        });
        let a = resolve(&manifest, "data/secret/group/a", Some("data/secret/group"))
            .unwrap_or_else(|e| panic!("{}", e.1));
        assert_eq!(a.args, ["case two words", "--literal;echo"]);
        assert_eq!(a.validator_args, ["--case checker"]);
        assert_eq!(a.files[0].name, "nested/input.in");
        let b = resolve(&manifest, "data/secret/group/b", Some("data/secret/group"))
            .unwrap_or_else(|e| panic!("{}", e.1));
        assert_eq!(b.args, ["group two words"]);
        assert!(b.validator_args.is_empty() && b.files.is_empty());
        let c = resolve(&manifest, "data/secret/group/c", Some("data/secret/group"))
            .unwrap_or_else(|e| panic!("{}", e.1));
        assert_eq!(c.validator_args, ["--ancestor"]);
    }
}
