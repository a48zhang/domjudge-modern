//! The source-reader role adds source links to already visible submissions.
//! Source data stays owned by the contest archive reader backed by judging CAS.
use super::{legacy, standard};
use crate::{
    archive::{encode_source_zip, history, ArchiveSources, SourceReadError, MAX_BYTES},
    require, Error,
};
use axum::{
    extract::{Path, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    Extension,
};
use identity::{AuthContext, Role};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

const SOURCE_ROLES: &[Role] = &[Role::ApiSourceReader, Role::Jury, Role::Admin];
const NOT_FOUND: Error = Error(StatusCode::NOT_FOUND, "not_found");
const UNAVAILABLE: Error = Error(
    StatusCode::SERVICE_UNAVAILABLE,
    "archive_source_unavailable",
);

pub(super) fn allowed(auth: &AuthContext) -> bool {
    auth.user_id.is_some() && SOURCE_ROLES.iter().any(|role| auth.has(*role))
}

pub(super) enum SourceRef {
    Live,
    History(String),
}

pub(super) fn take_ref(mut row: Value) -> Option<SourceRef> {
    match row.as_object_mut()?.remove("_source")? {
        Value::Bool(true) => Some(SourceRef::Live),
        Value::String(origin) => Some(SourceRef::History(origin)),
        _ => None,
    }
}

pub(super) fn link_rows(mut rows: Vec<Value>, contest: Option<&str>) -> Vec<Value> {
    if let Some(contest) = contest {
        let contest = segment(contest);
        for row in &mut rows {
            if row
                .as_object_mut()
                .and_then(|o| o.remove("_source"))
                .is_some()
            {
                if let Some(submission) = row["id"].as_str() {
                    let href = format!(
                        "contests/{contest}/submissions/{}/files",
                        segment(submission)
                    );
                    row["files"] =
                        json!([{"href":href,"mime":"application/zip","filename":"submission.zip"}]);
                }
            }
        }
    }
    rows
}

fn segment(id: &str) -> String {
    use std::fmt::Write;
    let mut encoded = String::new();
    for byte in id.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(char::from(byte));
        } else {
            write!(encoded, "%{byte:02X}").unwrap();
        }
    }
    encoded
}

async fn download(
    sources: Option<Extension<ArchiveSources>>,
    writer: Option<Extension<history::Writer>>,
    contest: Uuid,
    submission: &str,
    reference: SourceRef,
) -> Result<Response, Error> {
    let files = if let SourceRef::History(origin) = reference {
        let Extension(history::Writer(writer)) = writer.ok_or(UNAVAILABLE)?;
        writer
            .source_files(contest, &origin, submission, MAX_BYTES)
            .await
            .map_err(|(status, code)| Error(status, code))?
    } else {
        let submission = Uuid::parse_str(submission).map_err(|_| NOT_FOUND)?;
        sources
            .ok_or(UNAVAILABLE)?
            .read(contest, vec![submission], MAX_BYTES)
            .await
            .map_err(|err| match err {
                SourceReadError::Missing => NOT_FOUND,
                SourceReadError::TooLarge => {
                    Error(StatusCode::PAYLOAD_TOO_LARGE, "archive_too_large")
                }
                SourceReadError::Unavailable => UNAVAILABLE,
            })?
            .into_iter()
            .next()
            .ok_or(NOT_FOUND)?
            .1
    };
    if files.is_empty() {
        return Err(NOT_FOUND);
    }
    let bytes = tokio::task::spawn_blocking(move || encode_source_zip(files))
        .await
        .map_err(|_| {
            Error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "archive_writer_unavailable",
            )
        })??;
    Ok((
        [
            (header::CONTENT_TYPE, "application/zip"),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=submission.zip",
            ),
            (header::CACHE_CONTROL, "private, no-store"),
        ],
        bytes,
    )
        .into_response())
}

pub(super) async fn scoped(
    State(db): State<PgPool>,
    Path((external, submission)): Path<(String, String)>,
    Extension(auth): Extension<AuthContext>,
    sources: Option<Extension<ArchiveSources>>,
    writer: Option<Extension<history::Writer>>,
) -> Result<Response, Error> {
    require(&auth, SOURCE_ROLES)?;
    let staff = standard::staff(&auth);
    let contest = standard::resolve(&db, &external, staff).await?;
    let reference = standard::source_ref(&db, contest, staff, &submission, None)
        .await?
        .ok_or(NOT_FOUND)?;
    download(sources, writer, contest, &submission, reference).await
}

fn native_scope(auth: &AuthContext, public: bool) -> standard::NativeSubmissionFilter<'_> {
    standard::NativeSubmissionFilter {
        ids: None,
        language: None,
        include_late: true,
        own_user: auth.user_id.filter(|_| auth.has(Role::Team)),
        own_only: !public,
    }
}

pub(super) async fn native_scoped(
    State(db): State<PgPool>,
    Path((external, submission)): Path<(String, String)>,
    Extension(auth): Extension<AuthContext>,
    sources: Option<Extension<ArchiveSources>>,
    writer: Option<Extension<history::Writer>>,
) -> Result<Response, Error> {
    require(&auth, SOURCE_ROLES)?;
    let staff = standard::staff(&auth);
    let own = auth.user_id.filter(|_| auth.has(Role::Team));
    // Judgehost alone cannot read files. This retains scoped native visibility
    // for a client that independently has both capabilities.
    let judgehost = auth.has(Role::Judgehost);
    let (contest, public, _) =
        legacy::submission_scope(&db, &external, staff, own, judgehost).await?;
    let reference = standard::source_ref(
        &db,
        contest,
        staff || judgehost,
        &submission,
        Some(native_scope(&auth, public)),
    )
    .await?
    .ok_or(NOT_FOUND)?;
    download(sources, writer, contest, &submission, reference).await
}

pub(super) async fn native_unscoped(
    State(db): State<PgPool>,
    Path(submission): Path<String>,
    Extension(auth): Extension<AuthContext>,
    sources: Option<Extension<ArchiveSources>>,
    writer: Option<Extension<history::Writer>>,
) -> Result<Response, Error> {
    require(&auth, SOURCE_ROLES)?;
    let staff = standard::staff(&auth);
    let own = auth.user_id.filter(|_| auth.has(Role::Team));
    let judgehost = auth.has(Role::Judgehost);
    let candidates = sqlx::query_as::<_, (Uuid, bool)>(
        "SELECT c.id,c.public FROM contests c
         WHERE ($3 OR (c.browsing_open AND (c.public OR $5 OR EXISTS (
              SELECT 1 FROM teams t WHERE t.contest_id=c.id AND t.user_id=$4
         )))) AND (
           (c.history_source_contest_id IS NULL AND EXISTS (
               SELECT 1 FROM submissions s WHERE s.id=$2 AND s.contest_id=c.id
           )) OR EXISTS (
               SELECT 1 FROM judging_history_submissions s
               WHERE s.contest_id=c.id AND s.source_contest_id=c.history_source_contest_id
                 AND s.external_id=$1
           )
         )",
    )
    .bind(&submission)
    .bind(Uuid::parse_str(&submission).ok())
    .bind(staff)
    .bind(own)
    .bind(judgehost)
    .fetch_all(&db)
    .await?;
    let mut resolved = None;
    for (contest, public) in candidates {
        if let Some(reference) = standard::source_ref(
            &db,
            contest,
            staff || judgehost,
            &submission,
            Some(native_scope(&auth, public)),
        )
        .await?
        {
            // Imported external IDs can repeat across contests. Require the
            // scoped URL if the unscoped source cannot be selected unambiguously.
            if resolved.replace((contest, reference)).is_some() {
                return Err(NOT_FOUND);
            }
        }
    }
    let (contest, reference) = resolved.ok_or(NOT_FOUND)?;
    download(sources, writer, contest, &submission, reference).await
}
