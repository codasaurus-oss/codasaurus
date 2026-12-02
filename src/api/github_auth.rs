//! Direct GitHub OAuth sign-in, independent of any OIDC identity provider.

use std::time::Duration;

use axum::{
    extract::{Query, State},
    http::{header, HeaderMap, HeaderName, StatusCode},
};
use serde::{de::DeserializeOwned, Deserialize};

use crate::{
    db::{self, DbPool},
    deployment::{deployment, DeploymentConfig},
    redis::StateStore,
};

use super::{auth, errors::ApiError, AppState};

const AUTHORIZE_URL: &str = "https://github.com/login/oauth/authorize";
const TOKEN_URL: &str = "https://github.com/login/oauth/access_token";
const API_BASE: &str = "https://api.github.com";
const ISSUER: &str = "https://github.com";
const SCOPES: &str = "read:user user:email read:org";
const STATE_COOKIE: &str = "codasaurus_github_oauth_state";
const STATE_TTL: Duration = Duration::from_secs(600);

/// GitHub HTTP calls are parameterizable so tests can point them at a local mock.
pub struct GithubClient {
    pub http: reqwest::Client,
    pub api_base: String,
    pub token_url: String,
}

impl Default for GithubClient {
    fn default() -> Self {
        Self {
            http: reqwest::Client::new(),
            api_base: API_BASE.to_owned(),
            token_url: TOKEN_URL.to_owned(),
        }
    }
}

#[derive(Clone)]
pub struct GithubConfig {
    pub client_id: String,
    pub client_secret: String,
    pub redirect_uri: String,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: Option<String>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct GithubUser {
    id: i64,
}

#[derive(Deserialize)]
struct GithubEmail {
    email: String,
    #[serde(default)]
    primary: bool,
    #[serde(default)]
    verified: bool,
}

#[derive(Deserialize)]
struct GithubOrganization {
    login: String,
    id: i64,
}

#[derive(Deserialize)]
struct GithubMembership {
    #[serde(default)]
    state: String,
    role: String,
    organization: GithubOrganization,
}

impl GithubClient {
    async fn exchange_code(
        &self,
        config: &GithubConfig,
        code: &str,
    ) -> Result<String, ApiError> {
        let response = self
            .http
            .post(&self.token_url)
            .header(header::ACCEPT, "application/json")
            .form(&[
                ("client_id", config.client_id.as_str()),
                ("client_secret", config.client_secret.as_str()),
                ("code", code),
                ("redirect_uri", config.redirect_uri.as_str()),
            ])
            .send()
            .await
            .map_err(|err| ApiError::upstream("Could not complete GitHub sign-in", err))?;
        if !response.status().is_success() {
            return Err(ApiError::upstream(
                "Could not complete GitHub sign-in",
                response.status(),
            ));
        }
        let payload: TokenResponse = response
            .json()
            .await
            .map_err(|err| ApiError::upstream("Could not complete GitHub sign-in", err))?;
        if let Some(error) = payload.error {
            return Err(ApiError::upstream("GitHub rejected the sign-in request", error));
        }
        payload
            .access_token
            .filter(|token| !token.is_empty())
            .ok_or_else(|| ApiError::bad_request("GitHub did not return an access token"))
    }

    async fn get_json<T: DeserializeOwned>(&self, path: &str, token: &str) -> Result<T, ApiError> {
        let url = format!(
            "{}/{}",
            self.api_base.trim_end_matches('/'),
            path.trim_start_matches('/')
        );
        let response = self
            .http
            .get(url)
            .bearer_auth(token)
            .header(header::USER_AGENT, "codasaurus")
            .header(header::ACCEPT, "application/vnd.github+json")
            .send()
            .await
            .map_err(|err| ApiError::upstream("Could not read GitHub account", err))?;
        if !response.status().is_success() {
            return Err(ApiError::upstream(
                "Could not read GitHub account",
                response.status(),
            ));
        }
        response
            .json::<T>()
            .await
            .map_err(|err| ApiError::upstream("Could not read GitHub account", err))
    }
}

pub(crate) fn github_oauth_enabled(config: &DeploymentConfig) -> bool {
    config.github_oauth_client_id().is_some() && config.github_oauth_client_secret().is_some()
}

fn oauth_config() -> GithubConfig {
    let config = deployment();
    GithubConfig {
        client_id: config.github_oauth_client_id().unwrap_or_default(),
        client_secret: config.github_oauth_client_secret().unwrap_or_default(),
        redirect_uri: format!("{}/api/auth/github/callback", config.public_url()),
    }
}

fn configured(config: &GithubConfig) -> Result<(), ApiError> {
    if config.client_id.is_empty() || config.client_secret.is_empty() {
        return Err(ApiError::bad_request("GitHub sign-in is not configured"));
    }
    Ok(())
}

fn valid_github_login(login: &str) -> bool {
    !login.is_empty()
        && login.len() <= 39
        && login
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-')
}

fn encode(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

fn state_key(state: &str) -> String {
    format!("github:oauth:state:{state}")
}

fn state_cookie(state: &str) -> String {
    let mut cookie =
        format!("{STATE_COOKIE}={state}; HttpOnly; Path=/; Max-Age=600; SameSite=Lax");
    if auth::cookie_should_be_secure() {
        cookie.push_str("; Secure");
    }
    cookie
}

pub fn success_response(token: &str) -> (StatusCode, [(HeaderName, String); 2]) {
    (
        StatusCode::SEE_OTHER,
        [
            (
                header::SET_COOKIE,
                auth::session_cookie(token, db::sessions::max_age_secs()),
            ),
            (header::LOCATION, "/#/app/dashboard".to_owned()),
        ],
    )
}

fn cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
    let raw = headers.get(header::COOKIE)?.to_str().ok()?;
    raw.split(';').find_map(|pair| {
        let (key, value) = pair.trim().split_once('=')?;
        (key == name).then(|| value.to_owned())
    })
}

/// Build the authorize URL and store the single-use state in Redis.
pub async fn start_inner(
    redis: &StateStore,
    config: &GithubConfig,
    org: Option<&str>,
) -> Result<(String, String), ApiError> {
    let state = uuid::Uuid::new_v4().to_string();
    redis
        .set_ex(&state_key(&state), org.unwrap_or(""), STATE_TTL)
        .await
        .map_err(|err| ApiError::upstream("Could not start GitHub sign-in", err))?;
    let url = format!(
        "{AUTHORIZE_URL}?client_id={}&redirect_uri={}&scope={}&state={}",
        encode(&config.client_id),
        encode(&config.redirect_uri),
        encode(SCOPES),
        encode(&state),
    );
    Ok((url, state))
}

fn org_slug(login: &str, github_id: i64) -> String {
    let mut slug = String::new();
    for ch in login.chars() {
        let c = ch.to_ascii_lowercase();
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else if c == '-' && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_matches('-');
    if slug.is_empty() {
        format!("github-{github_id}")
    } else {
        slug.to_owned()
    }
}

/// Exchange the callback, link the identity, and return a session token.
/// No user, organization or session is created before the email and GitHub
/// organization membership have been verified.
pub async fn callback_inner(
    client: &GithubClient,
    pool: &DbPool,
    redis: &StateStore,
    config: &GithubConfig,
    code: &str,
    state: &str,
    cookie_state: Option<&str>,
) -> Result<String, ApiError> {
    if cookie_state != Some(state) {
        return Err(ApiError::bad_request("GitHub sign-in state mismatch"));
    }
    let selected = redis
        .getdel(&state_key(state))
        .await
        .map_err(|err| ApiError::upstream("Could not verify GitHub sign-in state", err))?
        .ok_or_else(|| ApiError::bad_request("Invalid or expired GitHub state"))?;
    let selected_login = (!selected.is_empty()).then_some(selected.as_str());

    let token = client.exchange_code(config, code).await?;
    let user = client.get_json::<GithubUser>("user", &token).await?;
    let emails = client
        .get_json::<Vec<GithubEmail>>("user/emails", &token)
        .await?;
    let verified = emails
        .iter()
        .find(|email| email.primary && email.verified)
        .or_else(|| emails.iter().find(|email| email.verified))
        .map(|email| email.email.as_str())
        .ok_or_else(|| ApiError::bad_request("No verified GitHub email is available"))?
        .to_owned();
    let memberships = client
        .get_json::<Vec<GithubMembership>>(
            "user/memberships/orgs?state=active&per_page=100",
            &token,
        )
        .await?;
    let candidates: Vec<(&GithubMembership, &str)> = memberships
        .iter()
        .filter(|membership| membership.state.eq_ignore_ascii_case("active"))
        .filter_map(|membership| {
            let role = match membership.role.as_str() {
                "admin" => "owner",
                "member" => "maintainer",
                _ => return None,
            };
            Some((membership, role))
        })
        .collect();
    let (membership, role) = match selected_login {
        Some(login) => candidates
            .iter()
            .copied()
            .find(|(membership, _)| membership.organization.login == login)
            .ok_or_else(|| {
                ApiError::bad_request("Not an active member of the selected GitHub organization")
            })?,
        None => candidates
            .iter()
            .copied()
            .find(|(_, role)| *role == "owner")
            .or_else(|| candidates.first().copied())
            .ok_or_else(|| ApiError::bad_request("No active GitHub organization membership"))?,
    };

    let linked_email = db::identities::resolve_oidc_sign_in(
        pool,
        ISSUER,
        &user.id.to_string(),
        Some(&verified),
        true,
        "viewer",
    )
    .await
    .map_err(ApiError::internal_error)?
    .ok_or_else(|| ApiError::bad_request("GitHub sign-in could not be completed"))?;
    let user_id: i64 = sqlx::query_scalar("SELECT id FROM users WHERE lower(email) = lower($1)")
        .bind(&linked_email)
        .fetch_one(pool.as_pg())
        .await
        .map_err(ApiError::internal_error)?;
    let organization_id = db::organizations::create_for_github_member(
        pool,
        user_id,
        membership.organization.id,
        &org_slug(&membership.organization.login, membership.organization.id),
        &membership.organization.login,
        role,
    )
    .await
    .map_err(ApiError::internal_error)?;
    let session = db::identities::create_orgless_session(
        pool,
        &linked_email,
        db::sessions::max_age_secs(),
    )
    .await
    .map_err(ApiError::internal_error)?;
    if !db::identities::bind_session_organization(pool, &session, user_id, &organization_id)
        .await
        .map_err(ApiError::internal_error)?
    {
        return Err(ApiError::bad_request(
            "Could not bind the session to the GitHub organization",
        ));
    }
    db::audit::log_organization_event(
        pool,
        &organization_id,
        "user.login",
        &linked_email,
        "user",
        None,
    )
    .await;
    Ok(session)
}

#[derive(Deserialize)]
pub(crate) struct GithubStartParams {
    org: Option<String>,
}

/// GET /api/auth/github/start
#[utoipa::path(
    get,
    path = "/api/auth/github/start",
    tag = "auth",
    responses((status = 302, description = "Redirect to GitHub"))
)]
pub(crate) async fn github_start(
    State(state): State<AppState>,
    Query(params): Query<GithubStartParams>,
) -> Result<impl axum::response::IntoResponse, ApiError> {
    let config = oauth_config();
    configured(&config)?;
    let org = params.org.as_deref().filter(|org| !org.is_empty());
    if org.is_some_and(|org| !valid_github_login(org)) {
        return Err(ApiError::bad_request("Invalid GitHub organization"));
    }
    let (url, value) = start_inner(&state.redis, &config, org).await?;
    Ok((
        StatusCode::FOUND,
        [
            (header::LOCATION, url),
            (header::SET_COOKIE, state_cookie(&value)),
        ],
    ))
}

#[derive(Deserialize)]
pub(crate) struct GithubCallbackParams {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

/// GET /api/auth/github/callback
#[utoipa::path(
    get,
    path = "/api/auth/github/callback",
    tag = "auth",
    responses(
        (status = 303, description = "Redirect to the dashboard"),
        (status = 400, description = "Invalid GitHub sign-in")
    )
)]
pub(crate) async fn github_callback(
    State(state): State<AppState>,
    Query(params): Query<GithubCallbackParams>,
    headers: HeaderMap,
) -> Result<impl axum::response::IntoResponse, ApiError> {
    if let Some(error) = &params.error {
        return Err(ApiError::upstream("GitHub sign-in was rejected", error));
    }
    let code = params
        .code
        .as_deref()
        .filter(|code| !code.is_empty())
        .ok_or_else(|| ApiError::bad_request("missing code"))?;
    let state_param = params
        .state
        .as_deref()
        .filter(|state| !state.is_empty())
        .ok_or_else(|| ApiError::bad_request("missing state"))?;
    let config = oauth_config();
    configured(&config)?;
    let session = callback_inner(
        &GithubClient::default(),
        &state.pool,
        &state.redis,
        &config,
        code,
        state_param,
        cookie_value(&headers, STATE_COOKIE).as_deref(),
    )
    .await?;
    Ok(success_response(&session))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn config(client_id: &str, secret: &str) -> DeploymentConfig {
        let mut vars = HashMap::new();
        if !client_id.is_empty() {
            vars.insert("GITHUB_OAUTH_CLIENT_ID".to_owned(), client_id.to_owned());
        }
        if !secret.is_empty() {
            vars.insert("GITHUB_OAUTH_CLIENT_SECRET".to_owned(), secret.to_owned());
        }
        DeploymentConfig::from_map(vars)
    }

    #[test]
    fn github_oauth_enabled_needs_both_credentials() {
        assert!(!github_oauth_enabled(&config("", "")));
        assert!(!github_oauth_enabled(&config("id", "")));
        assert!(!github_oauth_enabled(&config("", "secret")));
        assert!(github_oauth_enabled(&config("id", "secret")));
    }

    #[test]
    fn valid_github_login_accepts_only_login_characters() {
        assert!(valid_github_login("Acme-Inc"));
        assert!(!valid_github_login(""));
        assert!(!valid_github_login("bad_login"));
        assert!(!valid_github_login("bad login"));
        assert!(!valid_github_login(&"a".repeat(40)));
    }

    #[test]
    fn org_slug_follows_the_organizations_check_constraint() {
        assert_eq!(org_slug("Acme--Inc-", 1), "acme-inc");
        assert_eq!(org_slug("-", 7), "github-7");
    }

    #[test]
    fn state_cookie_is_browser_bound() {
        let cookie = state_cookie("state-value");
        assert!(cookie.contains("codasaurus_github_oauth_state=state-value"));
        assert!(cookie.contains("HttpOnly"));
        assert!(cookie.contains("SameSite=Lax"));
        assert!(cookie.contains("Path=/"));
        assert!(cookie.contains("Max-Age=600"));
    }

    #[test]
    fn success_response_lands_on_dashboard_with_session_cookie() {
        let (status, headers) = success_response("session-token");
        assert_eq!(status, StatusCode::SEE_OTHER);
        assert!(headers[0].1.contains("codasaurus_session=session-token"));
        assert_eq!(headers[1].1, "/#/app/dashboard");
    }
}
