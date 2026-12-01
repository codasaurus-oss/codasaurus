//! MCP connector configuration for instance-wide servers and API keys.
//!
//! Custom servers use dynamic configuration keys (`mcp_<id>_*`), which
//! do not fit the static configuration allowlists in `settings.rs`.

use axum::{
    extract::{Path, State},
    http::HeaderMap,
    routing::{get, post, put},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{db, llm::gateway::GatewayClient, mcp, ssrf};

use super::{errors::ApiError, rbac, AppState};

const CUSTOM_SERVER_IDS_KEY: &str = "mcp_custom_server_ids";

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/servers", get(list_servers))
        .route("/servers/{id}", put(upsert_server).delete(delete_server))
        .route("/{id}/test", post(test_server))
}

fn validate_server_id(id: &str) -> Result<(), ApiError> {
    let valid = !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));

    if valid {
        Ok(())
    } else {
        Err(ApiError::bad_request(
            "MCP server id must be 1-64 ASCII letters, numbers, '-' or '_'",
        ))
    }
}

#[derive(Deserialize)]
pub(crate) struct UpsertServerBody {
    enabled: bool,
    /// Blank/omitted keeps the existing stored key unchanged.
    #[serde(default)]
    api_key: Option<String>,
    /// Required for custom servers; ignored for catalog servers.
    #[serde(default)]
    base_url: Option<String>,
    #[serde(default)]
    name: Option<String>,
}

async fn update_custom_server_ids(pool: &db::DbPool, id: &str, add: bool) -> Result<(), ApiError> {
    let mut ids: Vec<String> = match db::config::get_config(pool, CUSTOM_SERVER_IDS_KEY).await? {
        Some(raw) => serde_json::from_str(&raw).unwrap_or_else(|error| {
            tracing::warn!(%error, "mcp_custom_server_ids is corrupt; resetting");
            Vec::new()
        }),
        None => Vec::new(),
    };

    if add {
        if ids.iter().any(|existing| existing == id) {
            return Ok(());
        }

        ids.push(id.to_owned());
    } else {
        let previous_len = ids.len();

        ids.retain(|existing| existing.as_str() != id);

        if ids.len() == previous_len {
            return Ok(());
        }
    }

    let serialized = serde_json::to_string(&ids).expect("server id list is serializable");

    db::config::set_config(pool, CUSTOM_SERVER_IDS_KEY, &serialized).await?;

    Ok(())
}

async fn remove_gateway_server(id: &str, failure_message: &'static str) {
    if let Some(gateway) = GatewayClient::from_env() {
        let alias = format!("codasaurus_{id}");

        if let Err(error) = gateway.delete_mcp_server(&alias).await {
            tracing::warn!(server = %id, error = %error, "{failure_message}");
        }
    }
}

#[utoipa::path(
    get,
    path = "/api/mcp/servers",
    tag = "mcp",
    responses(
        (status = 200, description = "OK"),
        (status = 401, description = "Authentication required"),
    ),
)]
pub(crate) async fn list_servers(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    rbac::require_maintainer(&state, &headers).await?;

    let servers = mcp::list_servers(&state.pool).await;

    Ok(Json(json!({ "servers": servers })))
}

#[utoipa::path(
    put,
    path = "/api/mcp/servers/{id}",
    tag = "mcp",
    params(("id" = i64, Path, description = "Resource id")),
    responses(
        (status = 200, description = "OK"),
        (status = 401, description = "Authentication required"),
    ),
)]
pub(crate) async fn upsert_server(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<UpsertServerBody>,
) -> Result<Json<Value>, ApiError> {
    let actor = rbac::require_owner(&state, &headers).await?;

    validate_server_id(&id)?;

    let custom = mcp::catalog::find(&id).is_none();

    let base_url = if custom {
        let base_url = body
            .base_url
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ApiError::bad_request("base_url is required for a custom server"))?;

        ssrf::validate_http_url_resolved(base_url, false)
            .await
            .map_err(ApiError::bad_request)?;

        Some(base_url)
    } else {
        None
    };

    let enabled_key = format!("mcp_{id}_enabled");
    let api_key_key = format!("mcp_{id}_api_key");
    let base_url_key = format!("mcp_{id}_base_url");
    let name_key = format!("mcp_{id}_name");

    let api_key = body.api_key.as_deref().filter(|key| !key.is_empty());

    let mut entries = Vec::with_capacity(4);

    entries.push((
        enabled_key.as_str(),
        if body.enabled { "true" } else { "false" },
    ));

    if let Some(key) = api_key.filter(|key| !key.contains('•')) {
        entries.push((api_key_key.as_str(), key));
    }

    if let Some(base_url) = base_url {
        entries.push((base_url_key.as_str(), base_url));

        if let Some(name) = body
            .name
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            entries.push((name_key.as_str(), name));
        }
    }

    db::config::set_configs(&state.pool, &entries).await?;

    if let Some(key) = api_key {
        if let Some(ticket_key) = db::config::mcp_ticket_key(&api_key_key) {
            db::config::set_config(&state.pool, ticket_key, key).await?;
        }
    }

    if !body.enabled {
        remove_gateway_server(&id, "could not disable MCP server in LiteLLM").await;
    }

    if custom {
        update_custom_server_ids(&state.pool, &id, true).await?;
    }

    db::audit::log_event(
        &state.pool,
        db::DEFAULT_ORGANIZATION_ID,
        "mcp.server_updated",
        Some(&actor.email),
        Some(&id),
        None,
    )
    .await;

    Ok(Json(json!({ "status": "ok" })))
}

#[utoipa::path(
    delete,
    path = "/api/mcp/servers/{id}",
    tag = "mcp",
    params(("id" = i64, Path, description = "Resource id")),
    responses(
        (status = 200, description = "OK"),
        (status = 401, description = "Authentication required"),
    ),
)]
pub(crate) async fn delete_server(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let actor = rbac::require_owner(&state, &headers).await?;

    validate_server_id(&id)?;

    let custom = mcp::catalog::find(&id).is_none();

    let enabled_key = format!("mcp_{id}_enabled");
    let api_key_key = format!("mcp_{id}_api_key");
    let base_url_key = format!("mcp_{id}_base_url");
    let name_key = format!("mcp_{id}_name");

    let mut keys = Vec::with_capacity(if custom { 4 } else { 2 });

    keys.extend([enabled_key.as_str(), api_key_key.as_str()]);

    if custom {
        keys.extend([base_url_key.as_str(), name_key.as_str()]);
    }

    db::config::delete_configs(&state.pool, &keys).await?;

    remove_gateway_server(&id, "could not remove MCP server from LiteLLM").await;

    if custom {
        update_custom_server_ids(&state.pool, &id, false).await?;
    }

    db::audit::log_event(
        &state.pool,
        db::DEFAULT_ORGANIZATION_ID,
        "mcp.server_removed",
        Some(&actor.email),
        Some(&id),
        None,
    )
    .await;

    Ok(Json(json!({ "status": "ok" })))
}

/// Initializes the configured MCP server and retrieves its available tools.
#[utoipa::path(
    post,
    path = "/api/mcp/{id}/test",
    tag = "mcp",
    params(("id" = i64, Path, description = "Resource id")),
    responses(
        (status = 200, description = "OK"),
        (status = 401, description = "Authentication required"),
    ),
)]
pub(crate) async fn test_server(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    rbac::require_maintainer(&state, &headers).await?;

    validate_server_id(&id)?;

    let base_url_key = format!("mcp_{id}_base_url");
    let api_key_key = format!("mcp_{id}_api_key");

    let (stored_base_url, api_key) = tokio::join!(
        db::config::get_config(&state.pool, &base_url_key),
        db::config::get_config(&state.pool, &api_key_key),
    );

    let base_url = stored_base_url?
        .filter(|value| !value.is_empty())
        .or_else(|| mcp::catalog::find(&id).map(|entry| entry.base_url.to_owned()))
        .ok_or_else(|| ApiError::bad_request("Server is not configured"))?;

    let api_key = api_key?.unwrap_or_default();

    ssrf::validate_http_url_resolved(&base_url, false)
        .await
        .map_err(ApiError::bad_request)?;

    mcp::client::initialize(&base_url, &api_key)
        .await
        .map_err(|error| ApiError::upstream("Could not initialize the MCP server", error))?;

    let tools = mcp::client::tools_list(&base_url, &api_key)
        .await
        .map_err(|error| ApiError::upstream("Could not list MCP tools", error))?;

    Ok(Json(json!({
        "status": "ok",
        "ok": true,
        "tool_count": tools.len(),
    })))
}

#[cfg(test)]
mod tests {
    use super::validate_server_id;

    #[test]
    fn server_ids_are_safe_dynamic_config_key_components() {
        for id in ["context7", "my-server_2", "A1"] {
            assert!(validate_server_id(id).is_ok(), "{id}");
        }

        for id in ["", "has space", "../escape", "a/b", "a.b", "é"] {
            assert!(validate_server_id(id).is_err(), "{id}");
        }

        assert!(validate_server_id(&"a".repeat(64)).is_ok());
        assert!(validate_server_id(&"a".repeat(65)).is_err());
    }
}
