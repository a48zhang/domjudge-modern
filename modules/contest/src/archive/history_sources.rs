//! Read submission source ZIPs embedded in a contest archive. Hrefs are never fetched.
use super::{history::History, INVALID, MAX_BYTES};
use crate::Error;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Cursor, Read};

pub(crate) type EmbeddedFiles = BTreeMap<String, Vec<(String, Vec<u8>)>>;

pub(crate) fn extract(bytes: &[u8], history: &History) -> Result<EmbeddedFiles, Error> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| INVALID)?;
    let mut archive_budget = MAX_BYTES;
    let mut source_budget = MAX_BYTES;
    let mut output = BTreeMap::new();
    for (id, submission) in &history.submissions {
        let Some(reference) = submission.files.as_ref().and_then(|files| files.first()) else {
            continue;
        };
        if reference
            .mime
            .as_deref()
            .is_some_and(|mime| mime != "application/zip")
        {
            continue;
        }
        let mut candidates = Vec::new();
        if let Some(name) = reference.filename.as_deref() {
            candidates.push(format!("submissions/{id}/{name}"));
        }
        candidates.push(format!("submissions/{id}.zip"));
        if let Some(href) = reference.href.as_deref() {
            candidates.push(href.to_owned());
        }
        for name in candidates.into_iter().filter(|name| portable_member(name)) {
            let file = match zip.by_name(&name) {
                Ok(file) if file.is_file() => file,
                Ok(_) | Err(zip::result::ZipError::FileNotFound) => continue,
                Err(_) => return Err(INVALID),
            };
            let nested = read_member(file, &mut archive_budget)?;
            let mut sources = zip::ZipArchive::new(Cursor::new(nested)).map_err(|_| INVALID)?;
            let mut files = Vec::new();
            let mut names = BTreeSet::new();
            for i in 0..sources.len() {
                let source = sources.by_index(i).map_err(|_| INVALID)?;
                if source.is_dir() {
                    continue;
                }
                let name = source.name().to_owned();
                if !portable_member(&name) || name.contains('/') || !names.insert(name.clone()) {
                    return Err(INVALID);
                }
                files.push((name, read_member(source, &mut source_budget)?));
            }
            output.insert(id.clone(), files);
            break;
        }
    }
    Ok(output)
}

pub(super) fn portable_member(name: &str) -> bool {
    !name.contains("://")
        && !name.contains('\\')
        && !name.chars().any(char::is_control)
        && name
            .split('/')
            .all(|component| !matches!(component, "" | "." | ".."))
}

fn read_member(file: impl Read, budget: &mut usize) -> Result<Vec<u8>, Error> {
    let mut content = Vec::new();
    file.take((*budget + 1) as u64)
        .read_to_end(&mut content)
        .map_err(|_| INVALID)?;
    *budget = budget.checked_sub(content.len()).ok_or(INVALID)?;
    Ok(content)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::history::decode_feed;
    use serde_json::json;
    use std::io::Write;

    fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, bytes) in files {
            writer
                .start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    #[test]
    fn reads_native_embedded_layout_and_old_flat_fallback_without_fetching_hrefs() {
        let feed = [
            (
                "one",
                "https://example.invalid/location",
                Some("source.zip"),
            ),
            (
                "two",
                "https://example.invalid/location",
                Some("source.zip"),
            ),
            ("three", "relative/native.zip", None),
            ("remote", "https://example.invalid/only", None),
        ]
        .into_iter()
        .map(|(id, href, name)| {
            json!({
            "type":"submissions","id":id,"data":{
                "team_id":"team","problem_id":"p","language_id":"cpp","time":"2026-12-04T18:00:00Z",
                "files":[{"href":href,"filename":name,"mime":"application/zip"}],
            }
        }).to_string()
        })
        .collect::<Vec<_>>()
        .join("\n");
        let history = decode_feed(&feed).unwrap();
        let src = zip(&[
            ("z.cc", b"#include \"alpha.h\"\n"),
            ("alpha.h", b"\x00\xff\x80"),
        ]);
        let input = zip(&[
            ("submissions/one/source.zip", &src),
            ("submissions/two.zip", &src),
            ("relative/native.zip", &src),
        ]);
        let output = extract(&input, &history).unwrap();
        assert_eq!(output.len(), 3);
        for id in ["one", "two", "three"] {
            assert_eq!(
                output[id],
                vec![
                    ("z.cc".to_owned(), b"#include \"alpha.h\"\n".to_vec()),
                    ("alpha.h".to_owned(), b"\x00\xff\x80".to_vec())
                ]
            );
        }
        assert!(!output.contains_key("remote"));
    }
}
