use axum::{
    extract::{Query, State},
    http::HeaderMap,
    routing::get,
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::db::audit;

use super::{
    errors::ApiError,
    rbac::{self, MinRole},
    AppState,
};

#[derive(Deserialize, Default)]
pub struct ListAuditParams {
    pub event_type: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

pub fn router() -> Router<AppState> {
    Router::new().route("/", get(list_audit))
}

#[utoipa::path(
    get,
    path = "/api/audit",
    tag = "audit",
    responses(
        (status = 200, description = "OK"),
        (status = 401, description = "Authentication required"),
    ),
)]
pub(crate) async fn list_audit(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(params): Query<ListAuditParams>,
) -> Result<Json<Value>, ApiError> {
    let access = rbac::require_organization(&state.pool, &headers, MinRole::Maintainer).await?;

    let limit = params.per_page.or(params.limit).unwrap_or(50).clamp(1, 500);

    let offset = match params.page {
        Some(page) => (page.max(1) - 1).saturating_mul(limit),
        None => params.offset.unwrap_or(0).max(0),
    };

    let event_type = params.event_type.as_deref();

    let (entries, total) = tokio::join!(
        audit::list_audit_entries(
            &state.pool,
            &access.organization_id,
            event_type,
            limit,
            offset,
        ),
        audit::count_audit_entries(&state.pool, &access.organization_id, event_type),
    );

    let entries = entries?;
    let total = total?;
    let total_pages = total / limit + i64::from(total % limit != 0);

    Ok(Json(json!({
        "entries": entries,
        "total": total,
        "total_pages": total_pages.max(1),
        "limit": limit,
        "offset": offset,
        "retention_days": audit::retention_days(),
    })))
}
