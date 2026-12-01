//! Learning rules administration API.

use axum::{
    extract::{Path, State},
    http::HeaderMap,
    routing::{delete, get, post},
    Json, Router,
};
use serde_json::{json, Map, Value};

use crate::learning::store::LearningStore;

use super::{
    errors::ApiError,
    rbac::{self, MinRole},
    AppState,
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/rules", get(list_rules))
        .route("/rules/{id}", delete(delete_rule))
        .route("/rules/{id}/approve", post(approve_rule))
        .route("/rules/{id}/archive", post(archive_rule))
}

#[utoipa::path(
    get,
    path = "/api/learning/rules",
    tag = "learning",
    responses(
        (status = 200, description = "OK"),
        (status = 401, description = "Authentication required"),
    ),
)]
pub(crate) async fn list_rules(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let access = rbac::require_organization(&state.pool, &headers, MinRole::Maintainer).await?;

    let store = LearningStore::for_organization(&state.pool, &access.organization_id);

    let rules = store
        .list_rules()
        .await
        .map_err(ApiError::internal_error)?
        .into_iter()
        .map(|rule| {
            json!({
                "id": rule.id,
                "detector": rule.detector,
                "file_pattern": rule.file_pattern,
                "message_pattern": rule.message_pattern,
                "action": rule.action.as_str(),
                "reason": rule.reason,
                "status": rule.status,
                "source_count": rule.source_count,
                "repo_full_name": rule.repo_full_name,
                "created_at": rule.created_at,
            })
        })
        .collect();

    Ok(Json(Value::Object(Map::from_iter([(
        "rules".into(),
        Value::Array(rules),
    )]))))
}

enum RuleMutation {
    Approve,
    Archive,
    Delete,
}

async fn mutate_rule(
    state: &AppState,
    headers: &HeaderMap,
    id: String,
    mutation: RuleMutation,
) -> Result<Json<Value>, ApiError> {
    let access = rbac::require_organization(&state.pool, headers, MinRole::Maintainer).await?;

    let store = LearningStore::for_organization(&state.pool, &access.organization_id);

    let (changed, not_found) = match mutation {
        RuleMutation::Approve => (
            store.approve_rule(&id).await,
            "rule not found or not suggested",
        ),
        RuleMutation::Archive => (store.archive_rule(&id).await, "rule not found"),
        RuleMutation::Delete => (store.delete_rule(&id).await, "rule not found"),
    };

    if !changed.map_err(ApiError::internal_error)? {
        return Err(ApiError::not_found(not_found));
    }

    Ok(Json(json!({ "status": "ok", "id": id })))
}

#[utoipa::path(
    post,
    path = "/api/learning/rules/{id}/approve",
    tag = "learning",
    params(("id" = String, Path, description = "Rule id")),
    responses(
        (status = 200, description = "OK"),
        (status = 401, description = "Authentication required"),
    ),
)]
pub(crate) async fn approve_rule(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    mutate_rule(&state, &headers, id, RuleMutation::Approve).await
}

#[utoipa::path(
    post,
    path = "/api/learning/rules/{id}/archive",
    tag = "learning",
    params(("id" = String, Path, description = "Rule id")),
    responses(
        (status = 200, description = "OK"),
        (status = 401, description = "Authentication required"),
    ),
)]
pub(crate) async fn archive_rule(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    mutate_rule(&state, &headers, id, RuleMutation::Archive).await
}

#[utoipa::path(
    delete,
    path = "/api/learning/rules/{id}",
    tag = "learning",
    params(("id" = String, Path, description = "Rule id")),
    responses(
        (status = 200, description = "OK"),
        (status = 401, description = "Authentication required"),
    ),
)]
pub(crate) async fn delete_rule(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    mutate_rule(&state, &headers, id, RuleMutation::Delete).await
}
