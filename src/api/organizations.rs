use axum::extract::State;
use axum::http::HeaderMap;
use axum::routing::{get, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use super::errors::ApiError;
use super::rbac::{require_organization, MinRole};
use super::{auth, AppState};
use crate::db;

pub(super) fn router() -> Router<AppState> {
    Router::new()
        .route("/", get(list).post(create))
        .route("/active", put(switch))
}

#[utoipa::path(get, path = "/api/organizations", tag = "organizations", responses((status = 200, description = "Memberships and active organization")))]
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

#[derive(Deserialize)]
pub(super) struct CreateOrganization {
    name: String,
    slug: String,
}

#[utoipa::path(post, path = "/api/organizations", tag = "organizations", responses((status = 200, description = "Organization created")))]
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
    if slug.is_empty()
        || slug.len() > 63
        || slug.split('-').any(|part| {
            part.is_empty()
                || !part
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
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

#[derive(Deserialize)]
pub(super) struct SwitchOrganization {
    organization_id: uuid::Uuid,
}

#[utoipa::path(put, path = "/api/organizations/active", tag = "organizations", responses((status = 200, description = "Active organization changed"), (status = 404, description = "Organization unavailable")))]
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
