//! Native CCS team-stream file references from the CDS media registry.
//! The authenticated read view selects links; this module never fetches the media.
use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};
use sqlx::PgPool;

use crate::{Error, View};

/// Use this projection for team snapshots and NDJSON team upserts. Never publish
/// a personalized projection to the shared feed or persist it as upstream data.
pub(crate) async fn project(
    db: &PgPool,
    contest: &str,
    view: View<'_>,
    rows: &mut [Value],
) -> Result<(), Error> {
    let mut ids = BTreeSet::new();
    for row in rows.iter_mut().filter_map(Value::as_object_mut) {
        // Upstream availability flags are not the local publication decision.
        row.remove("webcam");
        row.remove("desktop");
        if let Some(id) = row.get("id").and_then(Value::as_str) {
            ids.insert(id.to_owned());
        }
    }
    if ids.is_empty() {
        return Ok(());
    }

    let privileged = matches!(view, View::Admin | View::Analyst);
    let coached_team = match view {
        View::Coach {
            contest: authorized_contest,
            team,
        } if authorized_contest == contest => Some(team),
        _ => None,
    };
    let assets = sqlx::query_as::<_, (String, String, String, String)>(
        "SELECT owner_ref, kind, name, url
         FROM media_assets
         WHERE contest_id=$1 AND owner_ref=ANY($2)
           AND kind IN ('camera_stream','desktop_stream')
           AND (public OR $3 OR owner_ref=$4)
         ORDER BY id",
    )
    .bind(contest)
    .bind(ids.into_iter().collect::<Vec<_>>())
    .bind(privileged)
    .bind(coached_team)
    .fetch_all(db)
    .await?;

    let mut references = BTreeMap::<String, BTreeMap<&'static str, Vec<Value>>>::new();
    for (team, kind, name, url) in assets {
        let key = if kind == "camera_stream" {
            "webcam"
        } else {
            "desktop"
        };
        let channel = references.entry(team).or_default().entry(key).or_default();
        let file = reference(name, url);
        if !channel.iter().any(|v| v["href"] == file["href"]) {
            channel.push(file);
        }
    }
    for row in rows.iter_mut().filter_map(Value::as_object_mut) {
        let Some(id) = row.get("id").and_then(Value::as_str) else {
            continue;
        };
        if let Some(channels) = references.get(id) {
            for (kind, files) in channels {
                row.insert((*kind).to_owned(), json!(files));
            }
        }
    }
    Ok(())
}

fn reference(name: String, href: String) -> Value {
    // No network/HEAD request is necessary or wanted. Recognize established
    // manifest/stream extensions and leave the native player's type unset for
    // an unknown endpoint rather than advertising an incorrect media type.
    let encoding = reqwest::Url::parse(&href).ok().and_then(|u| {
        let path = u.path().to_ascii_lowercase();
        [
            (".m3u8", "application/vnd.apple.mpegurl"),
            (".mpd", "application/dash+xml"),
            (".ts", "video/mp2t"),
            (".m2ts", "video/mp2t"),
            (".mp4", "video/mp4"),
            (".webm", "video/webm"),
        ]
        .into_iter()
        .find_map(|(ext, mime)| path.ends_with(ext).then_some(mime))
    });
    let mut file = json!({"href":href,"filename":name});
    if let Some(mime) = encoding {
        file["mime"] = json!(mime);
    }
    file
}
