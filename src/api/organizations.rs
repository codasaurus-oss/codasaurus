use axum::{
    extract::{Path, State},
    http::HeaderMap,
    routing::{get, put},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::db;

use super::{
    auth,
    errors::ApiError,
    rbac::{require_organization, MinRole},
    settings::{mask_if_sensitive, SetSettingBody},
    AppState,
};

pub(super) fn router() -> Router<AppState> {
    Router::new()
        .route("/", get(list).post(create))
        .route("/active", put(switch))
        .route("/settings", get(get_settings))
        .route("/settings/{key}", put(set_setting))
}

#[derive(Deserialize)]
pub(super) struct CreateOrganization {
    name: String,
    slug: String,
}

#[derive(Deserialize)]
pub(super) struct SwitchOrganization {
    organization_id: Uuid,
}

#[utoipa::path(
    get,
    path = "/api/organizations",
    tag = "organizations",
    responses(
        (status = 200, description = "Memberships and active organization"),
    ),
)]
pub(super) async fn list(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let access = require_organization(&state.pool, &headers, MinRole::Viewer).await?;
    let memberships = db::organizations::list_memberships(&state.pool, &access.user.email).await?;

    Ok(Json(json!({
        "active_organization_id": access.organization_id,
        "instance_workspace": access.organization_id == db::DEFAULT_ORGANIZATION_ID,
        "organizations": memberships,
    })))
}

#[utoipa::path(
    post,
    path = "/api/organizations",
    tag = "organizations",
    responses(
        (status = 200, description = "Organization created"),
    ),
)]
pub(super) async fn create(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(input): Json<CreateOrganization>,
) -> Result<Json<Value>, ApiError> {
    let access = require_organization(&state.pool, &headers, MinRole::Viewer).await?;

    let name = input.name.trim();
    let slug = input.slug.trim();

    if name.is_empty() || name.chars().count() > 120 {
        return Err(ApiError::bad_request(
            "Organization name must be 1 to 120 characters",
        ));
    }

    if slug.len() > 63
        || slug.split('-').any(|part| {
            part.is_empty()
                || !part
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        })
    {
        return Err(ApiError::bad_request(
            "Use lowercase letters, digits and single hyphens in the slug",
        ));
    }

    let organization = db::organizations::create_for_member(
        &state.pool,
        &access.user.email,
        &access.organization_id,
        slug,
        name,
    )
    .await?
    .ok_or_else(|| ApiError::bad_request("Organization slug is unavailable"))?;

    Ok(Json(json!({ "organization": organization })))
}

#[utoipa::path(
    put,
    path = "/api/organizations/active",
    tag = "organizations",
    responses(
        (status = 200, description = "Active organization changed"),
        (status = 404, description = "Organization unavailable"),
    ),
)]
pub(super) async fn switch(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(input): Json<SwitchOrganization>,
) -> Result<Json<Value>, ApiError> {
    let token = auth::extract_token(&headers)
        .ok_or_else(|| ApiError::unauthorized("Authentication required"))?;

    let id = input.organization_id.to_string();

    if !db::sessions::switch_organization(&state.pool, &token, &id).await? {
        return Err(ApiError::not_found("Organization not found"));
    }

    Ok(Json(json!({ "active_organization_id": id })))
}

#[utoipa::path(
    get,
    path = "/api/organizations/settings",
    tag = "organizations",
    responses(
        (status = 200, description = "Organization settings"),
        (status = 401, description = "Authentication required"),
    ),
)]
pub(super) async fn get_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let access = require_organization(&state.pool, &headers, MinRole::Owner).await?;

    let settings = db::organizations::list_settings(&state.pool, &access.organization_id)
        .await?
        .into_iter()
        .map(|(key, value)| {
            let value = mask_if_sensitive(&key, value);
            (key, json!(value))
        })
        .collect();

    Ok(Json(Value::Object(Map::from_iter([(
        "settings".into(),
        Value::Object(settings),
    )]))))
}

#[utoipa::path(
    put,
    path = "/api/organizations/settings/{key}",
    tag = "organizations",
    params(("key" = String, Path, description = "Setting key")),
    responses(
        (status = 200, description = "Organization setting saved"),
        (status = 401, description = "Authentication required"),
    ),
)]
pub(super) async fn set_setting(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(key): Path<String>,
    Json(body): Json<SetSettingBody>,
) -> Result<Json<Value>, ApiError> {
    let access = require_organization(&state.pool, &headers, MinRole::Owner).await?;

    let key = key.trim();

    if key.is_empty() {
        return Err(ApiError::bad_request("Setting key must not be empty"));
    }

    db::organizations::set_setting(&state.pool, &access.organization_id, key, &body.value).await?;

    db::audit::log_organization_setting(
        &state.pool,
        &access.organization_id,
        &access.user.email,
        key,
    )
    .await;

    Ok(Json(json!({ "status": "ok", "key": key })))
}
