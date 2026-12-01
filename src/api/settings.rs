use axum::extract::{Path, State};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;

use crate::db;
use crate::github_jwt;

use super::errors::ApiError;
use super::AppState;

#[derive(Deserialize)]
pub struct SetSettingBody {
    pub value: String,
}

const OIDC_KEYS: &[&str] = &[
    "oidc_issuer",
    "oidc_client_id",
    "oidc_client_secret",
    "oidc_redirect_uri",
    "oidc_scopes",
    "oidc_allow_open_join",
    "oidc_allow_public_client",
];

const TICKET_KEYS: &[&str] = &[
    "jira_base_url",
    "jira_email",
    "jira_api_token",
    "linear_api_key",
];

const SENSITIVE_KEYS: &[&str] = &[
    "llm_api_key",
    "github_private_key",
    "github_webhook_secret",
    "database_url",
    "oidc_client_secret",
    "metrics_token",
    "jira_api_token",
    "linear_api_key",
];

/// Writable config keys — prevents arbitrary config writes.
const ALLOWED_KEYS: &[&str] = &[
    "llm_provider",
    "llm_api_key",
    // Model aliases the operator defined in LiteLLM; no app-side defaults.
    "llm_model",
    "llm_model_cheap",
    "llm_embedding_model",
    "llm_daily_budget_usd",
    "default_severity",
    "max_warnings",
    "max_blocking",
    "forbidden_paths",
    "request_reviewers",
    "create_check_run",
    "hallucinated_imports_enabled",
    "phantom_deps_enabled",
    "vulnerabilities_enabled",
    "secrets_enabled",
    "over_engineering_enabled",
    "boilerplate_enabled",
    "todo_leaks_enabled",
    "stale_api_enabled",
    "risky_patterns_enabled",
    "graph_enabled",
    "guidelines_enabled",
    "iac_enabled",
    "auto_labels_enabled",
    "exclude_patterns",
    "update_pr_description",
    "custom_instructions",
    "allow_auto_fix",
    "auto_approve",
    "pr_title_fix",
    "offline_mode",
    // Read from app_config by the /metrics handler.
    "metrics_token",
    // Ticket integrations
    "jira_base_url",
    "jira_email",
    "jira_api_token",
    "linear_api_key",
];

// Runtime limits and cookie/HSTS flags are `CODASAURUS_*` deployment settings;
// rows from older installs stay readable in app_config, and PUT points the
// operator at the env var instead of calling the key unknown.
const RETIRED_RUNTIME_KEYS: &[&str] = &[
    "audit_retention_days",
    "queue_workers",
    "max_concurrent_reviews",
    "hsts",
    "review_timeout_secs",
    "max_inline_comments",
    "max_reviewer_files",
    "max_comment_bytes",
    "max_llm_diff_chars",
    "auto_improve_max_files",
    "auto_improve_max_diff",
    "insecure_cookies",
    "secure_cookies",
];

// Never expose connection strings or retired keys (still present on upgraded
// installs) that the dashboard can no longer write.
const HIDDEN_KEYS: &[&str] = &[
    "database_url",
    "llm_base_url",
    "allow_local_llm",
    "openrouter_api_key",
    "oidc_allow_unverified_email",
    "review_strictness",
    // `PUBLIC_URL` is deployment-owned; a stored row is stale.
    "public_url",
    // Internal one-shot upgrade marker, never an operator setting.
    "deployment_env_migrated",
];

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/", get(get_settings))
        .route("/github", get(get_github_settings))
        .route("/github", delete(delete_github_settings))
        .route("/github/test", post(test_github_connection))
        .route("/oidc", delete(delete_oidc_settings))
        .route("/oidc/test", post(test_oidc_connection))
        .route("/tickets", delete(delete_ticket_settings))
        .route("/jira/test", post(test_jira_connection))
        .route("/linear/test", post(test_linear_connection))
        // `/{key}` last so static segments win.
        .route("/{key}", put(set_setting))
}

pub(super) fn mask_if_sensitive(key: &str, value: String) -> String {
    if SENSITIVE_KEYS.contains(&key) && !value.is_empty() {
        "••••••••".to_string()
    } else {
        value
    }
}

/// GET /api/settings
#[utoipa::path(get, path = "/api/settings", tag = "settings", responses((status = 200, description = "OK"), (status = 401, description = "Authentication required")))]
pub(crate) async fn get_settings(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
) -> Result<Json<serde_json::Value>, ApiError> {
    let access = super::rbac::require_default_organization(
        &state.pool,
        &headers,
        super::rbac::MinRole::Maintainer,
    )
    .await?;
    let actor = access.user;
    let entries = db::config::get_all_config(&state.pool).await?;

    let mut map = serde_json::Map::new();
    let mut legacy_llm_key = false;
    for entry in entries {
        if entry.key == "llm_api_key" {
            legacy_llm_key = crate::llm::usable_secret(&entry.value);
        }
        if HIDDEN_KEYS.contains(&entry.key.as_str())
            || RETIRED_RUNTIME_KEYS.contains(&entry.key.as_str())
            || (!actor.is_bootstrap && OIDC_KEYS.contains(&entry.key.as_str()))
        {
            continue;
        }
        let value = mask_if_sensitive(&entry.key, entry.value);
        map.insert(entry.key, json!(value));
    }
    let org_keys = db::organization_secrets::list_keys(&state.pool, &access.organization_id)
        .await
        .map_err(|error| ApiError::internal_error(format!("{error}")))?;
    let llm_api_key_has_key = legacy_llm_key || org_keys.iter().any(|key| key == "llm_api_key");
    if llm_api_key_has_key {
        // The console renders the masked placeholder; derive it from presence so
        // an organization secret shows up like a stored app_config value.
        map.insert("llm_api_key".into(), json!("••••••••"));
    }
    map.insert("llm_api_key_has_key".into(), json!(llm_api_key_has_key));
    map.insert(
        "openrouter_api_key_has_key".into(),
        json!(org_keys.iter().any(|key| key == "openrouter_api_key")),
    );
    if let Some(strictness) =
        db::review_defaults::strictness_for_organization(&state.pool, &access.organization_id)
            .await?
    {
        map.insert("review_strictness".into(), json!(strictness));
    }

    // Offline is a kill-switch independent of the LLM gateway credential. Surface the
    // effective value when `CODASAURUS_OFFLINE` in the process env overrides DB.
    let db_off = map
        .get("offline_mode")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let (effective, source) = crate::bot::offline::offline_mode_source(db_off.as_deref());
    map.insert("offline_mode_effective".into(), json!(effective));
    map.insert("offline_mode_source".into(), json!(source));
    // Prefer the dashboard kill-switch when it is on in app_config.
    if effective {
        map.insert(
            "offline_mode_hint".into(),
            json!(
                "Offline mode is on in app_config (Settings → System). It is independent of your LLM API key — turn the toggle off and Save."
            ),
        );
    }

    Ok(Json(serde_json::Value::Object(map)))
}

fn parse_nonnegative_int(value: &str, key: &str) -> Result<(), ApiError> {
    if value.trim().is_empty() {
        return Ok(());
    }
    value
        .trim()
        .parse::<usize>()
        .map(|_| ())
        .map_err(|_| ApiError::bad_request(format!("{key} must be a non-negative integer")))
}

fn parse_boolish(value: &str, key: &str) -> Result<(), ApiError> {
    if value.trim().is_empty() {
        return Ok(());
    }
    let v = value.trim().to_ascii_lowercase();
    if matches!(
        v.as_str(),
        "1" | "0" | "true" | "false" | "yes" | "no" | "on" | "off"
    ) {
        Ok(())
    } else {
        Err(ApiError::bad_request(format!(
            "{key} must be a boolean (true/false or 1/0)"
        )))
    }
}

/// Pure validation for `PUT /api/settings/:key`. Split out so it is
/// unit-testable without a database; the handler only does I/O.
fn validate_setting(key: &str, value: &str) -> Result<(), ApiError> {
    if key == "review_strictness" {
        let v = value.trim().to_ascii_lowercase();
        if !matches!(
            v.as_str(),
            "lenient" | "balanced" | "strict" | "nitpick" | ""
        ) {
            return Err(ApiError::bad_request(
                "review_strictness must be lenient|balanced|strict|nitpick",
            ));
        }
        return Ok(());
    }
    if key == "llm_daily_budget_usd" {
        crate::llm::budget::parse_daily_budget_usd(value).map_err(ApiError::bad_request)?;
        return Ok(());
    }

    match key {
        "max_warnings" | "max_blocking" => parse_nonnegative_int(value, key)?,
        "offline_mode" => parse_boolish(value, key)?,
        _ => {}
    }
    Ok(())
}

/// Actionable 400 for keys the dashboard cannot write because they come from
/// the server environment.
fn deployment_key_hint(key: &str) -> Option<String> {
    let upper = key.to_ascii_uppercase();
    if RETIRED_RUNTIME_KEYS.contains(&key) {
        Some(format!(
            "{key} is a deployment setting; set CODASAURUS_{upper} in the server environment and restart"
        ))
    } else if OIDC_KEYS.contains(&key) {
        Some(format!(
            "{key} is a deployment setting; set {upper} in the server environment and restart"
        ))
    } else {
        None
    }
}

/// Async-only checks (SSRF URL validation) that need I/O.
async fn validate_setting_async(key: &str, value: &str) -> Result<(), ApiError> {
    if key == "jira_base_url" && !value.trim().is_empty() {
        crate::ssrf::validate_http_url_resolved(value.trim(), false)
            .await
            .map_err(ApiError::bad_request)?;
    }
    Ok(())
}

/// PUT /api/settings/:key
#[utoipa::path(put, path = "/api/settings/{key}", tag = "settings", params(("key" = String, Path, description = "Setting key")), responses((status = 200, description = "OK"), (status = 401, description = "Authentication required")))]
pub(crate) async fn set_setting(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Path(key): Path<String>,
    Json(body): Json<SetSettingBody>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if key == "review_strictness" {
        let access =
            super::rbac::require_organization(&state.pool, &headers, super::rbac::MinRole::Owner)
                .await?;
        validate_setting(&key, &body.value)?;
        let value = body.value.trim().to_ascii_lowercase();
        db::review_defaults::set_strictness(
            &state.pool,
            &access.organization_id,
            (!value.is_empty()).then_some(value.as_str()),
        )
        .await?;
        db::audit::log_organization_setting(
            &state.pool,
            &access.organization_id,
            &access.user.email,
            &key,
        )
        .await;
        return Ok(Json(
            json!({ "status": "ok", "key": key, "restart_required": false }),
        ));
    }
    if key == "llm_api_key" || key == "openrouter_api_key" {
        let access =
            super::rbac::require_organization(&state.pool, &headers, super::rbac::MinRole::Owner)
                .await?;
        // Don't persist the masked placeholder from GET /settings.
        if body.value.contains('•') || body.value.contains('*') {
            return Ok(Json(
                json!({ "status": "ok", "key": key, "skipped": "unchanged" }),
            ));
        }
        if body.value.is_empty() {
            db::organization_secrets::delete_secret(&state.pool, &access.organization_id, &key)
                .await
                .map_err(|error| ApiError::internal_error(format!("{error}")))?;
            if key == "llm_api_key" && access.organization_id == db::DEFAULT_ORGANIZATION_ID {
                db::config::delete_config(&state.pool, &key).await?;
            }
            db::audit::log_event(
                &state.pool,
                &access.organization_id,
                "settings.updated",
                Some(&access.user.email),
                Some(&key),
                None,
            )
            .await;
            return Ok(Json(json!({ "status": "ok", "key": key, "cleared": true })));
        }
        db::organization_secrets::set_secret(
            &state.pool,
            &access.organization_id,
            &key,
            &body.value,
        )
        .await
        .map_err(|error| ApiError::internal_error(format!("{error}")))?;
        // Compatibility mirror: the single-organization resolver still reads
        // app_config, so only the instance workspace gets a plaintext copy.
        if key == "llm_api_key" && access.organization_id == db::DEFAULT_ORGANIZATION_ID {
            db::config::set_config(&state.pool, &key, &body.value).await?;
        }
        db::audit::log_event(
            &state.pool,
            &access.organization_id,
            "settings.updated",
            Some(&access.user.email),
            Some(&key),
            None,
        )
        .await;
        return Ok(Json(
            json!({ "status": "ok", "key": key, "restart_required": false }),
        ));
    }
    if !ALLOWED_KEYS.contains(&key.as_str()) {
        super::rbac::require_owner(&state, &headers).await?;
        return Err(ApiError::bad_request(
            deployment_key_hint(&key).unwrap_or_else(|| format!("Unknown setting: {key}")),
        ));
    }
    let actor = super::rbac::require_owner(&state, &headers).await?;
    // Don't persist the masked placeholder from GET /settings.
    // Empty `metrics_token` clears the token; other secrets keep prior values when blank.
    if SENSITIVE_KEYS.contains(&key.as_str()) {
        if body.value.contains('•') || body.value.contains('*') {
            return Ok(Json(
                json!({ "status": "ok", "key": key, "skipped": "unchanged" }),
            ));
        }
        if body.value.is_empty() {
            if key == "metrics_token" {
                db::config::delete_config(&state.pool, &key).await?;
                db::audit::log_event(
                    &state.pool,
                    db::DEFAULT_ORGANIZATION_ID,
                    "settings.updated",
                    Some(&actor.email),
                    Some("setting"),
                    None,
                )
                .await;
                return Ok(Json(json!({ "status": "ok", "key": key, "cleared": true })));
            }
            return Ok(Json(
                json!({ "status": "ok", "key": key, "skipped": "unchanged" }),
            ));
        }
    }
    validate_setting(&key, &body.value)?;
    validate_setting_async(&key, &body.value).await?;

    if key == "llm_daily_budget_usd" {
        let budget = crate::llm::budget::parse_daily_budget_usd(&body.value)
            .map_err(ApiError::bad_request)?;
        let stored_key = db::config::get_config(&state.pool, "llm_api_key").await?;
        if let (Some(client), Some(key)) = (
            crate::llm::gateway::GatewayClient::from_env(),
            stored_key.filter(|key| !key.is_empty()),
        ) {
            client.update_key_budget(&key, budget).await.map_err(|e| {
                tracing::error!(error = %e, "gateway budget update failed");
                ApiError::bad_request("Could not update the LLM budget in the gateway")
            })?;
        }
    }

    db::config::set_config(&state.pool, &key, &body.value).await?;
    if let Some(mcp_key) = db::config::ticket_mcp_key(&key) {
        db::config::set_config(&state.pool, mcp_key, &body.value).await?;
    }
    db::audit::log_event(
        &state.pool,
        db::DEFAULT_ORGANIZATION_ID,
        "settings.updated",
        Some(&actor.email),
        Some(&key),
        None,
    )
    .await;
    if key == "offline_mode" {
        let on = crate::util::flag_truthy(&body.value);
        crate::registry::set_offline_mode(on);
    }

    Ok(Json(json!({
        "status": "ok",
        "key": key,
        "restart_required": false,
    })))
}

#[utoipa::path(get, path = "/api/settings/github", tag = "settings", responses((status = 200, description = "OK"), (status = 401, description = "Authentication required")))]
pub(crate) async fn get_github_settings(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
) -> Result<Json<serde_json::Value>, ApiError> {
    super::rbac::require_maintainer(&state, &headers).await?;
    let deployment = crate::deployment::deployment();
    let app_id = deployment.github_app_id();
    let app_name = db::config::get_config(&state.pool, "github_app_name")
        .await
        .ok()
        .flatten();

    Ok(Json(json!({
        "app_id": app_id,
        "app_name": app_name,
        "slug": deployment.github_app_slug(),
        "configured": app_id.is_some(),
    })))
}

/// DELETE /api/settings/github — disconnect reviews locally without deleting
/// deployment-owned credentials.
#[utoipa::path(delete, path = "/api/settings/github", tag = "settings", responses((status = 200, description = "OK"), (status = 401, description = "Authentication required")))]
pub(crate) async fn delete_github_settings(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
) -> Result<Json<serde_json::Value>, ApiError> {
    let actor = super::rbac::require_owner(&state, &headers).await?;
    // Only the display name is dashboard-owned. App credentials and the slug are
    // deployment settings (`GITHUB_APP_*`); deleting their rows here would be a
    // dashboard write to deployment config, so they are left untouched.
    db::config::delete_config(&state.pool, "github_app_name").await?;
    // Drop live credentials so webhooks fail closed and workers stop minting tokens.
    crate::bot::clear_bot_config();
    // Without live App credentials we cannot talk to GitHub; stop reviewing locally.
    let _ = crate::db::db_execute!(&state.pool, "UPDATE repos SET active = false");
    db::audit::log_event(
        &state.pool,
        db::DEFAULT_ORGANIZATION_ID,
        "github.config_cleared",
        Some(&actor.email),
        Some("github_app"),
        None,
    )
    .await;
    Ok(Json(json!({
        "status": "ok",
        "message": "GitHub reviews disconnected locally and repositories marked inactive. GitHub App credentials are deployment-owned (GITHUB_APP_*); their stored rows were left untouched. This does not uninstall the App on GitHub."
    })))
}

async fn clear_config_keys(pool: &db::DbPool, keys: &[&str]) -> Result<(), ApiError> {
    db::config::delete_configs(pool, keys).await?;
    Ok(())
}

fn http_client(secs: u64) -> Result<reqwest::Client, ApiError> {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(secs))
        .build()
        .map_err(|e| ApiError::internal_error(format!("HTTP client: {e}")))
}

/// POST /api/settings/github/test — verify App JWT against GET /app.
#[utoipa::path(post, path = "/api/settings/github/test", tag = "settings", responses((status = 200, description = "OK"), (status = 401, description = "Authentication required")))]
pub(crate) async fn test_github_connection(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
) -> Result<Json<serde_json::Value>, ApiError> {
    super::rbac::require_maintainer(&state, &headers).await?;

    let cfg = crate::bot::current_bot_config();
    let (app_id, private_key) = if let Some(c) = cfg {
        (c.app_id, c.private_key)
    } else {
        super::github_app_credentials()
            .ok_or_else(|| ApiError::bad_request("GitHub App is not configured"))?
    };

    let token = github_jwt::create_app_jwt(&app_id, &private_key)
        .map_err(|e| ApiError::upstream("Invalid GitHub App credentials", e))?;

    let client = http_client(10)?;
    let resp = client
        .get(crate::github_api::url("/app"))
        .header("Authorization", format!("Bearer {token}"))
        .header("User-Agent", "codasaurus")
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| ApiError::upstream("Could not reach the GitHub API", e))?;

    if !resp.status().is_success() {
        return Err(ApiError::bad_request(format!(
            "GitHub rejected App credentials (HTTP {})",
            resp.status()
        )));
    }

    let body: serde_json::Value = resp.json().await.unwrap_or(json!({}));
    let name = body["name"].as_str().unwrap_or("GitHub App");
    Ok(Json(json!({
        "status": "ok",
        "ok": true,
        "message": format!("Connected as {name}"),
        "app_id": app_id,
        "app_name": name,
    })))
}

/// DELETE /api/settings/oidc — rejected: OIDC is deployment-owned.
#[utoipa::path(delete, path = "/api/settings/oidc", tag = "settings", responses((status = 400, description = "OIDC is a deployment setting"), (status = 401, description = "Authentication required")))]
pub(crate) async fn delete_oidc_settings(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
) -> Result<Json<serde_json::Value>, ApiError> {
    super::rbac::require_instance_operator(&state, &headers).await?;
    Err(ApiError::bad_request(
        "OIDC is a deployment setting and cannot be cleared from the dashboard. \
         Remove OIDC_* / ZITADEL_* from the server environment and restart.",
    ))
}

/// POST /api/settings/oidc/test — fetch OpenID discovery document.
#[utoipa::path(post, path = "/api/settings/oidc/test", tag = "settings", responses((status = 200, description = "OK"), (status = 401, description = "Authentication required")))]
pub(crate) async fn test_oidc_connection(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
) -> Result<Json<serde_json::Value>, ApiError> {
    super::rbac::require_instance_operator(&state, &headers).await?;

    let issuer = crate::deployment::deployment()
        .oidc_issuer()
        .ok_or_else(|| ApiError::bad_request("OIDC issuer is not configured"))?;
    crate::ssrf::validate_http_url_resolved(&issuer, false)
        .await
        .map_err(ApiError::bad_request)?;

    let discovery_url = format!("{issuer}/.well-known/openid-configuration");
    let client = http_client(10)?;
    let resp = client
        .get(&discovery_url)
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|e| ApiError::upstream("Could not reach the OIDC provider", e))?;

    if !resp.status().is_success() {
        return Err(ApiError::bad_request(format!(
            "OIDC discovery failed (HTTP {})",
            resp.status()
        )));
    }

    let body: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| ApiError::upstream("OIDC provider returned an unexpected response", e))?;

    let auth = body["authorization_endpoint"].as_str().unwrap_or("");
    let token = body["token_endpoint"].as_str().unwrap_or("");
    if auth.is_empty() || token.is_empty() {
        return Err(ApiError::bad_request(
            "OIDC discovery missing authorization_endpoint or token_endpoint",
        ));
    }

    Ok(Json(json!({
        "status": "ok",
        "ok": true,
        "message": "OIDC discovery succeeded",
        "issuer": issuer,
        "authorization_endpoint": auth,
        "token_endpoint": token,
    })))
}

/// DELETE /api/settings/tickets — clear Jira + Linear config.
#[utoipa::path(delete, path = "/api/settings/tickets", tag = "settings", responses((status = 200, description = "OK"), (status = 401, description = "Authentication required")))]
pub(crate) async fn delete_ticket_settings(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
) -> Result<Json<serde_json::Value>, ApiError> {
    let actor = super::rbac::require_owner(&state, &headers).await?;
    clear_config_keys(&state.pool, TICKET_KEYS).await?;
    db::audit::log_event(
        &state.pool,
        db::DEFAULT_ORGANIZATION_ID,
        "tickets.config_cleared",
        Some(&actor.email),
        Some("tickets"),
        None,
    )
    .await;
    Ok(Json(json!({
        "status": "ok",
        "message": "Jira and Linear configuration cleared.",
    })))
}

/// POST /api/settings/jira/test — GET /rest/api/3/myself.
#[utoipa::path(post, path = "/api/settings/jira/test", tag = "settings", responses((status = 200, description = "OK"), (status = 401, description = "Authentication required")))]
pub(crate) async fn test_jira_connection(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
) -> Result<Json<serde_json::Value>, ApiError> {
    super::rbac::require_maintainer(&state, &headers).await?;

    let base = db::config::get_config(&state.pool, "jira_base_url")
        .await?
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| ApiError::bad_request("Jira base URL is not configured"))?;
    let email = db::config::get_config(&state.pool, "jira_email")
        .await?
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| ApiError::bad_request("Jira email is not configured"))?;
    let token = db::config::get_config(&state.pool, "jira_api_token")
        .await?
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| ApiError::bad_request("Jira API token is not configured"))?;

    let base = base.trim().trim_end_matches('/');
    crate::ssrf::validate_http_url_resolved(base, false)
        .await
        .map_err(ApiError::bad_request)?;

    let url = format!("{base}/rest/api/3/myself");
    let client = http_client(10)?;
    let resp = client
        .get(&url)
        .basic_auth(&email, Some(&token))
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|e| ApiError::upstream("Could not reach Jira", e))?;

    if !resp.status().is_success() {
        return Err(ApiError::bad_request(format!(
            "Jira rejected credentials (HTTP {})",
            resp.status()
        )));
    }

    let body: serde_json::Value = resp.json().await.unwrap_or(json!({}));
    let display = body["displayName"]
        .as_str()
        .or_else(|| body["emailAddress"].as_str())
        .unwrap_or("Jira user");

    Ok(Json(json!({
        "status": "ok",
        "ok": true,
        "message": format!("Connected as {display}"),
    })))
}

/// POST /api/settings/linear/test — GraphQL viewer query.
#[utoipa::path(post, path = "/api/settings/linear/test", tag = "settings", responses((status = 200, description = "OK"), (status = 401, description = "Authentication required")))]
pub(crate) async fn test_linear_connection(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
) -> Result<Json<serde_json::Value>, ApiError> {
    super::rbac::require_maintainer(&state, &headers).await?;

    let api_key = db::config::get_config(&state.pool, "linear_api_key")
        .await?
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| ApiError::bad_request("Linear API key is not configured"))?;

    let client = http_client(10)?;
    let query = json!({ "query": "{ viewer { id name email } }" });
    let resp = client
        .post("https://api.linear.app/graphql")
        .header("Authorization", api_key.as_str())
        .header("Content-Type", "application/json")
        .json(&query)
        .send()
        .await
        .map_err(|e| ApiError::upstream("Could not reach Linear", e))?;

    if !resp.status().is_success() {
        return Err(ApiError::bad_request(format!(
            "Linear rejected credentials (HTTP {})",
            resp.status()
        )));
    }

    let body: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| ApiError::upstream("Linear returned an unexpected response", e))?;

    if body.get("errors").is_some() {
        let msg = body["errors"][0]["message"]
            .as_str()
            .unwrap_or("GraphQL error");
        return Err(ApiError::upstream("Linear rejected the request", msg));
    }

    let viewer = &body["data"]["viewer"];
    if viewer.is_null() {
        return Err(ApiError::bad_request(
            "Linear API returned no viewer (check API key)",
        ));
    }
    let name = viewer["name"]
        .as_str()
        .or_else(|| viewer["email"].as_str())
        .unwrap_or("Linear user");

    Ok(Json(json!({
        "status": "ok",
        "ok": true,
        "message": format!("Connected as {name}"),
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strictness_accepts_known_levels_and_blank() {
        for v in ["lenient", "balanced", "strict", "nitpick", "", "  Strict  "] {
            assert!(validate_setting("review_strictness", v).is_ok(), "{v}");
        }
        assert!(validate_setting("review_strictness", "chaotic").is_err());
    }

    #[test]
    fn retired_runtime_keys_are_not_writable() {
        const RETIRED: &[&str] = &[
            "audit_retention_days",
            "queue_workers",
            "max_concurrent_reviews",
            "hsts",
            "review_timeout_secs",
            "max_inline_comments",
            "max_reviewer_files",
            "max_comment_bytes",
            "max_llm_diff_chars",
            "auto_improve_max_files",
            "auto_improve_max_diff",
            "insecure_cookies",
            "secure_cookies",
        ];
        for key in RETIRED {
            assert!(!ALLOWED_KEYS.contains(key), "{key} must be env-only");
            assert!(RETIRED_RUNTIME_KEYS.contains(key), "{key} must be retired");
            let hint = deployment_key_hint(key).expect(key);
            assert!(
                hint.contains(&format!("CODASAURUS_{}", key.to_ascii_uppercase())),
                "{hint}"
            );
        }
        assert!(deployment_key_hint("bogus_key").is_none());
        assert!(ALLOWED_KEYS.contains(&"metrics_token"));
    }

    #[test]
    fn numeric_bounds_reject_out_of_range() {
        assert!(validate_setting("llm_daily_budget_usd", "abc").is_err());
        assert!(validate_setting("llm_daily_budget_usd", "12.5").is_ok());

        assert!(validate_setting("max_warnings", "0").is_ok());
        assert!(validate_setting("max_warnings", "not-a-number").is_err());
        assert!(validate_setting("max_blocking", "0").is_ok());
        assert!(validate_setting("max_blocking", "-1").is_err());
    }

    #[test]
    fn boolish_and_url_shapes() {
        for v in ["true", "1", "yes", "off", ""] {
            assert!(validate_setting("offline_mode", v).is_ok(), "{v}");
        }
        assert!(validate_setting("offline_mode", "maybe").is_err());
        // jira_base_url's URL and SSRF checks live in validate_setting_async.
        assert!(validate_setting("jira_base_url", "https://jira.example.com").is_ok());
        // Unknown keys pass through — the ALLOWED_KEYS gate lives in the handler.
        assert!(validate_setting("custom_instructions", "anything").is_ok());
    }

    #[test]
    fn deployment_owned_keys_are_hidden_and_rejected() {
        assert!(HIDDEN_KEYS.contains(&"public_url"));
        for key in [
            "public_url",
            "oidc_issuer",
            "oidc_client_id",
            "oidc_client_secret",
            "oidc_redirect_uri",
            "oidc_scopes",
            "oidc_allow_open_join",
            "oidc_allow_public_client",
        ] {
            assert!(!ALLOWED_KEYS.contains(&key), "{key} must be env-only");
        }
    }
}
