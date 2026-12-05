//! ICPC 2025-09 include/default and include/<language> compile overlay.
use crate::api::Error;
use axum::http::StatusCode;
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Serialize)]
pub(crate) struct File<'a> {
    pub name: &'a str,
    pub sha256: &'a str,
    pub executable: bool,
}

pub(crate) struct Included<'a> {
    pub files: BTreeMap<&'a str, File<'a>>,
    pub driver: Option<&'a str>,
    pub language: Option<&'static str>,
}

pub(crate) fn resolve<'a>(
    manifest: &'a Value,
    language: &str,
    extensions: &[String],
) -> Result<Included<'a>, Error> {
    let code = language_code(language, extensions);
    let mut files = BTreeMap::new();
    let mut driver = None;
    let source = manifest["files"].as_array().into_iter().flatten();
    for (prefix, use_driver) in std::iter::once(("include/default/".to_owned(), false))
        .chain(code.map(|code| (format!("include/{code}/"), true)))
    {
        for file in source.clone() {
            let Some(name) = file["path"].as_str().and_then(|p| p.strip_prefix(&prefix)) else {
                continue;
            };
            let hash = file["sha256"].as_str().ok_or(INVALID)?;
            if name.contains(['\\', ':'])
                || name
                    .split('/')
                    .any(|p| p.is_empty() || p == "." || p == "..")
                || matches!(
                    name.split('/').next(),
                    Some(".domjudge" | ".domjudge-compile")
                )
            {
                return Err(INVALID);
            }
            // In a language directory main.* supplies the entrypoint; a
            // nested main.* is still an ordinary support source.
            if use_driver
                && name.rsplit_once('.').is_some_and(|(stem, ext)| {
                    stem.eq_ignore_ascii_case("main") && language_file(ext, extensions, code)
                })
                && driver.replace(name).is_some()
            {
                return Err(Error(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "multiple_problem_drivers",
                ));
            }
            files.insert(
                name,
                File {
                    name,
                    sha256: hash,
                    executable: file["executable"].as_bool().unwrap_or(false),
                },
            );
        }
    }
    Ok(Included {
        files,
        driver,
        language: code,
    })
}

const INVALID: Error = Error(
    StatusCode::UNPROCESSABLE_ENTITY,
    "invalid_problem_included_file",
);

/// Configured extensions (not contestant filenames) identify a common package
/// language. A recognized catalog name disambiguates shared-extension variants.
pub(crate) fn language_code(name: &str, extensions: &[String]) -> Option<&'static str> {
    let name: String = name
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '#'))
        .flat_map(char::to_lowercase)
        .collect();
    let explicit = match name.as_str() {
        "c" => Some("c"),
        "c++" | "cpp" => Some("cpp"),
        "java" => Some("java"),
        "kotlin" => Some("kotlin"),
        "python3" | "pypy3" => Some("python3"),
        "javascript" => Some("javascript"),
        "cwithgmp" | "cgmp" => Some("cgmp"),
        "c++withgmp" | "cppgmp" => Some("cppgmp"),
        "javawithalgs4" | "javaalgs4" => Some("javaalgs4"),
        "python3withnumpy" | "python3numpy" => Some("python3numpy"),
        "octave" => Some("octave"),
        "perl" => Some("perl"),
        "prolog" => Some("prolog"),
        "python2" => Some("python2"),
        _ => None,
    };
    if explicit.is_some() {
        return explicit;
    }
    let codes = extensions
        .iter()
        .filter_map(|s| extension_code(s.trim_start_matches('.')))
        .collect::<BTreeSet<_>>();
    (codes.len() == 1).then(|| *codes.iter().next().unwrap())
}

pub(crate) fn language_file(ext: &str, configured: &[String], code: Option<&str>) -> bool {
    configured.iter().any(|v| v.trim_start_matches('.') == ext)
        || match code {
            Some("cgmp") => extension_code(ext) == Some("c"),
            Some("cppgmp") => extension_code(ext) == Some("cpp"),
            Some("javaalgs4") => extension_code(ext) == Some("java"),
            Some("python3numpy") | Some("python2") => extension_code(ext) == Some("python3"),
            Some("octave") => ext == "m",
            Some("perl") => ext == "pl" || ext == "pm",
            Some(code) => extension_code(ext) == Some(code),
            None => false,
        }
}

fn extension_code(ext: &str) -> Option<&'static str> {
    Some(match ext {
        "adb" | "ads" => "ada",
        "a68" => "algol68",
        "apl" => "apl",
        "sh" => "bash",
        "c" => "c",
        "cob" => "cobol",
        "cc" | "cpp" | "cxx" | "c++" | "C" => "cpp",
        "cr" => "crystal",
        "cs" => "csharp",
        "d" => "d",
        "dart" => "dart",
        "ex" => "elixir",
        "erl" => "erlang",
        "fth" | "4th" | "forth" | "frt" => "forth",
        "f90" => "fortran",
        "fs" => "fsharp",
        "ss" => "gerbil",
        "go" => "go",
        "hs" => "haskell",
        "java" => "java",
        "js" => "javascript",
        "jl" => "julia",
        "kt" | "kts" => "kotlin",
        "lisp" | "cl" => "lisp",
        "lua" => "lua",
        "mod" | "def" => "modula2",
        "nim" => "nim",
        "m" => "objectivec",
        "ml" => "ocaml",
        "odin" => "odin",
        "pas" => "pascal",
        "pm" => "perl",
        "php" => "php",
        "pl" => "prolog",
        "py2" => "python2",
        "py" | "py3" => "python3",
        "rkt" => "racket",
        "rb" => "ruby",
        "rs" => "rust",
        "scala" => "scala",
        "sim" => "simula",
        "st" => "smalltalk",
        "sno" => "snobol",
        "swift" => "swift",
        "ts" => "typescript",
        "vb" => "visualbasic",
        "zig" => "zig",
        _ => return None,
    })
}
