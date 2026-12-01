//! Public onboarding routes for a sign-in that has no workspace yet.
//!
//! These handlers cannot use the protected middleware: its membership view
//! deliberately hides orgless sessions. Authentication reads `sessions`
//! directly instead.

use axum::{
    extract::State,
    http::HeaderMap,
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::{
    db::{self, identities::OnboardingSession},
    deployment::deployment,
};

use super::{auth, errors::ApiError, AppState};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/status", get(status))
        .route("/workspace", post(create_workspace))
        .route("/repos", get(list_repos))
        .route("/complete", post(complete))
}

async fn session(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<(String, OnboardingSession), ApiError> {
    let token = auth::extract_token(headers)
        .ok_or_else(|| ApiError::unauthorized("Authentication required"))?;
    let session = db::identities::onboarding_session(&state.pool, &token)
        .await
        .map_err(ApiError::internal_error)?
        .ok_or_else(|| ApiError::unauthorized("Authentication required"))?;
    Ok((token, session))
}

#[derive(sqlx::FromRow, serde::Serialize)]
struct RepoSummary {
    id: i64,
    full_name: String,
    private: bool,
}

async fn organization_repos(
    state: &AppState,
    organization_id: Option<&str>,
) -> Result<Vec<RepoSummary>, ApiError> {
    let Some(organization_id) = organization_id else {
        return Ok(Vec::new());
    };
    sqlx::query_as(
        "SELECT github_id AS id, full_name, private FROM repos
         WHERE organization_id = $1::text::uuid AND active AND github_id IS NOT NULL
         ORDER BY full_name",
    )
    .bind(organization_id)
    .fetch_all(state.pool.as_pg())
    .await
    .map_err(ApiError::internal_error)
}

/// GET /api/onboarding/status
pub(crate) async fn status(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let (_, session) = session(&state, &headers).await?;
    let repos = organization_repos(&state, session.organization_id.as_deref()).await?;
    Ok(Json(json!({
        "mode": deployment().mode().as_str(),
        "has_workspace": session.organization_id.is_some(),
        "repos": repos,
        "password_login_enabled": auth::password_login_enabled(&state.pool).await,
    })))
}

#[derive(Deserialize)]
pub(crate) struct WorkspaceBody {
    organization_id: String,
}

/// POST /api/onboarding/workspace
pub(crate) async fn create_workspace(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<WorkspaceBody>,
) -> Result<Json<Value>, ApiError> {
    let (session_token, session) = session(&state, &headers).await?;
    let organization_id = Uuid::parse_str(&body.organization_id)
        .map_err(|_| ApiError::bad_request("organization_id must be a UUID"))?
        .to_string();
    let is_member: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT FROM organization_memberships
                        WHERE organization_id = $1::text::uuid AND user_id = $2)",
    )
    .bind(&organization_id)
    .bind(session.user_id)
    .fetch_one(state.pool.as_pg())
    .await
    .map_err(ApiError::internal_error)?;
    if !is_member {
        return Err(ApiError::forbidden(
            "You are not a member of this organization",
        ));
    }
    let bound = db::identities::bind_session_organization(
        &state.pool,
        &session_token,
        session.user_id,
        &organization_id,
    )
    .await
    .map_err(ApiError::internal_error)?;
    if !bound {
        return Err(ApiError::internal(
            "Unable to bind the session to the workspace",
        ));
    }
    Ok(Json(json!({
        "ok": true,
        "organization_id": organization_id,
    })))
}

/// GET /api/onboarding/repos
pub(crate) async fn list_repos(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let (_, session) = session(&state, &headers).await?;
    let repositories = organization_repos(&state, session.organization_id.as_deref()).await?;
    Ok(Json(json!({ "repositories": repositories })))
}

/// POST /api/onboarding/complete
pub(crate) async fn complete(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let (_, session) = session(&state, &headers).await?;
    if session.organization_id.is_none() {
        return Err(ApiError::bad_request(
            "Create a workspace before completing onboarding",
        ));
    }
    Ok(Json(json!({ "ok": true })))
}
