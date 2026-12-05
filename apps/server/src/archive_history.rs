//! Composition for a decoded historical contest and the judging-owned archive store.
use axum::body::Bytes;
use axum::http::StatusCode;
use contest::archive_history;
use domjudge_judging::{history, ArchiveSourceReader};
use std::collections::BTreeMap;
use uuid::Uuid;

type HistoryError = (StatusCode, &'static str);
const STORAGE: HistoryError = (
    StatusCode::SERVICE_UNAVAILABLE,
    "archive_source_unavailable",
);
#[derive(Clone)]
pub(crate) struct HistoryWriter {
    sources: Option<ArchiveSourceReader>,
}

impl HistoryWriter {
    pub fn new(sources: Option<ArchiveSourceReader>) -> Self {
        Self { sources }
    }
}

impl archive_history::Sink for HistoryWriter {
    fn stage_sources<'a>(
        &'a self,
        source: BTreeMap<String, archive_history::SourceFiles>,
    ) -> archive_history::StageFuture<'a> {
        Box::pin(async move {
            let mut prepared = BTreeMap::new();
            for (id, sources) in source {
                let mut files = Vec::with_capacity(sources.len());
                for (name, bytes) in sources {
                    let source = self
                        .sources
                        .as_ref()
                        .ok_or(STORAGE)?
                        .stage_history_source(name, Bytes::from(bytes))
                        .await
                        .map_err(|_| STORAGE)?;
                    files.push(source);
                }
                prepared.insert(id, files);
            }
            Ok(serde_json::json!(prepared))
        })
    }

    fn source_files<'a>(
        &'a self,
        contest_id: Uuid,
        source_contest_id: &'a str,
        external_submission_id: &'a str,
        budget: usize,
    ) -> archive_history::SourceReadFuture<'a> {
        Box::pin(async move {
            use domjudge_judging::ArchiveSourceError;
            let reader = self.sources.as_ref().ok_or(STORAGE)?;
            reader
                .read_history_sources(
                    &history::Scope {
                        contest_id,
                        source_contest_id: source_contest_id.to_owned(),
                    },
                    external_submission_id,
                    budget,
                )
                .await
                .map_err(|e| match e {
                    ArchiveSourceError::Missing => {
                        (StatusCode::NOT_FOUND, "archive_source_missing")
                    }
                    ArchiveSourceError::TooLarge => {
                        (StatusCode::PAYLOAD_TOO_LARGE, "archive_too_large")
                    }
                    ArchiveSourceError::Unavailable => STORAGE,
                })
        })
    }
    fn source_bundles<'a>(
        &'a self,
        contest_id: Uuid,
        source_contest_id: &'a str,
        external_submission_ids: &'a [String],
        budget: usize,
    ) -> archive_history::BundleReadFuture<'a> {
        Box::pin(async move {
            let reader = self.sources.as_ref().ok_or(STORAGE)?;
            reader
                .read_history_source_bundles(
                    &history::Scope {
                        contest_id,
                        source_contest_id: source_contest_id.to_owned(),
                    },
                    external_submission_ids,
                    budget,
                )
                .await
                .map_err(|e| match e {
                    domjudge_judging::ArchiveSourceError::TooLarge => {
                        (StatusCode::PAYLOAD_TOO_LARGE, "archive_too_large")
                    }
                    _ => STORAGE,
                })
        })
    }
}
