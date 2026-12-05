use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
    Json, Router,
};
use serde_json::json;
use sqlx::PgPool;

pub(crate) mod archive;
pub use archive::{history as archive_history, ArchiveSources, SourceReadError};
pub mod ccs;
pub(crate) mod config_checker;
pub use ccs::ShadowUpstream;
pub mod legacy_import;
pub mod ops;
pub mod scoreboard;
pub(crate) mod scoreboard_delta;
pub(crate) mod scoreboard_projection_repo;
pub(crate) mod scoreboard_projector;
pub mod setup;
pub(crate) mod ui_events;

pub fn router(pool: PgPool) -> Router {
    Router::new()
        .merge(setup::routes())
        .merge(scoreboard::routes())
        .merge(ops::routes())
        .merge(ccs::routes())
        .merge(archive::routes())
        .merge(ui_events::routes())
        .merge(config_checker::routes())
        .with_state(pool)
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Error(pub StatusCode, pub &'static str);
impl IntoResponse for Error {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"error":self.1}))).into_response()
    }
}
impl From<sqlx::Error> for Error {
    fn from(e: sqlx::Error) -> Self {
        if matches!(e, sqlx::Error::RowNotFound) {
            Self(StatusCode::NOT_FOUND, "not_found")
        } else if e
            .as_database_error()
            .is_some_and(|e| e.is_unique_violation())
        {
            Self(StatusCode::CONFLICT, "already_exists")
        } else {
            Self(StatusCode::INTERNAL_SERVER_ERROR, "database_error")
        }
    }
}

pub(crate) fn require(
    auth: &identity::AuthContext,
    roles: &[identity::Role],
) -> Result<uuid::Uuid, Error> {
    let id = auth
        .user_id
        .ok_or(Error(StatusCode::UNAUTHORIZED, "authentication_required"))?;
    if !roles.iter().any(|r| auth.has(*r)) {
        return Err(Error(StatusCode::FORBIDDEN, "insufficient_role"));
    }
    Ok(id)
}

#[derive(utoipa::OpenApi)]
#[openapi(
    components(schemas(ui_events::UiView)),
    paths(
        archive::import,
        archive::export,
        archive::historical_source,
        ui_events::updates,
        config_checker::check,
        setup::list,
        setup::create,
        setup::get_one,
        setup::edit,
        setup::advance,
        setup::affiliations,
        setup::categories,
        setup::teams,
        setup::put_affiliation,
        setup::put_category,
        setup::put_team,
        setup::put_problem,
        setup::problems,
        setup::languages,
        setup::import_categories,
        setup::export_categories,
        setup::import_teams,
        setup::export_teams,
        setup::import_yaml,
        setup::export_yaml,
        setup::import_accounts,
        scoreboard::public_board,
        scoreboard::team_board,
        scoreboard::team_board_projection,
        scoreboard::jury_board,
        scoreboard::available_filters,
        ops::clarifications,
        ops::send,
        ops::claim,
        ops::read,
        ops::balloons,
        ops::deliver,
        ops::print_list,
        ops::print_submit,
        ops::print_claim,
        ops::print_finish,
        ccs::details,
        ccs::shadow::compare,
        ccs::shadow::compare_archive,
        ccs::shadow_live::follow,
        ccs::feed
    )
)]
struct ContestOpenApi;

pub fn openapi() -> utoipa::openapi::OpenApi {
    <ContestOpenApi as utoipa::OpenApi>::openapi()
}
