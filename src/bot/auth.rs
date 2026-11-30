use crate::bot::BotConfig;
use crate::github_jwt;
use crate::retry::{is_reqwest_error_retryable, retry_async, RetryConfig};
use anyhow::{Context, Result};
use std::sync::LazyLock;
use std::time::Duration;

/// Reusable HTTP client with timeouts and connection pooling.
/// Created once and shared across all invocations to avoid socket exhaustion.
static GITHUB_CLIENT: LazyLock<anyhow::Result<reqwest::Client>> = LazyLock::new(|| {
    Ok(reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .connect_timeout(Duration::from_secs(10))
        .pool_max_idle_per_host(5)
        .pool_idle_timeout(Duration::from_secs(90))
        .tcp_nodelay(true)
        .build()?)
});

pub async fn get_installation_token(
    config: &BotConfig,
    organization_id: &str,
    installation_id: Option<i64>,
) -> Result<String> {
    get_owned_installation_token(config, organization_id, installation_id).await
}

pub(super) async fn get_owned_installation_token(
    config: &BotConfig,
    organization_id: &str,
    installation_id: Option<i64>,
) -> Result<String> {
    let inst_id = installation_id
        .filter(|id| *id > 0)
        .context("Repository has no GitHub App installation")?;

    if let Some(pool) = super::bot_db_pool() {
        if crate::db::installations::active_for_organization(pool, organization_id, inst_id).await?
            != Some(true)
        {
            anyhow::bail!("GitHub installation is unavailable to this organization");
        }
    }

    exchange_installation_token(&config.app_id, &config.private_key, inst_id, None).await
}

/// The caller must establish installation ownership before requesting a repository token.
pub(crate) async fn exchange_installation_token(
    app_id: &str,
    private_key: &str,
    installation_id: i64,
    scope: Option<&serde_json::Value>,
) -> Result<String> {
    let jwt = github_jwt::create_app_jwt(app_id, private_key)?;
    let client = GITHUB_CLIENT
        .as_ref()
        .map_err(|e| anyhow::anyhow!("Failed to build GitHub API client: {e}"))?;
    let jwt_auth = format!("Bearer {jwt}");

    let resp: serde_json::Value = retry_async(
        &RetryConfig::api_default(),
        "get_installation_access_token",
        &is_reqwest_error_retryable,
        || async {
            let request = client
                .post(crate::github_api::url(&format!(
                    "/app/installations/{installation_id}/access_tokens"
                )))
                .header("Authorization", &jwt_auth)
                .header("Accept", "application/vnd.github+json")
                .header(
                    "User-Agent",
                    concat!("codasaurus/", env!("CARGO_PKG_VERSION")),
                );
            let request = match scope {
                Some(body) => request.json(body),
                None => request,
            };
            request
                .send()
                .await
                .context("Failed to get access token")?
                .error_for_status()?
                .json()
                .await
                .map_err(Into::into)
        },
    )
    .await?;

    resp["token"]
        .as_str()
        .map(|s| s.to_string())
        .context("No token in API response")
}
