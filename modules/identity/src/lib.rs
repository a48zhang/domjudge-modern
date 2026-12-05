mod api;
mod logic;
mod repo;
pub mod tsv;

pub use api::{authenticate, NewAccount};
pub use logic::{AuthContext, Role};
pub use repo::{AccountInput, User};

use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
    Json, Router,
};
use jsonwebtoken::{DecodingKey, EncodingKey};
use serde_json::json;
use sqlx::PgPool;

#[derive(Clone)]
pub struct Identity {
    pub(crate) pool: PgPool,
    pub(crate) jwt_encode: EncodingKey,
    pub(crate) jwt_decode: DecodingKey,
}

impl Identity {
    pub fn new(pool: PgPool, jwt_secret: impl AsRef<[u8]>) -> Result<Self, IdentityError> {
        let secret = jwt_secret.as_ref();
        if secret.len() < 32 {
            return Err(IdentityError::Configuration(
                "DOMJUDGE_JWT_SECRET must be at least 32 bytes",
            ));
        }
        Ok(Self {
            pool,
            jwt_encode: EncodingKey::from_secret(secret),
            jwt_decode: DecodingKey::from_secret(secret),
        })
    }

    /// One-time setup invoked by the deployable application before serving HTTP.
    pub async fn bootstrap_admin(
        &self,
        username: String,
        password: String,
    ) -> Result<Option<User>, IdentityError> {
        let account = AccountInput {
            username,
            password: None,
            roles: vec![Role::Admin, Role::Jury],
            ip_allowlist: vec![],
        };
        repo::validate_account(&account)?;
        let password_hash = logic::hash_password(password).await?;
        repo::bootstrap(&self.pool, account.username, password_hash).await
    }

    /// Authorize roster provisioning once, before processing the roster.
    pub fn roster_provisioner(
        &self,
        auth: &AuthContext,
    ) -> Result<RosterProvisioner, IdentityError> {
        Ok(RosterProvisioner(auth.require(Role::Admin)?))
    }

    pub async fn registration_enabled(&self) -> Result<bool, IdentityError> {
        Ok(repo::settings(&self.pool).await?.self_registration)
    }

    /// Mount alongside other modules. Apply authenticate once on the assembled router.
    pub fn router(&self) -> Router {
        api::router(self.clone())
    }
}

/// In-process capability for account provisioning by an authorized roster importer.
pub struct RosterProvisioner(uuid::Uuid);

impl RosterProvisioner {
    pub async fn prepare(
        self,
        accounts: Vec<AccountInput>,
    ) -> Result<PreparedRosterAccounts, IdentityError> {
        Ok(PreparedRosterAccounts {
            actor: self.0,
            batch: api::prepare_accounts(accounts).await?,
        })
    }
}

pub struct PreparedRosterAccounts {
    actor: uuid::Uuid,
    batch: api::PreparedAccounts,
}

impl PreparedRosterAccounts {
    /// Participate in the roster importer's transaction without writing any team data.
    pub async fn write(
        self,
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    ) -> Result<Vec<NewAccount>, IdentityError> {
        self.batch.write(&mut **tx, Some(self.actor), false).await
    }
}

pub fn openapi() -> utoipa::openapi::OpenApi {
    <api::IdentityApi as utoipa::OpenApi>::openapi()
}

/// Standalone module application, including authentication.
pub fn router(pool: PgPool) -> Router {
    let secret = std::env::var("DOMJUDGE_JWT_SECRET").expect("DOMJUDGE_JWT_SECRET not set");
    let identity = Identity::new(pool, secret).expect("invalid JWT configuration");
    identity
        .router()
        .layer(axum::middleware::from_fn_with_state(identity, authenticate))
}

#[derive(Debug)]
pub enum IdentityError {
    Invalid(&'static str),
    Unauthorized,
    Forbidden,
    SelfPasswordChangeDisabled,
    Conflict,
    NotFound,
    Configuration(&'static str),
    Storage(sqlx::Error),
    Internal,
}

impl From<sqlx::Error> for IdentityError {
    fn from(err: sqlx::Error) -> Self {
        if err
            .as_database_error()
            .is_some_and(|e| e.is_unique_violation())
        {
            Self::Conflict
        } else {
            Self::Storage(err)
        }
    }
}

#[derive(serde::Serialize, utoipa::ToSchema)]
pub(crate) struct PasswordChangeDisabledError {
    error: &'static str,
}

impl IntoResponse for IdentityError {
    fn into_response(self) -> Response {
        let (status, code) = match self {
            Self::Invalid(message) => (StatusCode::BAD_REQUEST, message),
            Self::Unauthorized => (StatusCode::UNAUTHORIZED, "authentication_required"),
            Self::Forbidden => (StatusCode::FORBIDDEN, "forbidden"),
            Self::SelfPasswordChangeDisabled => {
                return (
                    StatusCode::FORBIDDEN,
                    Json(PasswordChangeDisabledError {
                        error: "self_password_change_disabled",
                    }),
                )
                    .into_response();
            }
            Self::Conflict => (StatusCode::CONFLICT, "already_exists"),
            Self::NotFound => (StatusCode::NOT_FOUND, "not_found"),
            _ => (StatusCode::INTERNAL_SERVER_ERROR, "identity_internal_error"),
        };
        (status, Json(json!({"error": code}))).into_response()
    }
}
