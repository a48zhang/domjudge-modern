use crate::{
    logic::{ip_allowed, ip_network},
    IdentityError, Role,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::PgPool;
use std::net::IpAddr;
use uuid::Uuid;

#[derive(Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct User {
    pub id: Uuid,
    pub username: String,
    pub roles: Vec<String>,
    pub enabled: bool,
    pub ip_allowlist: Vec<String>,
}

#[derive(Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub(crate) struct LegacyUser {
    username: String,
    team: Option<String>,
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct AccountInput {
    pub username: String,
    pub password: Option<String>,
    pub roles: Vec<Role>,
    #[serde(default)]
    pub ip_allowlist: Vec<String>,
}

#[derive(Deserialize, Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub(crate) struct Settings {
    pub self_registration: bool,
    pub self_password_change: bool,
    pub ip_binding: bool,
    pub ip_auto_bind: bool,
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct SettingsUpdate {
    pub self_registration: bool,
    pub self_password_change: bool,
    pub ip_binding: bool,
    pub ip_auto_bind: Option<bool>,
}

#[derive(sqlx::FromRow)]
pub(crate) struct Credential {
    pub id: Uuid,
    pub password_hash: String,
    pub roles: Vec<String>,
    pub ip_allowlist: Vec<String>,
}

impl Credential {
    pub(crate) fn allowed(&self, ip: Option<IpAddr>) -> bool {
        ip_allowed(&self.ip_allowlist, ip)
    }

    pub(crate) fn roles(&self) -> Vec<Role> {
        self.roles
            .iter()
            .filter_map(|s| serde_json::from_value(json!(s)).ok())
            .collect()
    }
}

#[derive(sqlx::FromRow)]
pub(crate) struct ApiCredential {
    #[sqlx(flatten)]
    pub user: Credential,
    pub scopes: Vec<String>,
}

#[derive(Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub(crate) struct Audit {
    pub id: Uuid,
    pub actor_id: Option<Uuid>,
    pub action: String,
    pub target_id: Option<Uuid>,
    pub payload: Value,
    pub created_at: DateTime<Utc>,
}

pub(crate) fn validate_account(account: &AccountInput) -> Result<(), IdentityError> {
    validate_account_fields(&account.username, &account.ip_allowlist)
}

pub(crate) fn validate_account_fields(
    username: &str,
    ip_allowlist: &[String],
) -> Result<(), IdentityError> {
    if username.is_empty()
        || username.len() > 128
        || username.contains(':')
        || username
            .chars()
            .any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(IdentityError::Invalid("invalid_username"));
    }
    for address in ip_allowlist {
        ip_network(address)?;
    }
    Ok(())
}

pub(crate) async fn user_by_name(
    pool: &PgPool,
    name: &str,
) -> Result<Option<Credential>, IdentityError> {
    Ok(sqlx::query_as::<_, Credential>(
        "SELECT id, password_hash, roles, ip_allowlist FROM users WHERE username = $1 AND enabled",
    )
    .bind(name)
    .fetch_optional(pool)
    .await?)
}

pub(crate) async fn user_by_id(
    pool: &PgPool,
    id: Uuid,
) -> Result<Option<Credential>, IdentityError> {
    Ok(sqlx::query_as::<_, Credential>(
        "SELECT id, password_hash, roles, ip_allowlist FROM users WHERE id = $1 AND enabled",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?)
}

pub(crate) async fn user_by_token(
    pool: &PgPool,
    hash: Vec<u8>,
) -> Result<Option<ApiCredential>, IdentityError> {
    Ok(sqlx::query_as::<_, ApiCredential>(
        "SELECT u.id, u.password_hash, u.roles, u.ip_allowlist, t.scopes
         FROM api_tokens t JOIN users u ON u.id = t.user_id
         WHERE t.token_hash = $1 AND u.enabled AND (t.expires_at IS NULL OR t.expires_at > now())",
    )
    .bind(hash)
    .fetch_optional(pool)
    .await?)
}

pub(crate) async fn user_by_ip(
    pool: &PgPool,
    address: IpAddr,
) -> Result<Option<Credential>, IdentityError> {
    let rows = sqlx::query_as::<_, Credential>(
        "WITH configured AS (
            SELECT u.id, u.password_hash, u.roles, u.ip_allowlist
            FROM users u CROSS JOIN identity_settings s
            WHERE s.ip_binding AND u.enabled AND u.roles = ARRAY['team']::text[]
              AND EXISTS (SELECT 1 FROM unnest(u.ip_allowlist) x(network) WHERE $1::inet <<= x.network::inet)
            LIMIT 2
         )
         SELECT * FROM configured
         UNION ALL
         SELECT u.id, u.password_hash, u.roles, u.ip_allowlist
         FROM identity_ip_bindings b JOIN users u ON u.id = b.user_id CROSS JOIN identity_settings s
         WHERE s.ip_binding AND s.ip_auto_bind AND b.address = $1::inet
           AND u.enabled AND u.roles = ARRAY['team']::text[] AND cardinality(u.ip_allowlist) = 0
           AND NOT EXISTS (SELECT 1 FROM configured)",
    )
    .bind(address.to_string())
    .fetch_all(pool)
    .await?;
    match rows.len() {
        0 => Ok(None),
        1 => Ok(rows.into_iter().next()),
        _ => Err(IdentityError::Conflict),
    }
}

/// Record the first verified web login IP. A configured assignment has precedence at lookup.
pub(crate) async fn learn_ip(
    pool: &PgPool,
    user: Uuid,
    address: IpAddr,
) -> Result<(), IdentityError> {
    sqlx::query(
        "WITH bound AS (
            INSERT INTO identity_ip_bindings (user_id, tenant_id, address)
            SELECT u.id, u.tenant_id, $2::inet
            FROM users u CROSS JOIN identity_settings s
            WHERE u.id = $1 AND u.enabled AND u.roles = ARRAY['team']::text[]
              AND cardinality(u.ip_allowlist) = 0 AND s.ip_binding AND s.ip_auto_bind
            ON CONFLICT DO NOTHING
            RETURNING user_id, tenant_id, address
         )
         INSERT INTO audit_logs (id, tenant_id, actor_id, action, target_id, payload)
         SELECT $3, tenant_id, user_id, 'account.ip_auto_bind', user_id,
                jsonb_build_object('address', host(address))
         FROM bound",
    )
    .bind(user)
    .bind(address.to_string())
    .bind(Uuid::now_v7())
    .execute(pool)
    .await?;
    Ok(())
}

pub(crate) async fn create_accounts<'e>(
    db: impl sqlx::PgExecutor<'e>,
    accounts: Value,
    actor: Option<Uuid>,
    enforce_registration: bool,
) -> Result<Vec<User>, IdentityError> {
    Ok(sqlx::query_as::<_, User>(
        "WITH written AS (
          INSERT INTO users (id, username, password_hash, roles, ip_allowlist)
          SELECT x.id, x.username, x.password_hash, x.roles, x.ip_allowlist
          FROM jsonb_to_recordset($1::jsonb) AS x(
            id uuid, username text, password_hash text, roles text[], ip_allowlist text[], audit_id uuid)
          WHERE NOT $3 OR (SELECT self_registration FROM identity_settings)
          RETURNING id, username, roles, enabled, ip_allowlist
         ), audited AS (
          INSERT INTO audit_logs (id, actor_id, action, target_id, payload)
          SELECT x.audit_id, $2, CASE WHEN $3 THEN 'account.register' ELSE 'account.create' END, w.id,
                 jsonb_build_object('username', w.username, 'roles', to_jsonb(w.roles))
          FROM written w
          JOIN jsonb_to_recordset($1::jsonb) AS x (id uuid, audit_id uuid) ON x.id = w.id
         )
         SELECT * FROM written")
        .bind(accounts).bind(actor).bind(enforce_registration).fetch_all(db).await?)
}

#[derive(sqlx::FromRow)]
pub(crate) struct RosterAccount {
    pub username: String,
    pub roles: Vec<String>,
    pub ip_allowlist: Vec<String>,
    pub team_name: Option<String>,
}

pub(crate) async fn contest_roster(
    pool: &PgPool,
    contest: Uuid,
) -> Result<Vec<RosterAccount>, IdentityError> {
    let rows = sqlx::query_as(
        "SELECT DISTINCT ON (u.username) u.username, u.roles, u.ip_allowlist, t.name AS team_name
         FROM contests c JOIN users u ON u.enabled LEFT JOIN teams t ON t.contest_id = c.id AND t.user_id = u.id
         WHERE c.id = $1 AND (u.roles && ARRAY['admin','jury','balloon']::text[]
              OR (t.id IS NOT NULL AND 'team' = ANY(u.roles)))
         ORDER BY u.username, t.id",
    )
    .bind(contest)
    .fetch_all(pool)
    .await?;
    if rows.is_empty()
        && !sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM contests WHERE id = $1)")
            .bind(contest)
            .fetch_one(pool)
            .await?
    {
        return Err(IdentityError::NotFound);
    }
    Ok(rows)
}

pub(crate) async fn legacy_users(pool: &PgPool) -> Result<Vec<LegacyUser>, IdentityError> {
    // The legacy endpoint has no contest context; report the most recently provisioned team.
    Ok(sqlx::query_as(
        "SELECT u.username, (SELECT t.name FROM teams t WHERE t.user_id = u.id
         ORDER BY t.id DESC LIMIT 1) AS team FROM users u ORDER BY u.username",
    )
    .fetch_all(pool)
    .await?)
}

pub(crate) async fn users(pool: &PgPool) -> Result<Vec<User>, IdentityError> {
    Ok(sqlx::query_as::<_, User>(
        "SELECT id, username, roles, enabled, ip_allowlist FROM users ORDER BY username",
    )
    .fetch_all(pool)
    .await?)
}

pub(crate) async fn change_account(
    pool: &PgPool,
    actor: Uuid,
    id: Uuid,
    username: String,
    roles: Vec<String>,
    ip_allowlist: Vec<String>,
) -> Result<User, IdentityError> {
    sqlx::query_as::<_, User>(
        "WITH written AS (
          UPDATE users SET username = $1, roles = $2, ip_allowlist = $3 WHERE id = $4
          RETURNING id, username, roles, enabled, ip_allowlist
         ), audited AS (
          INSERT INTO audit_logs (id, actor_id, action, target_id, payload)
          SELECT $5, $6, 'account.update', id, to_jsonb(written) FROM written
         ) SELECT * FROM written",
    )
    .bind(username)
    .bind(roles)
    .bind(ip_allowlist)
    .bind(id)
    .bind(Uuid::now_v7())
    .bind(actor)
    .fetch_optional(pool)
    .await?
    .ok_or(IdentityError::NotFound)
}

pub(crate) async fn change_enabled(
    pool: &PgPool,
    actor: Uuid,
    user: Uuid,
    enabled: bool,
) -> Result<User, IdentityError> {
    sqlx::query_as::<_, User>(
        "WITH written AS (
          UPDATE users SET enabled = $1 WHERE id = $2 RETURNING id, username, roles, enabled, ip_allowlist
         ), audited AS (
          INSERT INTO audit_logs (id, actor_id, action, target_id, payload)
          SELECT $3, $4, 'account.enabled', id, jsonb_build_object('enabled', enabled) FROM written
         ) SELECT * FROM written")
         .bind(enabled).bind(user).bind(Uuid::now_v7()).bind(actor).fetch_optional(pool).await?
         .ok_or(IdentityError::NotFound)
}

pub(crate) async fn password_change_input(
    pool: &PgPool,
    id: Uuid,
) -> Result<Option<(String, bool)>, IdentityError> {
    Ok(sqlx::query_as(
        "SELECT u.password_hash, s.self_password_change
         FROM users u CROSS JOIN identity_settings s WHERE u.id = $1 AND u.enabled",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?)
}

pub(crate) enum PasswordChange {
    Changed,
    Disabled,
    Unchanged,
}

pub(crate) async fn change_password(
    pool: &PgPool,
    actor: Uuid,
    user: Uuid,
    new_hash: String,
    expected_hash: Option<String>,
) -> Result<PasswordChange, IdentityError> {
    let (allowed, changed): (bool, bool) = sqlx::query_as(
        "WITH policy AS (
          SELECT $3::text IS NULL OR COALESCE((SELECT self_password_change FROM identity_settings), false) AS allowed
         ), written AS (
          UPDATE users SET password_hash = $1
          WHERE id = $2 AND (SELECT allowed FROM policy) AND ($3::text IS NULL OR password_hash = $3)
          RETURNING id
         ), audited AS (
          INSERT INTO audit_logs (id, actor_id, action, target_id, payload)
          SELECT $4, $5, 'account.password', id, '{}'::jsonb FROM written
         ) SELECT allowed, EXISTS (SELECT FROM written) FROM policy")
        .bind(new_hash).bind(user).bind(expected_hash).bind(Uuid::now_v7()).bind(actor).fetch_one(pool).await?;
    Ok(match (allowed, changed) {
        (false, _) => PasswordChange::Disabled,
        (true, true) => PasswordChange::Changed,
        (true, false) => PasswordChange::Unchanged,
    })
}

pub(crate) async fn settings(pool: &PgPool) -> Result<Settings, IdentityError> {
    Ok(sqlx::query_as::<_, Settings>(
        "SELECT self_registration, self_password_change, ip_binding, ip_auto_bind FROM identity_settings",
    )
    .fetch_one(pool)
    .await?)
}

pub(crate) async fn set_settings(
    pool: &PgPool,
    actor: Uuid,
    value: SettingsUpdate,
) -> Result<Settings, IdentityError> {
    Ok(sqlx::query_as::<_, Settings>(
        "WITH written AS (
          UPDATE identity_settings SET self_registration = $1, self_password_change = $2, ip_binding = $3,
            ip_auto_bind = COALESCE($4, ip_auto_bind)
          RETURNING self_registration, self_password_change, ip_binding, ip_auto_bind
         ), audited AS (
          INSERT INTO audit_logs (id, actor_id, action, payload)
          SELECT $5, $6, 'identity.settings', to_jsonb(written) FROM written
         ) SELECT * FROM written")
        .bind(value.self_registration).bind(value.self_password_change).bind(value.ip_binding)
        .bind(value.ip_auto_bind).bind(Uuid::now_v7()).bind(actor).fetch_one(pool).await?)
}

pub(crate) async fn audit(
    pool: &PgPool,
    before: Option<Uuid>,
    limit: i64,
) -> Result<Vec<Audit>, IdentityError> {
    Ok(sqlx::query_as::<_, Audit>(
        "SELECT id, actor_id, action, target_id, payload, created_at FROM audit_logs
         WHERE ($1::uuid IS NULL OR id < $1) ORDER BY id DESC LIMIT $2",
    )
    .bind(before)
    .bind(limit)
    .fetch_all(pool)
    .await?)
}

pub(crate) async fn issue_token(
    pool: &PgPool,
    user: Uuid,
    hash: Vec<u8>,
    scopes: Vec<String>,
    expires_at: Option<DateTime<Utc>>,
) -> Result<Uuid, IdentityError> {
    let id = Uuid::now_v7();
    sqlx::query(
        "WITH written AS (
          INSERT INTO api_tokens (id, user_id, token_hash, scopes, expires_at) VALUES ($1, $2, $3, $4, $5) RETURNING id
         )
         INSERT INTO audit_logs (id, actor_id, action, target_id, payload)
         SELECT $6, $2, 'api_token.create', id, jsonb_build_object('scopes', to_jsonb($4::text[])) FROM written")
        .bind(id).bind(user).bind(hash).bind(scopes).bind(expires_at).bind(Uuid::now_v7()).execute(pool).await?;
    Ok(id)
}

pub(crate) async fn revoke_token(pool: &PgPool, user: Uuid, id: Uuid) -> Result<(), IdentityError> {
    let rows = sqlx::query(
        "WITH written AS (DELETE FROM api_tokens WHERE id = $1 AND user_id = $2 RETURNING id)
         INSERT INTO audit_logs (id, actor_id, action, target_id, payload)
         SELECT $3, $2, 'api_token.revoke', id, '{}'::jsonb FROM written",
    )
    .bind(id)
    .bind(user)
    .bind(Uuid::now_v7())
    .execute(pool)
    .await?
    .rows_affected();
    if rows == 0 {
        Err(IdentityError::NotFound)
    } else {
        Ok(())
    }
}

pub(crate) async fn bootstrap(
    pool: &PgPool,
    username: String,
    password_hash: String,
) -> Result<Option<User>, IdentityError> {
    Ok(sqlx::query_as::<_, User>(
        "WITH claimed AS (
           UPDATE identity_settings SET bootstrapped = true WHERE NOT bootstrapped RETURNING singleton
         ), written AS (
           INSERT INTO users (id, username, password_hash, roles)
           SELECT $1, $2, $3, ARRAY['admin', 'jury']::text[] FROM claimed
           RETURNING id, username, roles, enabled, ip_allowlist
         ), audited AS (
           INSERT INTO audit_logs (id, actor_id, action, target_id, payload)
           SELECT $4, NULL, 'account.bootstrap', id, jsonb_build_object('username', username) FROM written
         ) SELECT * FROM written")
        .bind(Uuid::now_v7()).bind(username).bind(password_hash).bind(Uuid::now_v7()).fetch_optional(pool).await?)
}
