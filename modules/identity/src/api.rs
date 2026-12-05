use std::net::{IpAddr, SocketAddr};

use crate::{
    logic::{
        accounts_tsv, basic_credentials, hash_password, password_matches, random_secret,
        token_hash, WEB_TOKEN_LIFETIME,
    },
    repo::{self, AccountInput, Credential, PasswordChange, Settings, SettingsUpdate, User},
    AuthContext, Identity, IdentityError, PasswordChangeDisabledError, Role,
};
use axum::{
    extract::{ConnectInfo, Path, Query, Request, State},
    http::{header, StatusCode},
    middleware::Next,
    response::Response,
    routing::{delete, get, patch, post, put},
    Extension, Json, Router,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

pub(crate) fn router(state: Identity) -> Router {
    Router::new()
        .route("/api/identity/login", post(login))
        .route("/api/identity/ip-login", post(ip_login))
        .route("/api/identity/register", post(register))
        .route("/api/identity/me", get(me))
        .route(
            "/api/identity/settings",
            get(get_settings).put(update_settings),
        )
        .route("/api/identity/password", put(password))
        .route("/api/identity/users", get(users))
        .route("/api/v4/users", get(legacy_users))
        .route("/api/contests/{id}/accounts.tsv", get(export_roster))
        .route("/api/identity/users/batch", post(create_batch))
        .route("/api/identity/users/{id}", put(change_account))
        .route("/api/identity/users/{id}/enabled", patch(change_enabled))
        .route("/api/identity/users/{id}/password", put(reset_password))
        .route("/api/identity/tokens", post(create_token))
        .route("/api/identity/tokens/{id}", delete(revoke_token))
        .route("/api/identity/audit", get(audit))
        .with_state(state)
}

/// Outer HTTP authentication boundary. Business routes authorize their own action from AuthContext.
pub async fn authenticate(
    State(state): State<Identity>,
    mut request: Request,
    next: Next,
) -> Result<Response, IdentityError> {
    let ip = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|v| v.0.ip());
    let mut api_token = false;
    let auth = if let Some(value) = request.headers().get(header::AUTHORIZATION) {
        let value = value.to_str().map_err(|_| IdentityError::Unauthorized)?;
        let (method, token) = value.split_once(' ').ok_or(IdentityError::Unauthorized)?;
        if method.eq_ignore_ascii_case("basic") {
            let (username, password) = basic_credentials(token)?;
            let user = check_password(&state, username, password, ip).await?;
            AuthContext {
                user_id: Some(user.id),
                roles: user.roles(),
            }
        } else if method.eq_ignore_ascii_case("bearer") && token.starts_with("dj_") {
            api_token = true;
            let credential = repo::user_by_token(&state.pool, token_hash(token))
                .await?
                .ok_or(IdentityError::Unauthorized)?;
            if !credential.user.allowed(ip) {
                return Err(IdentityError::Forbidden);
            }
            let roles = credential
                .user
                .roles()
                .into_iter()
                .filter(|role| credential.scopes.iter().any(|s| s == role.as_str()))
                .collect();
            AuthContext {
                user_id: Some(credential.user.id),
                roles,
            }
        } else if method.eq_ignore_ascii_case("bearer") {
            let user = repo::user_by_id(&state.pool, state.decode_jwt(token)?)
                .await?
                .ok_or(IdentityError::Unauthorized)?;
            if !user.allowed(ip) {
                return Err(IdentityError::Forbidden);
            }
            AuthContext {
                user_id: Some(user.id),
                roles: user.roles(),
            }
        } else {
            return Err(IdentityError::Unauthorized);
        }
    } else {
        AuthContext::anonymous()
    };
    request.extensions_mut().insert(auth);
    request.extensions_mut().insert(IsApiToken(api_token));
    Ok(next.run(request).await)
}

async fn check_password(
    state: &Identity,
    username: String,
    password: String,
    ip: Option<IpAddr>,
) -> Result<Credential, IdentityError> {
    let user = repo::user_by_name(&state.pool, &username)
        .await?
        .ok_or(IdentityError::Unauthorized)?;
    if !password_matches(password, user.password_hash.clone()).await? {
        return Err(IdentityError::Unauthorized);
    }
    if !user.allowed(ip) {
        return Err(IdentityError::Forbidden);
    }
    Ok(user)
}

#[derive(Deserialize, utoipa::ToSchema)]
struct Login {
    username: String,
    password: String,
}

#[derive(Serialize, utoipa::ToSchema)]
struct WebToken {
    access_token: String,
    token_type: &'static str,
    expires_in: u64,
}

fn web_token(state: &Identity, user: Uuid) -> Result<Json<WebToken>, IdentityError> {
    Ok(Json(WebToken {
        access_token: state.jwt(user)?,
        token_type: "Bearer",
        expires_in: WEB_TOKEN_LIFETIME,
    }))
}

/// Direct deployments set ConnectInfo using Axum's into_make_service_with_connect_info.
/// A trusted ingress should install a resolved client IP as ConnectInfo only when it controls the source.
#[utoipa::path(post, path = "/api/identity/login", tag = "identity", request_body = Login, responses((status = 200, body = WebToken), (status = 401)))]
async fn login(
    State(state): State<Identity>,
    ip: Option<Extension<ConnectInfo<SocketAddr>>>,
    Json(input): Json<Login>,
) -> Result<Json<WebToken>, IdentityError> {
    let ip = ip.map(|Extension(v)| v.0.ip());
    let user = check_password(&state, input.username, input.password, ip).await?;
    if let Some(ip) = ip {
        repo::learn_ip(&state.pool, user.id, ip).await?;
    }
    web_token(&state, user.id)
}

#[utoipa::path(post, path = "/api/identity/ip-login", tag = "identity", responses((status = 200, body = WebToken), (status = 401)))]
async fn ip_login(
    State(state): State<Identity>,
    ip: Option<Extension<ConnectInfo<SocketAddr>>>,
) -> Result<Json<WebToken>, IdentityError> {
    let address = ip
        .map(|Extension(v)| v.0.ip())
        .ok_or(IdentityError::Unauthorized)?;
    let user = repo::user_by_ip(&state.pool, address)
        .await?
        .ok_or(IdentityError::Unauthorized)?;
    web_token(&state, user.id)
}

#[utoipa::path(get, path = "/api/identity/me", tag = "identity", responses((status = 200, body = AuthContext)))]
async fn me(Extension(auth): Extension<AuthContext>) -> Json<AuthContext> {
    Json(auth)
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct NewAccount {
    pub user: User,
    pub generated_password: Option<String>,
}

pub(crate) struct PreparedAccounts {
    rows: Value,
    generated: std::collections::HashMap<Uuid, String>,
}

impl PreparedAccounts {
    pub(crate) async fn write<'e>(
        mut self,
        db: impl sqlx::PgExecutor<'e>,
        actor: Option<Uuid>,
        registration: bool,
    ) -> Result<Vec<NewAccount>, IdentityError> {
        let users = repo::create_accounts(db, self.rows, actor, registration).await?;
        Ok(users
            .into_iter()
            .map(|user| NewAccount {
                generated_password: self.generated.remove(&user.id),
                user,
            })
            .collect())
    }
}

pub(crate) async fn prepare_accounts(
    accounts: Vec<AccountInput>,
) -> Result<PreparedAccounts, IdentityError> {
    // Argon2 work is sequential per import so a large roster does not saturate the process's hash workers.
    if accounts.is_empty() {
        return Err(IdentityError::Invalid("empty_account_batch"));
    }
    let mut rows = Vec::with_capacity(accounts.len());
    let mut generated = std::collections::HashMap::with_capacity(accounts.len());
    for account in accounts {
        repo::validate_account(&account)?;
        let id = Uuid::now_v7();
        let explicit = account.password.is_some();
        let password = account.password.unwrap_or_else(random_secret);
        let password_hash = hash_password(password.clone()).await?;
        if !explicit {
            generated.insert(id, password);
        }
        rows.push(json!({
            "audit_id": Uuid::now_v7(), "id": id, "username": account.username,
            "password_hash": password_hash, "roles": account.roles, "ip_allowlist": account.ip_allowlist,
        }));
    }
    Ok(PreparedAccounts {
        rows: Value::Array(rows),
        generated,
    })
}

async fn write_accounts(
    state: &Identity,
    accounts: Vec<AccountInput>,
    actor: Option<Uuid>,
    registration: bool,
) -> Result<Vec<NewAccount>, IdentityError> {
    prepare_accounts(accounts)
        .await?
        .write(&state.pool, actor, registration)
        .await
}

#[utoipa::path(post, path = "/api/identity/register", tag = "identity", request_body = Login, responses((status = 201, body = User), (status = 403), (status = 409)))]
async fn register(
    State(state): State<Identity>,
    Json(input): Json<Login>,
) -> Result<(StatusCode, Json<User>), IdentityError> {
    let input = AccountInput {
        username: input.username,
        password: Some(input.password),
        roles: vec![Role::Team],
        ip_allowlist: vec![],
    };
    let user = write_accounts(&state, vec![input], None, true)
        .await?
        .pop()
        .ok_or(IdentityError::Forbidden)?
        .user;
    Ok((StatusCode::CREATED, Json(user)))
}

#[utoipa::path(get, path = "/api/identity/settings", tag = "identity", responses((status = 200, body = Settings)))]
async fn get_settings(State(state): State<Identity>) -> Result<Json<Settings>, IdentityError> {
    Ok(Json(repo::settings(&state.pool).await?))
}

#[utoipa::path(put, path = "/api/identity/settings", tag = "identity", request_body = SettingsUpdate, responses((status = 200, body = Settings), (status = 403)))]
async fn update_settings(
    State(state): State<Identity>,
    Extension(auth): Extension<AuthContext>,
    Json(input): Json<SettingsUpdate>,
) -> Result<Json<Settings>, IdentityError> {
    let actor = auth.require(Role::Admin)?;
    Ok(Json(repo::set_settings(&state.pool, actor, input).await?))
}

#[utoipa::path(get, path = "/api/identity/users", tag = "identity", responses((status = 200, body = [User]), (status = 403)))]
async fn users(
    State(state): State<Identity>,
    Extension(auth): Extension<AuthContext>,
) -> Result<Json<Vec<User>>, IdentityError> {
    auth.require(Role::Admin)?;
    Ok(Json(repo::users(&state.pool).await?))
}

/// Legacy DOMjudge account listing used by BAPCtools to detect team association.
#[utoipa::path(get, path = "/api/v4/users", tag = "identity", responses((status = 200, body = [repo::LegacyUser]), (status = 401), (status = 403)))]
async fn legacy_users(
    State(state): State<Identity>,
    Extension(auth): Extension<AuthContext>,
) -> Result<Json<Vec<repo::LegacyUser>>, IdentityError> {
    if !auth.has(Role::Admin) {
        auth.require(Role::ApiReader)?;
    }
    Ok(Json(repo::legacy_users(&state.pool).await?))
}

/// Enabled contest Team accounts and global admin/jury/balloon accounts.
/// Legacy TSV holds one role per account. A manually configured single Team IP is optional.
#[utoipa::path(
    get, path = "/api/contests/{id}/accounts.tsv", tag = "identity",
    params(("id" = Uuid, Path)),
    responses(
        (status = 200, body = String, content_type = "text/tab-separated-values",
         description = "Roster export. Password fields are empty; fill them before legacy import."),
        (status = 401), (status = 403), (status = 404)
    )
)]
async fn export_roster(
    State(state): State<Identity>,
    Extension(auth): Extension<AuthContext>,
    Path(contest): Path<Uuid>,
) -> Result<impl axum::response::IntoResponse, IdentityError> {
    auth.require(Role::Admin)?;
    let rows = repo::contest_roster(&state.pool, contest).await?;
    Ok((
        [
            (
                header::CONTENT_TYPE,
                "text/tab-separated-values; charset=utf-8",
            ),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=accounts.tsv",
            ),
        ],
        accounts_tsv(rows),
    ))
}

#[derive(Deserialize, utoipa::ToSchema)]
struct Batch {
    accounts: Vec<AccountInput>,
}

#[utoipa::path(post, path = "/api/identity/users/batch", tag = "identity", request_body = Batch, responses((status = 201, body = [NewAccount]), (status = 403), (status = 409)))]
async fn create_batch(
    State(state): State<Identity>,
    Extension(auth): Extension<AuthContext>,
    Json(input): Json<Batch>,
) -> Result<(StatusCode, Json<Vec<NewAccount>>), IdentityError> {
    let actor = auth.require(Role::Admin)?;
    Ok((
        StatusCode::CREATED,
        Json(write_accounts(&state, input.accounts, Some(actor), false).await?),
    ))
}

#[derive(Deserialize, utoipa::ToSchema)]
struct AccountUpdate {
    username: String,
    roles: Vec<Role>,
    ip_allowlist: Vec<String>,
}

#[utoipa::path(put, path = "/api/identity/users/{id}", tag = "identity",
    request_body = AccountUpdate, params(("id" = Uuid, Path)),
    responses((status = 200, body = User), (status = 403), (status = 404), (status = 409)))]
async fn change_account(
    State(state): State<Identity>,
    Extension(auth): Extension<AuthContext>,
    Path(id): Path<Uuid>,
    Json(input): Json<AccountUpdate>,
) -> Result<Json<User>, IdentityError> {
    let actor = auth.require(Role::Admin)?;
    repo::validate_account_fields(&input.username, &input.ip_allowlist)?;
    let roles = input
        .roles
        .into_iter()
        .map(|role| role.as_str().to_owned())
        .collect();
    Ok(Json(
        repo::change_account(
            &state.pool,
            actor,
            id,
            input.username,
            roles,
            input.ip_allowlist,
        )
        .await?,
    ))
}

#[derive(Deserialize, utoipa::ToSchema)]
struct Enabled {
    enabled: bool,
}

#[utoipa::path(patch, path = "/api/identity/users/{id}/enabled", tag = "identity", request_body = Enabled, params(("id" = Uuid, Path)), responses((status = 200, body = User), (status = 403), (status = 404)))]
async fn change_enabled(
    State(state): State<Identity>,
    Extension(auth): Extension<AuthContext>,
    Path(id): Path<Uuid>,
    Json(input): Json<Enabled>,
) -> Result<Json<User>, IdentityError> {
    let actor = auth.require(Role::Admin)?;
    Ok(Json(
        repo::change_enabled(&state.pool, actor, id, input.enabled).await?,
    ))
}

#[derive(Deserialize, utoipa::ToSchema)]
struct Password {
    current_password: String,
    new_password: String,
}

#[utoipa::path(put, path = "/api/identity/password", tag = "identity", request_body = Password, responses((status = 204), (status = 401), (status = 403, description = "Self-service password change is disabled", body = inline(PasswordChangeDisabledError)), (status = 409)))]
async fn password(
    State(state): State<Identity>,
    Extension(auth): Extension<AuthContext>,
    Json(input): Json<Password>,
) -> Result<StatusCode, IdentityError> {
    let id = auth.user_id.ok_or(IdentityError::Unauthorized)?;
    let (current_hash, allowed) = repo::password_change_input(&state.pool, id)
        .await?
        .ok_or(IdentityError::Unauthorized)?;
    if !allowed {
        return Err(IdentityError::SelfPasswordChangeDisabled);
    }
    if !password_matches(input.current_password, current_hash.clone()).await? {
        return Err(IdentityError::Unauthorized);
    }
    let new = hash_password(input.new_password).await?;
    match repo::change_password(&state.pool, id, id, new, Some(current_hash)).await? {
        PasswordChange::Changed => Ok(StatusCode::NO_CONTENT),
        PasswordChange::Disabled => Err(IdentityError::SelfPasswordChangeDisabled),
        PasswordChange::Unchanged => Err(IdentityError::Conflict),
    }
}

#[derive(Deserialize, utoipa::ToSchema)]
struct ResetPassword {
    new_password: String,
}

#[utoipa::path(put, path = "/api/identity/users/{id}/password", tag = "identity", request_body = ResetPassword, params(("id" = Uuid, Path)), responses((status = 204), (status = 403), (status = 404)))]
async fn reset_password(
    State(state): State<Identity>,
    Extension(auth): Extension<AuthContext>,
    Path(id): Path<Uuid>,
    Json(input): Json<ResetPassword>,
) -> Result<StatusCode, IdentityError> {
    let actor = auth.require(Role::Admin)?;
    let new = hash_password(input.new_password).await?;
    if matches!(
        repo::change_password(&state.pool, actor, id, new, None).await?,
        PasswordChange::Changed
    ) {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(IdentityError::NotFound)
    }
}

#[derive(Clone, Copy)]
struct IsApiToken(bool);

#[derive(Deserialize, utoipa::ToSchema)]
struct TokenInput {
    scopes: Vec<Role>,
    expires_at: Option<DateTime<Utc>>,
}
#[derive(Serialize, utoipa::ToSchema)]
struct TokenOutput {
    id: Uuid,
    token: String,
}

#[utoipa::path(post, path = "/api/identity/tokens", tag = "identity", request_body = TokenInput, responses((status = 201, body = TokenOutput), (status = 403)))]
async fn create_token(
    State(state): State<Identity>,
    Extension(auth): Extension<AuthContext>,
    Extension(api_token): Extension<IsApiToken>,
    Json(input): Json<TokenInput>,
) -> Result<(StatusCode, Json<TokenOutput>), IdentityError> {
    let user = auth.user_id.ok_or(IdentityError::Unauthorized)?;
    if api_token.0 {
        return Err(IdentityError::Forbidden);
    }
    if input.scopes.is_empty() {
        return Err(IdentityError::Invalid("empty_scopes"));
    }
    if !input.scopes.iter().all(|scope| auth.has(*scope)) {
        return Err(IdentityError::Forbidden);
    }
    if input.expires_at.is_some_and(|time| time <= Utc::now()) {
        return Err(IdentityError::Invalid("expired_token_date"));
    }
    let token = format!("dj_{}", random_secret());
    let id = repo::issue_token(
        &state.pool,
        user,
        token_hash(&token),
        input.scopes.iter().map(|r| r.as_str().to_owned()).collect(),
        input.expires_at,
    )
    .await?;
    Ok((StatusCode::CREATED, Json(TokenOutput { id, token })))
}

#[utoipa::path(delete, path = "/api/identity/tokens/{id}", tag = "identity", params(("id" = Uuid, Path)), responses((status = 204), (status = 404)))]
async fn revoke_token(
    State(state): State<Identity>,
    Extension(auth): Extension<AuthContext>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, IdentityError> {
    let user = auth.user_id.ok_or(IdentityError::Unauthorized)?;
    repo::revoke_token(&state.pool, user, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct AuditQuery {
    before: Option<Uuid>,
    limit: Option<i64>,
}

#[utoipa::path(get, path = "/api/identity/audit", tag = "identity", params(AuditQuery), responses((status = 200, body = [repo::Audit]), (status = 403)))]
async fn audit(
    State(state): State<Identity>,
    Extension(auth): Extension<AuthContext>,
    Query(input): Query<AuditQuery>,
) -> Result<Json<Vec<repo::Audit>>, IdentityError> {
    auth.require(Role::Admin)?;
    Ok(Json(
        repo::audit(
            &state.pool,
            input.before,
            input.limit.unwrap_or(50).clamp(1, 250),
        )
        .await?,
    ))
}

#[derive(utoipa::OpenApi)]
#[openapi(
    paths(
        login,
        ip_login,
        register,
        me,
        get_settings,
        update_settings,
        users,
        legacy_users,
        export_roster,
        create_batch,
        change_account,
        change_enabled,
        password,
        reset_password,
        create_token,
        revoke_token,
        audit
    ),
    components(schemas(
        Login,
        WebToken,
        User,
        AuthContext,
        Role,
        Settings,
        SettingsUpdate,
        Batch,
        AccountInput,
        NewAccount,
        AccountUpdate,
        Enabled,
        Password,
        ResetPassword,
        TokenInput,
        TokenOutput,
        repo::Audit,
        repo::LegacyUser
    ))
)]
pub(crate) struct IdentityApi;
