use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;

use crate::db;

use super::errors::ApiError;
use super::rbac::{self, MinRole};
use super::AppState;

/// Test-only GitHub base override for slug resolution and claim verification.
/// It does not exist in production builds: a user-settable GitHub base URL is
/// an SSRF foot-gun.
#[cfg(test)]
static GITHUB_API_BASE: std::sync::OnceLock<String> = std::sync::OnceLock::new();

#[cfg(test)]
pub(crate) fn set_github_api_base_for_tests(base: &str) {
    GITHUB_API_BASE
        .set(base.to_owned())
        .expect("GitHub API base test override may only be set once");
}

/// Base URL used by slug resolution and install-claim verification only.
fn github_api_base() -> &'static str {
    #[cfg(test)]
    {
        if let Some(base) = GITHUB_API_BASE.get() {
            return base.as_str();
        }
    }
    "https://api.github.com"
}

fn github_client() -> Option<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .ok()
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/install-url", get(install_url))
        .route("/manage-url", get(manage_url))
        .route("/resolve", post(resolve_slug))
        .route("/install-claim", post(install_claim))
        .route("/install-claim/callback", post(install_claim_callback))
}

async fn resolve_app_slug(state: &db::DbPool) -> Option<String> {
    let from_db = db::config::get_config(state, "github_app_slug")
        .await
        .ok()
        .flatten()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    if from_db.is_some() {
        return from_db;
    }
    std::env::var("GITHUB_APP_SLUG")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn slug_unknown_body() -> serde_json::Value {
    json!({
        "url": null,
        "error": "GitHub App slug is unknown, so no direct install link exists. Open https://github.com/settings/apps, pick your app, and install it from there — or set GITHUB_APP_SLUG to the app slug."
    })
}

#[utoipa::path(get, path = "/api/github/install-url", tag = "github", responses((status = 200, description = "OK"), (status = 401, description = "Authentication required")))]
pub(crate) async fn install_url(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
) -> Result<Json<serde_json::Value>, ApiError> {
    super::rbac::require_role(&state.pool, &headers, super::rbac::MinRole::Viewer).await?;
    if let Some(slug) = ensure_slug(&state.pool).await {
        return Ok(Json(json!({
            "url": format!("https://github.com/apps/{}/installations/new", slug)
        })));
    }

    if crate::util::env_set("GITHUB_APP_ID") {
        return Ok(Json(slug_unknown_body()));
    }

    Ok(Json(json!({
        "url": null,
        "error": "No GitHub App configured. Run the setup wizard first."
    })))
}

#[utoipa::path(get, path = "/api/github/manage-url", tag = "github", responses((status = 200, description = "OK"), (status = 401, description = "Authentication required")))]
pub(crate) async fn manage_url(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
) -> Result<Json<serde_json::Value>, ApiError> {
    let access =
        super::rbac::require_organization(&state.pool, &headers, super::rbac::MinRole::Viewer)
            .await?;
    let install_id: Option<i64> = crate::db::db_scalar_optional!(
        &state.pool,
        i64,
        "SELECT installation_id FROM repos
         WHERE organization_id = $1::text::uuid AND installation_id IS NOT NULL
         ORDER BY id LIMIT 1",
        &access.organization_id
    )
    .ok()
    .flatten();

    if let Some(iid) = install_id {
        return Ok(Json(json!({
            "url": format!("https://github.com/settings/installations/{iid}")
        })));
    }

    Ok(Json(json!({
        "url": null,
        "error": "No GitHub App configured.",
        "claim_path": "/api/github/install-claim"
    })))
}

/// Slug with a live fallback: when the slug was never stored (manual or env
/// setup), ask GitHub `GET /app` with our own App JWT and persist what it
/// returns — so the dashboard can build install links with zero user action.
async fn ensure_slug(pool: &db::DbPool) -> Option<String> {
    if let Some(slug) = resolve_app_slug(pool).await {
        return Some(slug);
    }
    resolve_slug_live(pool).await
}

/// Query `GET /app` with the configured App credentials and store the
/// returned slug/name. Returns the slug on success.
async fn resolve_slug_live(pool: &db::DbPool) -> Option<String> {
    let (app_id, private_key) = super::github_app_credentials(pool).await?;
    let token = crate::github_jwt::create_app_jwt(&app_id, &private_key).ok()?;
    let client = github_client()?;
    let info: serde_json::Value = client
        .get(format!("{}/app", github_api_base()))
        .header("Authorization", format!("Bearer {token}"))
        .header("User-Agent", "codasaurus")
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?
        .json()
        .await
        .ok()?;
    let slug = info.get("slug").and_then(|v| v.as_str())?.to_string();
    if slug.trim().is_empty() {
        return None;
    }
    let _ = db::config::set_config(pool, "github_app_slug", &slug).await;
    db::config::apply_setting_to_env("github_app_slug", &slug);
    if let Some(name) = info.get("name").and_then(|v| v.as_str()) {
        let _ = db::config::set_config(pool, "github_app_name", name).await;
    }
    Some(slug)
}

/// POST /api/github/resolve — re-resolve slug/name from GitHub and persist.
/// Powers the dashboard "Repair install link" button.
#[utoipa::path(post, path = "/api/github/resolve", tag = "github", responses((status = 200, description = "OK"), (status = 401, description = "Authentication required")))]
pub(crate) async fn resolve_slug(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
) -> Result<Json<serde_json::Value>, ApiError> {
    super::rbac::require_maintainer(&state, &headers).await?;
    match resolve_slug_live(&state.pool).await {
        Some(slug) => Ok(Json(json!({
            "status": "ok",
            "slug": slug,
            "url": format!("https://github.com/apps/{slug}/installations/new"),
        }))),
        None => Err(ApiError::bad_request(
            "Could not resolve the GitHub App from stored credentials. Check the App ID and private key, then try again.",
        )),
    }
}

/// Build the GitHub install URL carrying a one-time claim token.
async fn claim_url(
    pool: &db::DbPool,
    organization_id: &str,
    requested_by: i64,
) -> Result<Option<String>, sqlx::Error> {
    let Some(slug) = ensure_slug(pool).await else {
        return Ok(None);
    };
    let token = db::installations::create_claim_token(pool, organization_id, requested_by).await?;
    Ok(Some(format!(
        "https://github.com/apps/{slug}/installations/new?state={token}"
    )))
}

#[derive(Deserialize)]
pub(crate) struct ClaimCallbackBody {
    installation_id: i64,
    state: String,
    #[serde(default)]
    setup_action: Option<String>,
}

struct ClaimedInstallation {
    organization_id: String,
    synced: u64,
}

enum ClaimRejection {
    TokenUnusable,
    OrganizationMismatch,
    Tombstoned,
    OwnedByAnotherOrganization,
    UnverifiedApp,
    Internal(String),
}

impl ClaimRejection {
    fn into_response(self) -> Response {
        let (status, message) = match self {
            Self::TokenUnusable => (
                StatusCode::GONE,
                "The claim token is missing, expired, or already used. Start the claim again.",
            ),
            Self::OrganizationMismatch => (
                StatusCode::FORBIDDEN,
                "This claim token belongs to another organization",
            ),
            Self::Tombstoned => (
                StatusCode::CONFLICT,
                "This installation was removed or suspended, so it cannot be claimed. Install the app again from GitHub.",
            ),
            Self::OwnedByAnotherOrganization => (
                StatusCode::CONFLICT,
                "This installation already belongs to another organization",
            ),
            Self::UnverifiedApp => (
                StatusCode::FORBIDDEN,
                "This installation does not belong to the configured GitHub App",
            ),
            Self::Internal(message) => {
                tracing::error!(error = %message, "install claim failed");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Internal server error",
                )
            }
        };
        (status, Json(json!({ "error": message }))).into_response()
    }
}

/// Verify with our own App JWT that GitHub attributes the installation to this
/// App before any local row is written.
async fn verify_installation(
    client: &reqwest::Client,
    jwt: &str,
    installation_id: i64,
) -> Result<(), ClaimRejection> {
    let response = client
        .get(format!(
            "{}/app/installations/{installation_id}",
            github_api_base()
        ))
        .header("Authorization", format!("Bearer {jwt}"))
        .header("User-Agent", "codasaurus")
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|error| {
            ClaimRejection::Internal(format!("could not verify installation: {error}"))
        })?;
    if response.status().is_success() {
        return Ok(());
    }
    if response.status().is_client_error() {
        return Err(ClaimRejection::UnverifiedApp);
    }
    Err(ClaimRejection::Internal(format!(
        "GitHub returned {} while verifying the installation",
        response.status()
    )))
}

/// First page of the installation's repositories, read with a short-lived
/// installation token.
/// shortcut: 100 repositories only, the paged full sync stays on POST /api/repos/sync
async fn installation_repositories(
    client: &reqwest::Client,
    jwt: &str,
    installation_id: i64,
) -> Option<Vec<serde_json::Value>> {
    let token: serde_json::Value = client
        .post(format!(
            "{}/app/installations/{installation_id}/access_tokens",
            github_api_base()
        ))
        .header("Authorization", format!("Bearer {jwt}"))
        .header("User-Agent", "codasaurus")
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?
        .json()
        .await
        .ok()?;
    let token = token.get("token")?.as_str()?;
    let page: serde_json::Value = client
        .get(format!(
            "{}/installation/repositories?per_page=100",
            github_api_base()
        ))
        .header("Authorization", format!("Bearer {token}"))
        .header("User-Agent", "codasaurus")
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?
        .json()
        .await
        .ok()?;
    page.get("repositories")?.as_array().cloned()
}

async fn claim_installation(
    pool: &db::DbPool,
    organization_id: &str,
    jwt: &str,
    body: &ClaimCallbackBody,
) -> Result<ClaimedInstallation, ClaimRejection> {
    let client = github_client()
        .ok_or_else(|| ClaimRejection::Internal("could not build an HTTP client".into()))?;
    verify_installation(&client, jwt, body.installation_id).await?;

    let outcome = db::installations::claim_with_token(
        pool,
        organization_id,
        body.installation_id,
        &body.state,
    )
    .await
    .map_err(|error| ClaimRejection::Internal(error.to_string()))?;
    match outcome {
        db::installations::ClaimOutcome::Claimed => {}
        db::installations::ClaimOutcome::TokenUnusable => {
            return Err(ClaimRejection::TokenUnusable)
        }
        db::installations::ClaimOutcome::OrganizationMismatch => {
            return Err(ClaimRejection::OrganizationMismatch)
        }
        db::installations::ClaimOutcome::Tombstoned => return Err(ClaimRejection::Tombstoned),
        db::installations::ClaimOutcome::OwnedByAnotherOrganization => {
            return Err(ClaimRejection::OwnedByAnotherOrganization)
        }
    }

    let repositories = match installation_repositories(&client, jwt, body.installation_id).await {
        Some(repositories) => repositories,
        None => {
            tracing::warn!(
                installation_id = body.installation_id,
                "claim verified but the repository listing failed; sync will record zero repositories"
            );
            Vec::new()
        }
    };
    let (claimed_organization, synced) = match crate::bot::sync_installation_repos(
        pool,
        body.installation_id,
        &repositories,
    )
    .await
    {
        Ok(Some((organization, count))) => (organization, count),
        Ok(None) => (organization_id.to_string(), 0),
        Err(error) => {
            tracing::warn!(%error, "claimed installation repo sync failed");
            (organization_id.to_string(), 0)
        }
    };
    Ok(ClaimedInstallation {
        organization_id: claimed_organization,
        synced,
    })
}

#[utoipa::path(post, path = "/api/github/install-claim", tag = "github", responses((status = 200, description = "OK"), (status = 401, description = "Authentication required"), (status = 403, description = "Organization owner access required")))]
pub(crate) async fn install_claim(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiError> {
    let access = rbac::require_organization(&state.pool, &headers, MinRole::Owner).await?;
    let requested_by = db::users::get_user_by_email(&state.pool, &access.user.email)
        .await?
        .ok_or_else(|| ApiError::unauthorized("Authentication required"))?
        .id;
    let Some(url) = claim_url(&state.pool, &access.organization_id, requested_by)
        .await
        .map_err(ApiError::internal_error)?
    else {
        return Ok(Json(slug_unknown_body()));
    };
    Ok(Json(json!({ "url": url })))
}

#[utoipa::path(post, path = "/api/github/install-claim/callback", tag = "github", responses((status = 200, description = "OK"), (status = 401, description = "Authentication required"), (status = 403, description = "Installation not verified for this App"), (status = 409, description = "Installation already claimed"), (status = 410, description = "Claim token expired or used")))]
pub(crate) async fn install_claim_callback(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<ClaimCallbackBody>,
) -> Result<Response, ApiError> {
    let access = rbac::require_organization(&state.pool, &headers, MinRole::Owner).await?;
    if body.installation_id <= 0 {
        return Err(ApiError::bad_request(
            "installation_id must be a positive integer",
        ));
    }
    let (app_id, private_key) = super::github_app_credentials(&state.pool)
        .await
        .ok_or_else(|| ApiError::internal("GitHub App credentials are not configured"))?;
    let jwt = crate::github_jwt::create_app_jwt(&app_id, &private_key)
        .map_err(ApiError::internal_error)?;

    match claim_installation(&state.pool, &access.organization_id, &jwt, &body).await {
        Ok(claimed) => {
            tracing::info!(
                installation_id = body.installation_id,
                organization_id = %claimed.organization_id,
                synced = claimed.synced,
                setup_action = ?body.setup_action,
                "claimed GitHub installation"
            );
            Ok(Json(json!({
                "installation_id": body.installation_id,
                "organization_id": claimed.organization_id,
                "synced": claimed.synced,
            }))
            .into_response())
        }
        Err(rejection) => Ok(rejection.into_response()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::sync::{Arc, Mutex};

    /// One loopback GitHub for the whole module: the base override may only be
    /// set once, so tests share it and differ by installation id. It runs on a
    /// dedicated runtime in a background thread so it outlives whichever test
    /// happens to initialize it.
    struct FakeGitHub {
        unverified: Arc<Mutex<HashSet<i64>>>,
    }

    static FAKE: std::sync::LazyLock<FakeGitHub> = std::sync::LazyLock::new(|| {
        let unverified: Arc<Mutex<HashSet<i64>>> = Arc::default();
        let app = Router::new()
            .route(
                "/app/installations/{id}",
                get({
                    let unverified = unverified.clone();
                    move |axum::extract::Path(id): axum::extract::Path<i64>| {
                        let unverified = unverified.clone();
                        async move {
                            if unverified.lock().unwrap().contains(&id) {
                                return StatusCode::NOT_FOUND.into_response();
                            }
                            Json(json!({ "id": id, "app_id": 1 })).into_response()
                        }
                    }
                }),
            )
            .route(
                "/app/installations/{id}/access_tokens",
                post(
                    |axum::extract::Path(id): axum::extract::Path<i64>| async move {
                        Json(json!({ "token": format!("ghs_{id}") }))
                    },
                ),
            )
            .route(
                "/installation/repositories",
                get(|headers: HeaderMap| async move {
                    // The installation token issued above carries the id.
                    let id = headers
                        .get("authorization")
                        .and_then(|value| value.to_str().ok())
                        .and_then(|value| value.strip_prefix("Bearer ghs_"))
                        .and_then(|id| id.parse::<i64>().ok())
                        .unwrap_or(0);
                    Json(json!({
                        "total_count": 1,
                        "repositories": [{
                            "id": id,
                            "full_name": format!("acme/repo-{id}"),
                            "default_branch": "main",
                            "private": false,
                        }]
                    }))
                }),
            );
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("fake GitHub listener");
        listener
            .set_nonblocking(true)
            .expect("fake GitHub listener nonblocking");
        let base = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("fake GitHub runtime");
            runtime.block_on(async move {
                let listener = tokio::net::TcpListener::from_std(listener)
                    .expect("fake GitHub async listener");
                axum::serve(listener, app).await.unwrap();
            });
        });
        set_github_api_base_for_tests(&base);
        FakeGitHub { unverified }
    });

    fn fake_github() -> &'static FakeGitHub {
        &FAKE
    }

    async fn test_pool() -> Option<db::DbPool> {
        if std::env::var("CODASAURUS_TEST_DATABASE_URL").is_err() {
            eprintln!("skipping: CODASAURUS_TEST_DATABASE_URL is not set");
            return None;
        }
        Some(
            db::create_pool(&db::test_database_url())
                .await
                .expect("test database pool"),
        )
    }

    struct OwnerFixture {
        organization_id: String,
        email: String,
        user_id: i64,
    }

    async fn create_organization(pool: &db::DbPool) -> anyhow::Result<String> {
        let slug = format!("claim-{}", uuid::Uuid::new_v4().simple());
        Ok(sqlx::query_scalar(
            "INSERT INTO organizations (slug, name) VALUES ($1, $1) RETURNING id::text",
        )
        .bind(&slug)
        .fetch_one(pool.as_pg())
        .await?)
    }

    async fn owner_fixture(pool: &db::DbPool) -> anyhow::Result<OwnerFixture> {
        let organization_id = create_organization(pool).await?;
        let email = format!("owner-{}@example.test", uuid::Uuid::new_v4().simple());
        // The compatibility trigger must not enroll the fixture user into the
        // bootstrap organization; the fixture organization is its only membership.
        let mut tx = pool.as_pg().begin().await?;
        sqlx::query("SET LOCAL codasaurus.explicit_membership = 'on'")
            .execute(&mut *tx)
            .await?;
        let user_id: i64 = sqlx::query_scalar(
            "INSERT INTO users (email, password_hash, role, auth_provider, is_bootstrap)
             VALUES ($1, $2, 'owner', 'local', false) RETURNING id",
        )
        .bind(&email)
        .bind(db::users::hash_password("password123456")?)
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO organization_memberships (organization_id, user_id, role)
             VALUES ($1::text::uuid, $2, 'owner')",
        )
        .bind(&organization_id)
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(OwnerFixture {
            organization_id,
            email,
            user_id,
        })
    }

    async fn session_headers(pool: &db::DbPool, fixture: &OwnerFixture) -> HeaderMap {
        let token = db::sessions::create_session(pool, &fixture.email)
            .await
            .expect("session");
        let mut headers = HeaderMap::new();
        headers.insert(
            axum::http::header::COOKIE,
            format!("codasaurus_session={token}").parse().unwrap(),
        );
        headers
    }

    fn unique_installation_id() -> i64 {
        (uuid::Uuid::new_v4().as_u128() & i64::MAX as u128) as i64
    }

    fn callback_body(installation_id: i64, state: String) -> ClaimCallbackBody {
        ClaimCallbackBody {
            installation_id,
            state,
            setup_action: Some("install".into()),
        }
    }

    async fn status_of(
        pool: &db::DbPool,
        organization_id: &str,
        body: &ClaimCallbackBody,
    ) -> StatusCode {
        match claim_installation(pool, organization_id, "test-jwt", body).await {
            Ok(_) => StatusCode::OK,
            Err(rejection) => rejection.into_response().status(),
        }
    }

    async fn cleanup_organization(pool: &db::DbPool, organization_id: &str) {
        for statement in [
            "DELETE FROM repos WHERE organization_id = $1::text::uuid",
            "DELETE FROM github_installations WHERE organization_id = $1::text::uuid",
            "DELETE FROM installation_claim_tokens WHERE organization_id = $1::text::uuid",
            "DELETE FROM invites WHERE organization_id = $1::text::uuid",
            "DELETE FROM organization_memberships WHERE organization_id = $1::text::uuid",
            "DELETE FROM organizations WHERE id = $1::text::uuid",
        ] {
            let _ = sqlx::query(statement)
                .bind(organization_id)
                .execute(pool.as_pg())
                .await;
        }
    }

    #[tokio::test]
    async fn claim_callback_binds_installation_to_claiming_organization() -> anyhow::Result<()> {
        let Some(pool) = test_pool().await else {
            return Ok(());
        };
        fake_github();
        let fixture = owner_fixture(&pool).await?;
        let slug = format!("slug-{}", uuid::Uuid::new_v4().simple());
        db::config::set_config(&pool, "github_app_slug", &slug).await?;

        let headers = session_headers(&pool, &fixture).await;
        let access = rbac::require_organization(&pool, &headers, MinRole::Owner)
            .await
            .expect("owner session");
        assert_eq!(access.organization_id, fixture.organization_id);

        let url = claim_url(&pool, &access.organization_id, fixture.user_id)
            .await?
            .expect("claim url");
        let prefix = format!("https://github.com/apps/{slug}/installations/new?state=");
        let token = url
            .strip_prefix(&prefix)
            .expect("claim url carries the resolved slug and a state token")
            .to_string();

        let installation_id = unique_installation_id();
        let body = callback_body(installation_id, token.clone());
        let claimed =
            match claim_installation(&pool, &access.organization_id, "test-jwt", &body).await {
                Ok(claimed) => claimed,
                Err(_) => panic!("claim rejected"),
            };
        assert_eq!(claimed.organization_id, fixture.organization_id);
        assert_eq!(claimed.synced, 1);

        let owner: String = sqlx::query_scalar(
            "SELECT organization_id::text FROM github_installations WHERE id = $1",
        )
        .bind(installation_id)
        .fetch_one(pool.as_pg())
        .await?;
        assert_eq!(owner, fixture.organization_id);
        let consumed: bool = sqlx::query_scalar(
            "SELECT consumed_at IS NOT NULL FROM installation_claim_tokens WHERE token = $1",
        )
        .bind(&token)
        .fetch_one(pool.as_pg())
        .await?;
        assert!(consumed);
        let repo_owner: String = sqlx::query_scalar(
            "SELECT organization_id::text FROM repos WHERE installation_id = $1",
        )
        .bind(installation_id)
        .fetch_one(pool.as_pg())
        .await?;
        assert_eq!(repo_owner, fixture.organization_id);

        cleanup_organization(&pool, &fixture.organization_id).await;
        let _ = db::config::delete_config(&pool, "github_app_slug").await;
        let _ = sqlx::query("DELETE FROM users WHERE email = $1")
            .bind(&fixture.email)
            .execute(pool.as_pg())
            .await;
        Ok(())
    }

    #[tokio::test]
    async fn claim_callback_rejects_foreign_installation_with_409() -> anyhow::Result<()> {
        let Some(pool) = test_pool().await else {
            return Ok(());
        };
        fake_github();
        let existing_owner = create_organization(&pool).await?;
        let fixture = owner_fixture(&pool).await?;
        let installation_id = unique_installation_id();
        sqlx::query(
            "INSERT INTO github_installations (id, organization_id) VALUES ($1, $2::text::uuid)",
        )
        .bind(installation_id)
        .bind(&existing_owner)
        .execute(pool.as_pg())
        .await?;
        let token =
            db::installations::create_claim_token(&pool, &fixture.organization_id, fixture.user_id)
                .await?;

        let body = callback_body(installation_id, token.clone());
        assert_eq!(
            status_of(&pool, &fixture.organization_id, &body).await,
            StatusCode::CONFLICT
        );

        let owner: String = sqlx::query_scalar(
            "SELECT organization_id::text FROM github_installations WHERE id = $1",
        )
        .bind(installation_id)
        .fetch_one(pool.as_pg())
        .await?;
        assert_eq!(owner, existing_owner);
        let consumed: bool = sqlx::query_scalar(
            "SELECT consumed_at IS NOT NULL FROM installation_claim_tokens WHERE token = $1",
        )
        .bind(&token)
        .fetch_one(pool.as_pg())
        .await?;
        assert!(consumed);

        sqlx::query("DELETE FROM github_installations WHERE id = $1")
            .bind(installation_id)
            .execute(pool.as_pg())
            .await?;
        cleanup_organization(&pool, &existing_owner).await;
        cleanup_organization(&pool, &fixture.organization_id).await;
        let _ = sqlx::query("DELETE FROM users WHERE email = $1")
            .bind(&fixture.email)
            .execute(pool.as_pg())
            .await;
        Ok(())
    }

    #[tokio::test]
    async fn claim_callback_rejects_expired_or_reused_token() -> anyhow::Result<()> {
        let Some(pool) = test_pool().await else {
            return Ok(());
        };
        fake_github();
        let fixture = owner_fixture(&pool).await?;
        let other = create_organization(&pool).await?;
        let installation_id = unique_installation_id();

        let expired = db::invites::generate_raw_token();
        sqlx::query(
            "INSERT INTO installation_claim_tokens (token, organization_id, requested_by, expires_at)
             VALUES ($1, $2::text::uuid, $3, NOW() - INTERVAL '1 minute')",
        )
        .bind(&expired)
        .bind(&fixture.organization_id)
        .bind(fixture.user_id)
        .execute(pool.as_pg())
        .await?;
        assert_eq!(
            status_of(
                &pool,
                &fixture.organization_id,
                &callback_body(installation_id, expired)
            )
            .await,
            StatusCode::GONE
        );

        // A token issued to one organization is not usable from another.
        let token =
            db::installations::create_claim_token(&pool, &fixture.organization_id, fixture.user_id)
                .await?;
        assert_eq!(
            status_of(
                &pool,
                &other,
                &callback_body(installation_id, token.clone())
            )
            .await,
            StatusCode::FORBIDDEN
        );
        let created: Option<i64> =
            sqlx::query_scalar("SELECT id FROM github_installations WHERE id = $1")
                .bind(installation_id)
                .fetch_optional(pool.as_pg())
                .await?;
        assert_eq!(created, None);
        let consumed: bool = sqlx::query_scalar(
            "SELECT consumed_at IS NOT NULL FROM installation_claim_tokens WHERE token = $1",
        )
        .bind(&token)
        .fetch_one(pool.as_pg())
        .await?;
        assert!(!consumed);

        let body = callback_body(installation_id, token.clone());
        assert_eq!(
            status_of(&pool, &fixture.organization_id, &body).await,
            StatusCode::OK
        );
        // The same token cannot bind a second installation.
        assert_eq!(
            status_of(
                &pool,
                &fixture.organization_id,
                &callback_body(unique_installation_id(), token)
            )
            .await,
            StatusCode::GONE
        );

        cleanup_organization(&pool, &fixture.organization_id).await;
        cleanup_organization(&pool, &other).await;
        let _ = sqlx::query("DELETE FROM users WHERE email = $1")
            .bind(&fixture.email)
            .execute(pool.as_pg())
            .await;
        Ok(())
    }

    #[tokio::test]
    async fn claim_callback_rejects_unverified_installation() -> anyhow::Result<()> {
        let Some(pool) = test_pool().await else {
            return Ok(());
        };
        let fake = fake_github();
        let fixture = owner_fixture(&pool).await?;
        let installation_id = unique_installation_id();
        fake.unverified.lock().unwrap().insert(installation_id);
        let token =
            db::installations::create_claim_token(&pool, &fixture.organization_id, fixture.user_id)
                .await?;

        assert_eq!(
            status_of(
                &pool,
                &fixture.organization_id,
                &callback_body(installation_id, token.clone())
            )
            .await,
            StatusCode::FORBIDDEN
        );
        let created: Option<i64> =
            sqlx::query_scalar("SELECT id FROM github_installations WHERE id = $1")
                .bind(installation_id)
                .fetch_optional(pool.as_pg())
                .await?;
        assert_eq!(created, None);
        let consumed: bool = sqlx::query_scalar(
            "SELECT consumed_at IS NOT NULL FROM installation_claim_tokens WHERE token = $1",
        )
        .bind(&token)
        .fetch_one(pool.as_pg())
        .await?;
        assert!(!consumed);

        cleanup_organization(&pool, &fixture.organization_id).await;
        let _ = sqlx::query("DELETE FROM users WHERE email = $1")
            .bind(&fixture.email)
            .execute(pool.as_pg())
            .await;
        Ok(())
    }
}
