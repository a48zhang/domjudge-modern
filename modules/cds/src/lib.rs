mod api;
mod control;
mod feed;
mod native_ws;
mod reaction;
mod team_media;

pub use api::router;
use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
pub use feed::{refresh, Source};
pub use native_ws::MAX_NATIVE_CATALOG_ZIP;
pub use reaction::Recording;
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use subtle::ConstantTimeEq;

#[derive(Clone)]
pub struct Cds {
    pub(crate) db: PgPool,
    admin: [u8; 32],
    webhook: [u8; 32],
    restricted_webhook: Option<[u8; 32]>,
    analyst: Option<[u8; 32]>,
    presentation: Option<[u8; 32]>,
    coaches: Vec<([u8; 32], String, String)>,
    reactions: bool,
    native_catalog: Option<native_ws::NativeCatalog>,
}

pub(crate) fn digest(token: &str) -> [u8; 32] {
    Sha256::digest(token.as_bytes()).into()
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum View<'a> {
    Public,
    Coach { contest: &'a str, team: &'a str },
    Analyst,
    Presentation,
    Admin,
}
impl View<'_> {
    pub(crate) fn surface(self) -> &'static str {
        match self {
            Self::Analyst | Self::Admin => "restricted",
            _ => "public",
        }
    }
    pub(crate) fn restricted(self) -> bool {
        self.surface() == "restricted"
    }
}

impl Cds {
    pub fn new(db: PgPool, admin: &str, webhook: &str) -> Result<Self, Error> {
        if admin.len() < 32 || webhook.len() < 32 || admin == webhook {
            return Err(Error::Bad(
                "cds admin and webhook require distinct secrets (32 bytes minimum)",
            ));
        }
        Ok(Self {
            db,
            admin: digest(admin),
            webhook: digest(webhook),
            restricted_webhook: None,
            analyst: None,
            presentation: None,
            coaches: vec![],
            reactions: false,
            native_catalog: None,
        })
    }
    pub fn with_analyst(mut self, token: &str) -> Self {
        self.analyst = Some(digest(token));
        self
    }
    pub fn with_presentation(mut self, token: &str) -> Self {
        self.presentation = Some(digest(token));
        self
    }
    pub fn with_coach(mut self, contest: String, team: String, token: &str) -> Self {
        self.coaches.push((digest(token), contest, team));
        self
    }

    pub fn with_restricted_webhook(mut self, token: &str) -> Result<Self, Error> {
        let value = digest(token);
        if token.len() < 32 || value == self.admin || value == self.webhook {
            return Err(Error::Bad(
                "restricted webhook requires a separate secret (32 bytes minimum)",
            ));
        }
        self.restricted_webhook = Some(value);
        Ok(self)
    }

    pub(crate) fn view(&self, bearer: Option<&str>) -> Result<View<'_>, Error> {
        let Some(token) = bearer else {
            return Ok(View::Public);
        };
        let token = digest(token);
        let eq = |secret: &[u8; 32]| bool::from(secret.ct_eq(&token));
        if eq(&self.admin) {
            return Ok(View::Admin);
        }
        if self.analyst.as_ref().is_some_and(eq) {
            return Ok(View::Analyst);
        }
        if self.presentation.as_ref().is_some_and(eq) {
            return Ok(View::Presentation);
        }
        self.coaches
            .iter()
            .find(|(secret, _, _)| eq(secret))
            .map(|(_, contest, team)| View::Coach { contest, team })
            .ok_or(Error::Unauthorized)
    }

    pub(crate) fn authenticate_webhook(
        &self,
        surface: &str,
        token: Option<&str>,
    ) -> Result<(), Error> {
        let secret = match surface {
            "public" => Some(&self.webhook),
            "restricted" => self.restricted_webhook.as_ref(),
            _ => return Err(Error::Bad("invalid_cds_surface")),
        };
        if secret
            .zip(token)
            .is_some_and(|(secret, token)| bool::from(secret.ct_eq(&digest(token))))
        {
            Ok(())
        } else {
            Err(Error::Unauthorized)
        }
    }
}

#[derive(Debug)]
pub enum Error {
    Unauthorized,
    Forbidden,
    Missing,
    Bad(&'static str),
    Storage(sqlx::Error),
    Source(reqwest::Error),
    Parse(serde_json::Error),
}

impl From<sqlx::Error> for Error {
    fn from(value: sqlx::Error) -> Self {
        Self::Storage(value)
    }
}
impl From<reqwest::Error> for Error {
    fn from(value: reqwest::Error) -> Self {
        Self::Source(value)
    }
}
impl From<serde_json::Error> for Error {
    fn from(value: serde_json::Error) -> Self {
        Self::Parse(value)
    }
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let (status, code) = match self {
            Self::Unauthorized => (StatusCode::UNAUTHORIZED, "authentication_required"),
            Self::Forbidden => (StatusCode::FORBIDDEN, "forbidden"),
            Self::Missing => (StatusCode::NOT_FOUND, "not_found"),
            Self::Bad(code) => (StatusCode::BAD_REQUEST, code),
            Self::Parse(_) => (StatusCode::BAD_REQUEST, "invalid_ccs_event"),
            Self::Storage(_) => (StatusCode::INTERNAL_SERVER_ERROR, "cds_storage_error"),
            Self::Source(_) => (StatusCode::BAD_GATEWAY, "cds_source_error"),
        };
        (status, Json(json!({"error":code}))).into_response()
    }
}
