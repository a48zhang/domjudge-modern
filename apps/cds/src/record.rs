use axum::{
    extract::{Path, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Router,
};
use cds::{Cds, Recording};
use std::{
    path::{Path as FsPath, PathBuf},
    process::Stdio,
    time::Duration,
};
use uuid::Uuid;

#[derive(Clone)]
struct RecordState {
    cds: Cds,
    dir: PathBuf,
}

pub fn router(cds: Cds, directory: PathBuf) -> Router {
    Router::new()
        .route("/api/cds/recordings/{id}/video", get(video))
        .with_state(RecordState {
            cds,
            dir: directory,
        })
}

pub async fn watch(cds: Cds, dir: PathBuf) {
    loop {
        match cds.claim_recording().await {
            Ok(Some(job)) => match capture(&job, &dir).await {
                Ok(()) => {
                    let path = format!("/api/cds/recordings/{}/video", job.id);
                    if let Err(error) = cds.record_complete(&job, path).await {
                        tracing::warn!(recording_id=%job.id,?error,"recording completion failed");
                    }
                }
                Err(failure) => {
                    if let Err(error) = cds.record_fail(&job, failure).await {
                        tracing::warn!(recording_id=%job.id,?error,"recording failure update failed");
                    }
                }
            },
            Ok(None) => tokio::time::sleep(Duration::from_secs(1)).await,
            Err(error) => {
                tracing::warn!(?error, "recording lease failed");
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        }
    }
}

fn video_path(dir: &FsPath, id: Uuid, epoch: i64) -> PathBuf {
    dir.join(format!("{id}-{epoch}.mp4"))
}

async fn capture(job: &Recording, dir: &FsPath) -> Result<(), &'static str> {
    let staging = dir.join(format!("{}-{}.part.mp4", job.id, job.lease_epoch));
    let command = std::env::var("CDS_FFMPEG").unwrap_or_else(|_| "ffmpeg".to_owned());
    let mut proc = tokio::process::Command::new(command);
    proc.args([
        "-nostdin",
        "-loglevel",
        "error",
        "-y",
        "-i",
        &job.input_url,
        "-t",
        "12",
        "-an",
        "-c:v",
        "libx264",
        "-movflags",
        "+faststart",
    ])
    .arg(&staging)
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null())
    .kill_on_drop(true);
    let output = tokio::time::timeout(Duration::from_secs(35), proc.status()).await;
    if !matches!(output,Ok(Ok(status)) if status.success()) {
        let _ = tokio::fs::remove_file(&staging).await;
        return Err("capture_failed");
    }
    tokio::fs::rename(&staging, video_path(dir, job.id, job.lease_epoch))
        .await
        .map_err(|_| "publish_failed")
}

async fn video(
    State(state): State<RecordState>,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
) -> Response {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    let epoch = match state.cds.recording_epoch(id, token).await {
        Ok(Some(epoch)) => epoch,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(err) => return err.into_response(),
    };
    match tokio::fs::read(video_path(&state.dir, id, epoch)).await {
        Ok(bytes) => (
            [
                (header::CONTENT_TYPE, "video/mp4"),
                (header::CACHE_CONTROL, "no-store"),
            ],
            bytes,
        )
            .into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires ffmpeg and ffprobe installed; uses synthetic local frames"]
    async fn records_and_publishes_a_seekable_mp4() {
        let id = Uuid::now_v7();
        let dir = std::env::temp_dir().join(format!("domjudge-cds-recording-{id}"));
        tokio::fs::create_dir(&dir).await.unwrap();
        let input = dir.join("fixture.mp4");
        let result = async {
            let status = tokio::process::Command::new("ffmpeg")
                .args([
                    "-nostdin",
                    "-loglevel",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "testsrc2=size=128x72:rate=12",
                    "-t",
                    "1",
                    "-c:v",
                    "libx264",
                ])
                .arg(&input)
                .status()
                .await
                .unwrap();
            assert!(status.success());
            let job = Recording {
                id,
                lease_epoch: 3,
                input_url: input.display().to_string(),
            };
            capture(&job, &dir).await.unwrap();
            tokio::process::Command::new("ffprobe")
                .args([
                    "-v",
                    "error",
                    "-show_entries",
                    "stream=codec_name",
                    "-of",
                    "csv=p=0",
                ])
                .arg(video_path(&dir, id, 3))
                .output()
                .await
                .unwrap()
        }
        .await;
        tokio::fs::remove_dir_all(&dir).await.unwrap();
        assert!(result.status.success());
        assert_eq!(std::str::from_utf8(&result.stdout).unwrap().trim(), "h264");
    }
}
