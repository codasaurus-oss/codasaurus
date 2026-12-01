use std::time::Duration;

use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use reqwest::{Client, RequestBuilder};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{
    db::{self, installations::ClaimOutcome},
    github_api::base as github_api_base,
};

use super::{
    errors::ApiError,
    rbac::{self, MinRole},
    AppState,
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/install-url", get(install_url))
        .route("/manage-url", get(manage_url))
        .route("/resolve", post(resolve_slug))
        .route("/install-claim", post(install_claim))
        .route("/install-claim/callback", post(install_claim_callback))
}

fn github_client() -> Option<Client> {
    Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .ok()
}

fn with_github_headers(request: RequestBuilder, token: &str) -> RequestBuilder {
    request
        .header("Authorization", format!("Bearer {token}"))
        .header("User-Agent", "codasaurus")
        .header("Accept", "application/vnd.github+json")
}

async fn github_json(request: RequestBuilder) -> Option<Value> {
    request
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?
        .json()
        .await
        .ok()
}

fn slug_unknown_body() -> Value {
    json!({
        "url": null,
        "error": "GitHub App slug is unknown, so no direct install link exists. Open https://github.com/settings/apps, pick your app, and install it from there — or set GITHUB_APP_SLUG to the app slug."
    })
}

#[utoipa::path(get, path = "/api/github/install-url", tag = "github", responses((status = 200, description = "OK"), (status = 401, description = "Authentication required")))]
pub(crate) async fn install_url(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    rbac::require_role(&state.pool, &headers, MinRole::Viewer).await?;
    if let Some(slug) = ensure_slug() {
        return Ok(Json(json!({
            "url": format!("https://github.com/apps/{slug}/installations/new")
        })));
    }

    if crate::deployment::deployment().github_app_id().is_some() {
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
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let access = rbac::require_organization(&state.pool, &headers, MinRole::Viewer).await?;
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

/// Slug from the deployment environment only. Request paths never call GitHub;
/// an operator who did not set `GITHUB_APP_SLUG` gets the actionable error.
fn ensure_slug() -> Option<String> {
    crate::deployment::deployment().github_app_slug()
}

/// Query `GET /app` with the configured App credentials. Returns the slug on
/// success; the deployment environment remains the only persistent source.
async fn resolve_slug_live(pool: &db::DbPool) -> Option<String> {
    let (app_id, private_key) = super::github_app_credentials()?;
    let token = crate::github_jwt::create_app_jwt(&app_id, &private_key).ok()?;
    let client = github_client()?;
    let info = github_json(with_github_headers(
        client.get(format!("{}/app", github_api_base())),
        &token,
    ))
    .await?;
    let slug = info.get("slug")?.as_str()?;
    if slug.trim().is_empty() {
        return None;
    }
    if let Some(name) = info.get("name").and_then(Value::as_str) {
        let _ = db::config::set_config(pool, "github_app_name", name).await;
    }
    Some(slug.to_owned())
}

/// POST /api/github/resolve — re-resolve the slug from GitHub for this response
/// and persist only the App display name; the deployment environment remains
/// the slug source.
/// Powers the dashboard "Repair install link" button.
#[utoipa::path(post, path = "/api/github/resolve", tag = "github", responses((status = 200, description = "OK"), (status = 401, description = "Authentication required")))]
pub(crate) async fn resolve_slug(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    rbac::require_maintainer(&state, &headers).await?;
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
    let Some(slug) = ensure_slug() else {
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
                (StatusCode::INTERNAL_SERVER_ERROR, "Internal server error")
            }
        };
        (status, Json(json!({ "error": message }))).into_response()
    }
}

/// Verify with our own App JWT that GitHub attributes the installation to this
/// App before any local row is written.
async fn verify_installation(
    client: &Client,
    jwt: &str,
    installation_id: i64,
) -> Result<(), ClaimRejection> {
    let response = with_github_headers(
        client.get(format!(
            "{}/app/installations/{installation_id}",
            github_api_base()
        )),
        jwt,
    )
    .send()
    .await
    .map_err(|error| ClaimRejection::Internal(format!("could not verify installation: {error}")))?;

    let status = response.status();
    if status.is_success() {
        Ok(())
    } else if status.is_client_error() {
        Err(ClaimRejection::UnverifiedApp)
    } else {
        Err(ClaimRejection::Internal(format!(
            "GitHub returned {status} while verifying the installation"
        )))
    }
}

/// Reads the first repository page (100 requested) using an installation
/// token. Full pagination is handled by POST /api/repos/sync.
async fn installation_repositories(
    client: &Client,
    jwt: &str,
    installation_id: i64,
) -> Option<Vec<Value>> {
    let token = github_json(with_github_headers(
        client.post(format!(
            "{}/app/installations/{installation_id}/access_tokens",
            github_api_base()
        )),
        jwt,
    ))
    .await?;
    let token = token.get("token")?.as_str()?;

    let mut page = github_json(with_github_headers(
        client.get(format!(
            "{}/installation/repositories?per_page=100",
            github_api_base()
        )),
        token,
    ))
    .await?;

    let repositories = page.get_mut("repositories")?.as_array_mut()?;
    Some(std::mem::take(repositories))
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
        ClaimOutcome::Claimed => {}
        ClaimOutcome::TokenUnusable => {
            return Err(ClaimRejection::TokenUnusable);
        }
        ClaimOutcome::OrganizationMismatch => {
            return Err(ClaimRejection::OrganizationMismatch);
        }
        ClaimOutcome::Tombstoned => return Err(ClaimRejection::Tombstoned),
        ClaimOutcome::OwnedByAnotherOrganization => {
            return Err(ClaimRejection::OwnedByAnotherOrganization);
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
) -> Result<Json<Value>, ApiError> {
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
    let (app_id, private_key) = super::github_app_credentials()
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
    /// All unit tests share one loopback GitHub because the base override may
    /// be installed only once. Installation ids distinguish the scenarios.
    fn fake_github() -> &'static crate::github_api::test_support::FakeGitHub {
        crate::github_api::test_support::fake()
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

    /// Sets `GITHUB_APP_SLUG` for the test and restores it on drop, so a panic
    /// cannot leak the value into the other tests in this binary.
    struct SlugEnv(Option<String>);

    impl SlugEnv {
        fn set(slug: &str) -> Self {
            let previous = std::env::var("GITHUB_APP_SLUG").ok();
            std::env::set_var("GITHUB_APP_SLUG", slug);
            Self(previous)
        }
    }

    impl Drop for SlugEnv {
        fn drop(&mut self) {
            match self.0.take() {
                Some(value) => std::env::set_var("GITHUB_APP_SLUG", value),
                None => std::env::remove_var("GITHUB_APP_SLUG"),
            }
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
        let _slug_env = SlugEnv::set(&slug);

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
