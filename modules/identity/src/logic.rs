use crate::{Identity, IdentityError};
use argon2::{password_hash::SaltString, Argon2, PasswordHash, PasswordHasher, PasswordVerifier};
use base64::{
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    Engine,
};
use ipnet::IpNet;
use jsonwebtoken::{Algorithm, Header, Validation};
use rand::{rngs::OsRng, RngCore};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    net::IpAddr,
    time::{SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Admin,
    Jury,
    Team,
    Balloon,
    Print,
    Judgehost,
    ApiReader,
    ApiWriter,
    ApiSourceReader,
    Public,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Admin => "admin",
            Self::Jury => "jury",
            Self::Team => "team",
            Self::Balloon => "balloon",
            Self::Print => "print",
            Self::Judgehost => "judgehost",
            Self::ApiReader => "api_reader",
            Self::ApiWriter => "api_writer",
            Self::ApiSourceReader => "api_source_reader",
            Self::Public => "public",
        }
    }
}

#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct AuthContext {
    pub user_id: Option<Uuid>,
    pub roles: Vec<Role>,
}

impl AuthContext {
    pub fn anonymous() -> Self {
        Self {
            user_id: None,
            roles: vec![Role::Public],
        }
    }
    pub fn has(&self, role: Role) -> bool {
        role == Role::Public || self.roles.contains(&role)
    }
    pub fn require(&self, role: Role) -> Result<Uuid, IdentityError> {
        let id = self.user_id.ok_or(IdentityError::Unauthorized)?;
        if self.has(role) {
            Ok(id)
        } else {
            Err(IdentityError::Forbidden)
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Claims {
    sub: Uuid,
    iat: u64,
    exp: u64,
    iss: String,
}

pub(crate) const WEB_TOKEN_LIFETIME: u64 = 8 * 60 * 60;

impl Identity {
    pub(crate) fn jwt(&self, sub: Uuid) -> Result<String, IdentityError> {
        let iat = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| IdentityError::Internal)?
            .as_secs();
        jsonwebtoken::encode(
            &Header::new(Algorithm::HS256),
            &Claims {
                sub,
                iat,
                exp: iat + WEB_TOKEN_LIFETIME,
                iss: "domjudge-identity".to_owned(),
            },
            &self.jwt_encode,
        )
        .map_err(|_| IdentityError::Internal)
    }

    pub(crate) fn decode_jwt(&self, token: &str) -> Result<Uuid, IdentityError> {
        let mut validation = Validation::new(Algorithm::HS256);
        validation.set_issuer(&["domjudge-identity"]);
        validation.leeway = 0;
        jsonwebtoken::decode::<Claims>(token, &self.jwt_decode, &validation)
            .map(|t| t.claims.sub)
            .map_err(|_| IdentityError::Unauthorized)
    }
}

pub(crate) fn basic_credentials(encoded: &str) -> Result<(String, String), IdentityError> {
    let decoded = STANDARD
        .decode(encoded)
        .map_err(|_| IdentityError::Unauthorized)?;
    let text = String::from_utf8(decoded).map_err(|_| IdentityError::Unauthorized)?;
    let (user, pass) = text.split_once(':').ok_or(IdentityError::Unauthorized)?;
    Ok((user.to_owned(), pass.to_owned()))
}

pub(crate) async fn hash_password(password: String) -> Result<String, IdentityError> {
    if !(8..=1024).contains(&password.len()) {
        return Err(IdentityError::Invalid("password_length"));
    }
    tokio::task::spawn_blocking(move || {
        let salt = SaltString::generate(&mut OsRng);
        Argon2::default()
            .hash_password(password.as_bytes(), &salt)
            .map(|hash| hash.to_string())
            .map_err(|_| IdentityError::Internal)
    })
    .await
    .map_err(|_| IdentityError::Internal)?
}

pub(crate) async fn password_matches(
    password: String,
    encoded: String,
) -> Result<bool, IdentityError> {
    if password.len() > 1024 {
        return Ok(false);
    }
    tokio::task::spawn_blocking(move || {
        let hash = PasswordHash::new(&encoded).map_err(|_| IdentityError::Internal)?;
        Ok(Argon2::default()
            .verify_password(password.as_bytes(), &hash)
            .is_ok())
    })
    .await
    .map_err(|_| IdentityError::Internal)?
}

pub(crate) fn random_secret() -> String {
    let mut bytes = [0; 32];
    OsRng.fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

pub(crate) fn token_hash(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}

/// Render the four required DOMjudge 9.0.2 accounts.tsv columns and representable
/// manually assigned team IP. Identity cannot recover plaintext passwords; that column is empty.
pub(crate) fn accounts_tsv(rows: Vec<crate::repo::RosterAccount>) -> String {
    use crate::tsv::escape_field;

    let mut tsv = String::from("accounts\t1\n");
    for row in rows {
        let role = ["admin", "jury", "balloon", "team"]
            .into_iter()
            .find(|role| row.roles.iter().any(|r| r == role));
        let (kind, name) = match role {
            Some("admin") => ("admin", row.username.as_str()),
            Some("jury") => ("judge", row.username.as_str()),
            Some("balloon") => ("balloon", row.username.as_str()),
            Some("team") => ("team", row.team_name.as_deref().unwrap_or(&row.username)),
            _ => continue,
        };
        tsv.push_str(&format!(
            "{kind}\t{}\t{}\t",
            escape_field(name),
            escape_field(&row.username)
        ));
        // Upstream treats the IP column as a login assignment, not a CIDR access restriction.
        if row.roles == ["team"] {
            if let [value] = row.ip_allowlist.as_slice() {
                if let Ok(ip) = ip_network(value) {
                    if ip.prefix_len() == ip.max_prefix_len() {
                        tsv.push('\t');
                        tsv.push_str(&ip.addr().to_string());
                    }
                }
            }
        }
        tsv.push('\n');
    }
    tsv
}

pub(crate) fn ip_network(raw: &str) -> Result<IpNet, IdentityError> {
    raw.parse::<IpNet>()
        .or_else(|_| raw.parse::<IpAddr>().map(IpNet::from))
        .map_err(|_| IdentityError::Invalid("invalid_ip_allowlist"))
}

pub(crate) fn ip_allowed(allowlist: &[String], addr: Option<IpAddr>) -> bool {
    allowlist.is_empty()
        || addr.is_some_and(|ip| {
            allowlist
                .iter()
                .any(|s| ip_network(s).is_ok_and(|net| net.contains(&ip)))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic_password_may_contain_colon() {
        assert_eq!(
            basic_credentials(&STANDARD.encode("team:secret:123")).unwrap(),
            ("team".to_owned(), "secret:123".to_owned())
        );
    }

    #[test]
    fn cidr_exact_and_empty_allowlists() {
        let subnet = vec!["10.0.2.0/24".into(), "::1".into()];
        assert!(ip_allowed(&subnet, Some("10.0.2.9".parse().unwrap())));
        assert!(ip_allowed(&subnet, Some("::1".parse().unwrap())));
        assert!(!ip_allowed(&subnet, Some("10.0.3.9".parse().unwrap())));
        assert!(!ip_allowed(&subnet, None));
        assert!(ip_allowed(&[], None));
    }

    #[tokio::test]
    async fn stored_password_is_argon2_and_verifies() {
        let hash = hash_password("correct horse".into()).await.unwrap();
        assert!(hash.starts_with("$argon2id$"));
        assert!(password_matches("correct horse".into(), hash.clone())
            .await
            .unwrap());
        assert!(!password_matches("different horse".into(), hash)
            .await
            .unwrap());
    }
}
