use std::{
    fmt::Display,
    net::{IpAddr, SocketAddr},
    time::Duration,
};

use axum::{
    extract::{ConnectInfo, DefaultBodyLimit, Path, Query, Request, State},
    http::{header, HeaderMap, StatusCode},
    middleware::Next,
    response::{IntoResponse, Redirect, Response},
    routing::{get, post},
    Form, Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::{
    db::{self, DbPool},
    deployment::{deployment, PublicUrlSource},
    oidc::{self, OidcConfig},
    redis::StateStore,
};

use super::{errors::ApiError, rate_limit, rbac, zitadel, AppState};

const SESSION_COOKIE: &str = "codasaurus_session";

fn zitadel_managed() -> bool {
    std::env::var("CODASAURUS_AUTH_MODE")
        .map(|mode| mode.eq_ignore_ascii_case("zitadel"))
        .unwrap_or(false)
}

/// Provider-managed auth is only active once the provider can actually start
/// an OIDC flow. This keeps a fresh/local install recoverable when the
/// optional ZITADEL mode is selected before its client credentials exist.
pub(super) async fn provider_managed(pool: &DbPool) -> Result<bool, ApiError> {
    if !zitadel_managed() {
        return Ok(false);
    }
    Ok(OidcConfig::resolve(pool)
        .await
        .map_err(ApiError::internal_error)?
        .is_some())
}

/// Password sign-in closes by default once an identity provider is configured.
/// `CODASAURUS_ALLOW_PASSWORD_LOGIN=1` keeps a recovery path for local admins.
pub(crate) async fn password_login_enabled(pool: &DbPool) -> bool {
    let provider_configured = OidcConfig::resolve(pool)
        .await
        .is_ok_and(|config| config.is_some());
    !provider_configured
        || std::env::var("CODASAURUS_ALLOW_PASSWORD_LOGIN").is_ok_and(|value| value.trim() == "1")
}

fn login_rate_limit() -> u32 {
    crate::env::u32("CODASAURUS_LOGIN_RATE_LIMIT", 10)
}

fn login_rate_window() -> Duration {
    Duration::from_secs(crate::env::u64("CODASAURUS_LOGIN_RATE_WINDOW_SECS", 900))
}

#[derive(Deserialize)]
pub struct LoginBody {
    pub email: String,
    pub password: String,
}

#[derive(Serialize)]
pub struct LoginResponse {
    pub user: UserInfo,
}

#[derive(Serialize)]
pub struct MeResponse {
    pub authenticated: bool,
    pub user: Option<UserInfo>,
}

#[derive(Serialize)]
pub struct UserInfo {
    pub email: String,
    pub role: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auth_provider: Option<String>,
    #[serde(default)]
    pub is_bootstrap: bool,
    pub(crate) capabilities: Vec<rbac::Capability>,
}

#[derive(Deserialize)]
pub struct AcceptInviteBody {
    pub email: Option<String>,
    pub password: String,
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/login", post(login))
        .route("/me", get(me))
        .route("/logout", post(logout))
        .route("/oidc/status", get(oidc_status))
        .route("/oidc/login", get(oidc_login))
        .route("/oidc/callback", get(oidc_callback))
        .route("/github/start", get(super::github_auth::github_start))
        .route("/github/callback", get(super::github_auth::github_callback))
        .route(
            "/oidc/backchannel-logout",
            post(oidc_backchannel_logout).layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route(
            "/zitadel/events",
            post(zitadel::receive_event).layer(DefaultBodyLimit::max(64 * 1024)),
        )
        .route("/invite/{token}", get(invite_info))
        .route("/invite/{token}/accept", post(accept_invite))
}

/// Extract the session token from the Cookie header.
pub(crate) fn extract_token(headers: &HeaderMap) -> Option<String> {
    let cookie = headers.get(header::COOKIE)?.to_str().ok()?;

    cookie.split(';').find_map(|pair| {
        let (name, value) = pair.trim().split_once('=')?;
        (name == SESSION_COOKIE).then(|| value.to_owned())
    })
}

/// Explicit secure-cookie settings take precedence over the public URL scheme.
/// A configured plain-HTTP URL opts out of `Secure` for local installations;
/// an unset URL stays secure by default.
pub(crate) fn cookie_should_be_secure() -> bool {
    if std::env::var("CODASAURUS_SECURE_COOKIES")
        .ok()
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
    {
        return true;
    }
    if std::env::var("CODASAURUS_INSECURE_COOKIES")
        .ok()
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
    {
        return false;
    }
    let config = deployment();
    secure_cookie_for(&config.public_url(), config.public_url_source())
}

fn secure_cookie_for(public_url: &str, source: PublicUrlSource) -> bool {
    source == PublicUrlSource::Default || public_url.to_ascii_lowercase().starts_with("https://")
}

pub(crate) fn session_cookie(token: &str, max_age: impl Display) -> String {
    let mut cookie =
        format!("{SESSION_COOKIE}={token}; HttpOnly; Path=/; Max-Age={max_age}; SameSite=Lax");
    if cookie_should_be_secure() {
        cookie.push_str("; Secure");
    }
    cookie
}

fn set_cookie(token: &str) -> String {
    session_cookie(token, db::sessions::max_age_secs())
}

fn clear_cookie() -> String {
    session_cookie("", 0)
}

fn session_error(error: sqlx::Error) -> ApiError {
    match error {
        sqlx::Error::RowNotFound => ApiError::unauthorized("Authentication required"),
        error => ApiError::internal_error(error),
    }
}

fn auth_rate_key(peer: IpAddr, headers: &HeaderMap, email: &str) -> String {
    let ip = rate_limit::client_ip(peer, headers, rate_limit::trusted_proxies());
    let digest = Sha256::digest(format!("{ip}\0{}", email.trim().to_lowercase()).as_bytes());
    format!("rl:auth:{}", hex::encode(digest))
}

async fn check_auth_rate_limit(
    store: &StateStore,
    peer: IpAddr,
    headers: &HeaderMap,
    email: &str,
) -> Result<(), ApiError> {
    rate_limit::check(
        store,
        &auth_rate_key(peer, headers, email),
        login_rate_limit(),
        login_rate_window(),
    )
    .await
    .map_err(|retry_after| {
        let minutes = (login_rate_window().as_secs() / 60).max(1);
        ApiError::too_many_requests_after(
            format!("Too many attempts. Try again in {minutes} minutes."),
            retry_after.as_secs().max(1),
        )
    })
}

pub(crate) async fn require_session(
    pool: &DbPool,
    headers: &HeaderMap,
) -> Result<String, StatusCode> {
    let token = extract_token(headers).ok_or(StatusCode::UNAUTHORIZED)?;
    db::sessions::get_session(pool, &token)
        .await
        .map_err(|_| StatusCode::UNAUTHORIZED)?
        .ok_or(StatusCode::UNAUTHORIZED)
}

/// Axum middleware that requires a valid session cookie.
pub async fn auth_middleware(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Result<Response, ApiError> {
    require_session(&state.pool, req.headers())
        .await
        .map_err(|_| ApiError::unauthorized("Authentication required"))?;
    Ok(next.run(req).await)
}

/// POST /api/auth/login
#[utoipa::path(
    post,
    path = "/api/auth/login",
    tag = "auth",
    responses((status = 200, description = "OK"))
)]
pub(crate) async fn login(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<LoginBody>,
) -> Result<impl IntoResponse, ApiError> {
    if !password_login_enabled(&state.pool).await {
        if provider_managed(&state.pool).await? {
            return Err(ApiError::gone(
                "Local password sign-in is disabled; use the configured ZITADEL sign-in",
            ));
        }
        return Err(ApiError::forbidden(
            "Password sign-in is disabled; use the identity provider",
        ));
    }
    check_auth_rate_limit(&state.redis, peer.ip(), &headers, &body.email).await?;

    let user = db::users::verify_password(&state.pool, &body.email, &body.password)
        .await
        .ok()
        .flatten()
        .ok_or_else(|| ApiError::unauthorized("Invalid email or password"))?;

    // A session row is the login — failing to create one must fail the
    // request, not return 200 with a cleared cookie that looks logged out.
    let token = db::sessions::create_session(&state.pool, &user.email)
        .await
        .map_err(session_error)?;
    let user = db::sessions::get_session_user(&state.pool, &token)
        .await
        .map_err(ApiError::internal_error)?
        .ok_or_else(|| ApiError::unauthorized("Authentication required"))?;
    db::audit::log_organization_event(
        &state.pool,
        &user.organization_id,
        "user.login",
        &user.email,
        "user",
        None,
    )
    .await;
    let cookie = set_cookie(&token);

    Ok((
        [(header::SET_COOKIE, cookie)],
        Json(LoginResponse {
            user: UserInfo {
                email: user.email,
                role: rbac::normalize_role(&user.role).to_string(),
                auth_provider: None,
                is_bootstrap: user.is_bootstrap,
                capabilities: rbac::effective_grants(&user.role, &user.capabilities),
            },
        }),
    ))
}

/// GET /api/auth/me
#[utoipa::path(
    get,
    path = "/api/auth/me",
    tag = "auth",
    responses((status = 200, description = "OK"))
)]
pub(crate) async fn me(State(state): State<AppState>, headers: HeaderMap) -> Json<MeResponse> {
    let user = match extract_token(&headers) {
        Some(token) => db::sessions::get_session_user(&state.pool, &token)
            .await
            .ok()
            .flatten(),
        None => None,
    }
    .map(|user| UserInfo {
        email: user.email,
        role: rbac::normalize_role(&user.role).to_string(),
        auth_provider: Some(user.auth_provider),
        is_bootstrap: user.is_bootstrap,
        capabilities: rbac::effective_grants(&user.role, &user.capabilities),
    });

    Json(MeResponse {
        authenticated: user.is_some(),
        user,
    })
}

/// POST /api/auth/logout
#[utoipa::path(
    post,
    path = "/api/auth/logout",
    tag = "auth",
    responses((status = 200, description = "OK"))
)]
pub(crate) async fn logout(State(state): State<AppState>, headers: HeaderMap) -> impl IntoResponse {
    if let Some(token) = extract_token(&headers) {
        let _ = db::sessions::delete_session(&state.pool, &token).await;
    }
    (
        [(header::SET_COOKIE, clear_cookie())],
        Json(json!({ "status": "ok" })),
    )
}

#[utoipa::path(
    get,
    path = "/api/auth/oidc/status",
    tag = "auth",
    responses(
        (status = 200, description = "OK"),
        (status = 401, description = "Authentication required")
    )
)]
pub(crate) async fn oidc_status(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let enabled = OidcConfig::resolve(&state.pool)
        .await
        .map_err(ApiError::internal_error)?
        .is_some();
    let managed = enabled && zitadel_managed();
    Ok(Json(json!({
        "enabled": enabled,
        "provider": if zitadel_managed() { "zitadel" } else { "oidc" },
        "managed_by_provider": managed,
        "local_password_enabled": password_login_enabled(&state.pool).await,
        "github_oauth_enabled": super::github_auth::github_oauth_enabled(&deployment()),
    })))
}

fn oidc_login_error(err: impl Display) -> ApiError {
    tracing::error!(error = %err, "failed to start OIDC sign-in");
    ApiError::bad_request("Unable to start sign-in")
}

#[derive(Deserialize)]
pub(crate) struct OidcLoginParams {
    idp: Option<String>,
}

/// ZITADEL organization ids and names are limited to these characters.
fn valid_idp(idp: &str) -> bool {
    idp.len() <= 255
        && idp
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

#[utoipa::path(
    get,
    path = "/api/auth/oidc/login",
    tag = "auth",
    responses(
        (status = 200, description = "OK"),
        (status = 401, description = "Authentication required")
    )
)]
pub(crate) async fn oidc_login(
    State(state): State<AppState>,
    Query(params): Query<OidcLoginParams>,
) -> Result<impl IntoResponse, ApiError> {
    let idp = params.idp.as_deref().filter(|idp| !idp.is_empty());
    if idp.is_some_and(|idp| !valid_idp(idp)) {
        return Err(ApiError::bad_request("Invalid identity provider"));
    }
    let cfg = OidcConfig::resolve(&state.pool)
        .await
        .map_err(ApiError::internal_error)?
        .ok_or_else(|| ApiError::bad_request("OIDC is not configured"))?;
    let resolved_idp = oidc::resolve_idp(&state.pool, idp)
        .await
        .map_err(ApiError::internal_error)?;
    let (url, _state) = oidc::authorization_url(&cfg, &state.redis, resolved_idp.as_deref())
        .await
        .map_err(oidc_login_error)?;
    Ok(Redirect::temporary(&url))
}

#[derive(Deserialize)]
pub(crate) struct OidcCallbackParams {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

#[utoipa::path(
    get,
    path = "/api/auth/oidc/callback",
    tag = "auth",
    responses(
        (status = 200, description = "OK"),
        (status = 401, description = "Authentication required")
    )
)]
pub(crate) async fn oidc_callback(
    State(state): State<AppState>,
    Query(params): Query<OidcCallbackParams>,
) -> Result<impl IntoResponse, ApiError> {
    if let Some(err) = params.error {
        return Err(ApiError::upstream("OIDC sign-in was rejected", err));
    }
    let code = params
        .code
        .ok_or_else(|| ApiError::bad_request("missing code"))?;
    let state_param = params
        .state
        .ok_or_else(|| ApiError::bad_request("missing state"))?;
    let code_verifier = oidc::take_pending(&state.redis, &state_param)
        .await
        .ok_or_else(|| ApiError::bad_request("invalid or expired OIDC state"))?;
    let cfg = OidcConfig::resolve(&state.pool)
        .await
        .map_err(ApiError::internal_error)?
        .ok_or_else(|| ApiError::bad_request("OIDC is not configured"))?;
    let identity = oidc::exchange_code(&cfg, &code, &code_verifier)
        .await
        .map_err(|_| ApiError::bad_request("Unable to verify the identity provider response"))?;
    let email = db::identities::resolve_oidc_sign_in(
        &state.pool,
        &identity.issuer,
        &identity.subject,
        identity.verified_email.as_deref(),
        deployment().oidc_allow_open_join(),
        &identity.role,
    )
    .await
    .map_err(ApiError::internal_error)?
    .ok_or_else(|| ApiError::forbidden("Sign-in could not be completed for this identity"))?;
    let token = db::sessions::create_oidc_session(
        &state.pool,
        &email,
        &identity.issuer,
        &identity.subject,
        identity.session_id.as_deref(),
        identity.issued_at,
    )
    .await
    .map_err(session_error)?;
    let session_user = db::sessions::get_session_user(&state.pool, &token)
        .await?
        .ok_or_else(|| ApiError::unauthorized("Authentication required"))?;
    db::audit::log_organization_event(
        &state.pool,
        &session_user.organization_id,
        "user.login",
        &email,
        "user",
        None,
    )
    .await;
    let cookie = set_cookie(&token);
    Ok((
        StatusCode::SEE_OTHER,
        [
            (header::SET_COOKIE, cookie),
            (header::LOCATION, "/#/app/dashboard".into()),
        ],
    ))
}

#[derive(Deserialize)]
pub(crate) struct BackchannelLogoutBody {
    logout_token: String,
}

#[utoipa::path(
    post,
    path = "/api/auth/oidc/backchannel-logout",
    tag = "auth",
    responses(
        (status = 200, description = "Provider session signed out"),
        (status = 400, description = "Invalid logout token")
    )
)]
pub(crate) async fn oidc_backchannel_logout(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Form(body): Form<BackchannelLogoutBody>,
) -> Result<impl IntoResponse, ApiError> {
    let config = OidcConfig::resolve(&state.pool)
        .await
        .map_err(ApiError::internal_error)?
        .ok_or_else(|| ApiError::not_found("OIDC is not configured"))?;
    rate_limit::check_webhook_rate_limit(&state.redis, peer.ip(), &headers).await?;
    let logout = oidc::verify_logout_token(&config, &body.logout_token)
        .await
        .map_err(|_| ApiError::bad_request("Invalid OIDC logout token"))?;
    db::sessions::revoke_oidc_sessions(&state.pool, &config.issuer, &logout).await?;
    Ok((StatusCode::OK, [(header::CACHE_CONTROL, "no-store")]))
}

pub(super) async fn invite_requires_oidc(
    pool: &DbPool,
    organization_id: &str,
) -> Result<bool, ApiError> {
    if organization_id != db::DEFAULT_ORGANIZATION_ID {
        return Ok(true);
    }
    provider_managed(pool).await
}

/// GET /api/auth/invite/:token
#[utoipa::path(
    get,
    path = "/api/auth/invite/{token}",
    tag = "auth",
    params(("token" = String, Path, description = "Invite token")),
    responses(
        (status = 200, description = "OK"),
        (status = 401, description = "Authentication required")
    )
)]
pub(crate) async fn invite_info(
    State(state): State<AppState>,
    Path(token): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let invite = db::invites::get_pending_by_token(&state.pool, &token)
        .await?
        .ok_or_else(|| ApiError::not_found("Invite not found or expired"))?;
    Ok(Json(json!({
        "email": invite.email,
        "role": invite.role,
        "expires_at": invite.expires_at,
        "email_locked": invite.email.is_some(),
        "requires_oidc": invite_requires_oidc(&state.pool, &invite.organization_scope).await?,
    })))
}

fn resolve_invite_email(locked: Option<&str>, provided: Option<&str>) -> Result<String, ApiError> {
    let provided = provided
        .map(|email| email.trim().to_lowercase())
        .filter(|email| !email.is_empty());

    if let Some(locked) = locked {
        if provided.is_some_and(|email| email != locked.to_lowercase()) {
            return Err(ApiError::bad_request(
                "This invite is locked to a different email",
            ));
        }
        return Ok(locked.to_owned());
    }

    let email = provided.ok_or_else(|| ApiError::bad_request("Email is required"))?;
    if !email.contains('@') {
        return Err(ApiError::bad_request("Invalid email address"));
    }
    Ok(email)
}

fn invite_accept_error(error: sqlx::Error) -> ApiError {
    match &error {
        sqlx::Error::Database(db_error) if db_error.message().contains("UNIQUE") => {
            ApiError::bad_request("A user with that email already exists")
        }
        sqlx::Error::Protocol(message) if message.starts_with("Invite not found") => {
            ApiError::upstream("Invalid or expired invite", message)
        }
        sqlx::Error::Protocol(message) if message.starts_with("Account already belongs") => {
            ApiError::upstream("Account already belongs to another user", message)
        }
        _ => ApiError::internal_error(error),
    }
}

/// POST /api/auth/invite/:token/accept
#[utoipa::path(
    post,
    path = "/api/auth/invite/{token}/accept",
    tag = "auth",
    params(("token" = String, Path, description = "Invite token")),
    responses(
        (status = 200, description = "OK"),
        (status = 401, description = "Authentication required")
    )
)]
pub(crate) async fn accept_invite(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(token): Path<String>,
    Json(body): Json<AcceptInviteBody>,
) -> Result<impl IntoResponse, ApiError> {
    let invite = db::invites::get_pending_by_token(&state.pool, &token)
        .await?
        .ok_or_else(|| ApiError::not_found("Invite not found or expired"))?;
    if invite_requires_oidc(&state.pool, &invite.organization_scope).await? {
        return Err(ApiError::gone(
            "Sign in with the identity provider using the invited email",
        ));
    }

    let email = resolve_invite_email(invite.email.as_deref(), body.email.as_deref())?;

    check_auth_rate_limit(&state.redis, peer.ip(), &headers, &email).await?;

    let existing = if db::users::get_user_by_email(&state.pool, &email)
        .await?
        .is_some()
    {
        let account = db::users::verify_local_account(&state.pool, &email, &body.password)
            .await?
            .ok_or_else(|| ApiError::unauthorized("Sign in with the account's current password"))?;
        Some(account)
    } else {
        db::users::validate_password_policy(&body.password, &email)
            .map_err(ApiError::bad_request)?;
        None
    };
    let user = db::invites::accept_local(
        &state.pool,
        &invite,
        &email,
        &body.password,
        existing.as_ref(),
    )
    .await
    .map_err(invite_accept_error)?;

    let session = db::sessions::create_session(&state.pool, &user.email)
        .await
        .map_err(session_error)?;
    db::audit::log_event(
        &state.pool,
        &invite.organization_scope,
        "user.accept",
        Some(&user.email),
        Some("invite"),
        Some(invite.id),
    )
    .await;

    Ok((
        [(header::SET_COOKIE, set_cookie(&session))],
        Json(json!({
            "user": {
                "email": user.email,
                "role": user.role,
            }
        })),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::BodyExt;

    #[test]
    fn extract_token_preserves_cookie_parsing_behavior() {
        let mut headers = HeaderMap::new();
        assert_eq!(extract_token(&headers), None);

        for (cookie, expected) in [
            ("other=value", None),
            ("malformed; codasaurus_session=abc=def", Some("abc=def")),
            (
                "codasaurus_session=first; codasaurus_session=second",
                Some("first"),
            ),
            ("codasaurus_session=", Some("")),
            ("codasaurus_session =abc", None),
            ("other=abc;  codasaurus_session=token  ", Some("token")),
        ] {
            headers.insert(header::COOKIE, cookie.parse().unwrap());
            assert_eq!(extract_token(&headers).as_deref(), expected);
        }
    }

    #[test]
    fn resolve_invite_email_preserves_locked_email() {
        let locked = Some("Owner@Example.com");
        for provided in [None, Some("  "), Some(" owner@example.com ")] {
            assert_eq!(
                resolve_invite_email(locked, provided).ok().as_deref(),
                locked,
            );
        }
        assert!(resolve_invite_email(locked, Some("other@example.com")).is_err());
    }

    #[test]
    fn resolve_invite_email_validates_unlocked_email() {
        assert_eq!(
            resolve_invite_email(None, Some(" User@Example.com "))
                .ok()
                .as_deref(),
            Some("user@example.com"),
        );
        for provided in [None, Some("  "), Some("invalid")] {
            assert!(resolve_invite_email(None, provided).is_err());
        }
        // Preserve the existing minimal validation, not a stricter email policy.
        assert_eq!(
            resolve_invite_email(None, Some("@")).ok().as_deref(),
            Some("@")
        );
    }

    #[test]
    fn secure_cookie_defaults_to_secure_without_public_url() {
        assert!(secure_cookie_for(
            "http://localhost:3000",
            PublicUrlSource::Default
        ));
        assert!(!secure_cookie_for(
            "http://example.com",
            PublicUrlSource::Environment
        ));
        assert!(secure_cookie_for(
            "https://example.com",
            PublicUrlSource::Environment
        ));
    }

    #[test]
    fn set_cookie_includes_httponly() {
        let c = set_cookie("abc");
        assert!(c.contains("HttpOnly"));
        assert!(c.contains("SameSite=Lax"));
    }

    #[tokio::test]
    async fn oidc_login_redis_error_body_omits_detail() {
        let err = oidc_login_error(anyhow::anyhow!("SENTINEL_OIDC_REDIS_DETAIL"));
        let body = String::from_utf8(
            err.into_response()
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(
            !body.contains("SENTINEL_OIDC_REDIS_DETAIL"),
            "response leaked Redis detail: {body}"
        );
        assert_eq!(body, r#"{"error":"Unable to start sign-in"}"#);
    }
}
