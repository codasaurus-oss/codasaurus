use axum::extract::{Query, State};
use axum::routing::get;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;

use crate::db;

use super::errors::ApiError;
use super::AppState;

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

/// GET /api/audit
#[utoipa::path(get, path = "/api/audit", tag = "audit", responses((status = 200, description = "OK"), (status = 401, description = "Authentication required")))]
pub(crate) async fn list_audit(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Query(params): Query<ListAuditParams>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let access =
        super::rbac::require_organization(&state.pool, &headers, super::rbac::MinRole::Maintainer)
            .await?;
    let limit = params.per_page.or(params.limit).unwrap_or(50).clamp(1, 500);
    let offset = if let Some(page) = params.page {
        (page.max(1) - 1).saturating_mul(limit)
    } else {
        params.offset.unwrap_or(0).max(0)
    };
    let event_type = params.event_type.as_deref();

    let (entries, total) = tokio::join!(
        db::audit::list_audit_entries(
            &state.pool,
            &access.organization_id,
            event_type,
            limit,
            offset
        ),
        db::audit::count_audit_entries(&state.pool, &access.organization_id, event_type),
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
        "retention_days": db::audit::retention_days(),
    })))
}
