mod api;
pub mod archive_sources;
mod case_options;
pub use archive_sources::{read_archive_sources, ArchiveSourceError};
mod diagnostics;
pub mod history;
mod included_files;
mod logic;
mod pagination;
mod reference_messages;
mod references;
mod repo;
pub use api::{
    router, router_and_archive_reader, router_with_store,
    router_with_store_and_submission_interval, ArchiveSourceReader,
};
mod management;
mod submissions;

#[derive(utoipa::OpenApi)]
#[openapi(
    paths(
        api::claim,
        management::set_job_priority,
        api::renew,
        api::finish,
        submissions::upload,
        submissions::native_submit,
        submissions::accept,
        submissions::list,
        pagination::list_page,
        references::list,
        diagnostics::detail,
        diagnostics::read_artifact,
        diagnostics::get_sample_details,
        diagnostics::set_sample_details,
        submissions::source,
        submissions::validity,
        submissions::override_verdict,
        submissions::full,
        management::hosts,
        management::create_host,
        management::host,
        management::heartbeat,
        management::errors,
        management::resolve,
        management::rejudgings,
        management::create_rejudging,
        management::rejudging,
        management::apply,
        management::cancel
    ),
    components(schemas(
        management::JobPriority,
        management::JobPriorityInput,
        pagination::SubmissionPageStatus,
        pagination::Page,
        pagination::SubmissionSummary,
        references::ReferenceResult,
        references::ScoreRange,
        references::CaseVerdict,
        references::CaseVerification,
        references::GroupScoreVerification,
        references::MessageVerification,
        references::UnverifiedKind,
        references::UnverifiedExpectation,
        references::Disposition,
        submissions::Source,
        diagnostics::SubmissionDetail,
        diagnostics::SubmissionRun,
        diagnostics::RunDiagnosticKind,
        diagnostics::TeamSampleDetails,
        diagnostics::TeamResultSettingsUpdate
    ))
)]
struct JudgingApi;

pub fn openapi() -> utoipa::openapi::OpenApi {
    <JudgingApi as utoipa::OpenApi>::openapi()
}
pub use submissions::schedule_reference_submissions;
mod scoring;
mod script_resources;
