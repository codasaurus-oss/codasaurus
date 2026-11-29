//! Role-based access helpers for the dashboard API.
//!
//! Hierarchy: owner > maintainer > viewer.

use axum::http::HeaderMap;

use crate::db;
use crate::db::models::UserView;

use super::auth;
use super::errors::ApiError;
use super::AppState;

/// Minimum role required for an action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MinRole {
    Viewer,
    Maintainer,
    Owner,
}

impl MinRole {
    fn rank(self) -> u8 {
        match self {
            MinRole::Viewer => 1,
            MinRole::Maintainer => 2,
            MinRole::Owner => 3,
        }
    }
}

pub fn role_rank(role: &str) -> u8 {
    match role {
        "owner" | "admin" => 3, // admin = legacy alias during migration
        "maintainer" => 2,
        "viewer" => 1,
        _ => 0,
    }
}

pub fn is_valid_role(role: &str) -> bool {
    matches!(role, "owner" | "maintainer" | "viewer")
}

pub fn normalize_role(role: &str) -> &str {
    match role {
        "admin" => "owner",
        r if is_valid_role(r) => r,
        _ => "viewer",
    }
}

/// Load the authenticated user from the session cookie.
pub async fn current_user(pool: &db::DbPool, headers: &HeaderMap) -> Result<UserView, ApiError> {
    let user = session_user(pool, headers).await?;
    Ok(UserView {
        email: user.email,
        role: normalize_role(&user.role).to_string(),
        is_bootstrap: user.is_bootstrap,
    })
}

async fn session_user(
    pool: &db::DbPool,
    headers: &HeaderMap,
) -> Result<db::sessions::DashboardSessionUser, ApiError> {
    let token = auth::extract_token(headers)
        .ok_or_else(|| ApiError::unauthorized("Authentication required"))?;
    db::sessions::get_session_user(pool, &token)
        .await
        .map_err(ApiError::internal_error)?
        .ok_or_else(|| ApiError::unauthorized("Authentication required"))
}

#[derive(Debug)]
pub struct OrganizationAccess {
    pub user: UserView,
    pub(crate) organization_id: String,
}

/// Restrict instance-wide compatibility routes to the bootstrap organization.
pub async fn require_role(
    pool: &db::DbPool,
    headers: &HeaderMap,
    min: MinRole,
) -> Result<UserView, ApiError> {
    Ok(require_default_organization(pool, headers, min).await?.user)
}

pub(crate) async fn require_default_organization(
    pool: &db::DbPool,
    headers: &HeaderMap,
    min: MinRole,
) -> Result<OrganizationAccess, ApiError> {
    let access = require_organization(pool, headers, min).await?;
    if access.organization_id != db::DEFAULT_ORGANIZATION_ID {
        return Err(ApiError::forbidden(
            "This operation requires the instance workspace",
        ));
    }
    Ok(access)
}

pub(crate) async fn require_organization(
    pool: &db::DbPool,
    headers: &HeaderMap,
    min: MinRole,
) -> Result<OrganizationAccess, ApiError> {
    let user = session_user(pool, headers).await?;
    if role_rank(&user.role) < min.rank() {
        return Err(ApiError::forbidden(
            "Insufficient permissions for this action",
        ));
    }
    Ok(access(user))
}

fn access(user: db::sessions::DashboardSessionUser) -> OrganizationAccess {
    OrganizationAccess {
        user: UserView {
            email: user.email,
            role: normalize_role(&user.role).to_string(),
            is_bootstrap: user.is_bootstrap,
        },
        organization_id: user.organization_id,
    }
}

pub async fn require_owner(state: &AppState, headers: &HeaderMap) -> Result<UserView, ApiError> {
    require_role(&state.pool, headers, MinRole::Owner).await
}

pub(crate) async fn require_instance_operator(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<UserView, ApiError> {
    let user = session_user(&state.pool, headers).await?;
    if !user.is_bootstrap {
        return Err(ApiError::forbidden("Instance operator access required"));
    }
    Ok(access(user).user)
}

pub async fn require_maintainer(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<UserView, ApiError> {
    require_role(&state.pool, headers, MinRole::Maintainer).await
}

/// Require a Viewer session and return the repo.
pub async fn require_repo_read(
    state: &AppState,
    headers: &HeaderMap,
    repo_id: i64,
) -> Result<(UserView, db::models::Repo), ApiError> {
    let access = require_organization(&state.pool, headers, MinRole::Viewer).await?;
    let repo = db::repos::get_organization_repo(&state.pool, &access.organization_id, repo_id)
        .await?
        .ok_or_else(|| ApiError::not_found(format!("Repo {repo_id} not found")))?;
    Ok((access.user, repo))
}

/// Resolve a review and its repo in one query after a single auth lookup.
pub async fn require_review_read(
    state: &AppState,
    headers: &HeaderMap,
    review_id: i64,
) -> Result<(OrganizationAccess, db::reviews::ReviewWithRepo), ApiError> {
    let access = require_organization(&state.pool, headers, MinRole::Viewer).await?;
    let review = db::reviews::get_review_with_repo(&state.pool, &access.organization_id, review_id)
        .await?
        .ok_or_else(|| ApiError::not_found(format!("Review {review_id} not found")))?;
    Ok((access, review))
}

/// Delegable tenant actions. Setup, credential management, and account
/// administration continue to use their dedicated role gates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub(crate) enum Capability {
    #[serde(rename = "repos:write")]
    RepositoryWrite,
    #[serde(rename = "reviews:write")]
    ReviewWrite,
}

#[derive(serde::Deserialize, serde::Serialize)]
pub(crate) struct ExplicitGrants {
    version: u8,
    additional: Vec<Capability>,
}

impl ExplicitGrants {
    pub(crate) fn new(additional: &[Capability]) -> Self {
        Self {
            version: 1,
            additional: [Capability::RepositoryWrite, Capability::ReviewWrite]
                .into_iter()
                .filter(|grant| additional.contains(grant))
                .collect(),
        }
    }
}

pub(crate) fn effective_grants(role: &str, stored: &str) -> Vec<Capability> {
    match role {
        "owner" | "admin" | "maintainer" => {
            vec![Capability::RepositoryWrite, Capability::ReviewWrite]
        }
        "viewer" => serde_json::from_str::<ExplicitGrants>(stored)
            .ok()
            .filter(|grants| grants.version == 1)
            .map_or_else(Vec::new, |grants| grants.additional),
        _ => Vec::new(),
    }
}

pub(crate) async fn require_capability(
    state: &AppState,
    headers: &HeaderMap,
    action: Capability,
) -> Result<OrganizationAccess, ApiError> {
    let user = session_user(&state.pool, headers).await?;
    if !effective_grants(&user.role, &user.capabilities).contains(&action) {
        return Err(ApiError::forbidden(
            "Insufficient permissions for this action",
        ));
    }
    Ok(access(user))
}

#[cfg(test)]
mod capability_tests {
    use super::{effective_grants, Capability};

    #[test]
    fn delegation_does_not_inherit_ambiguous_legacy_grants() {
        let grants = r#"{"version":1,"additional":["repos:write"]}"#;
        assert_eq!(
            effective_grants("viewer", grants),
            [Capability::RepositoryWrite]
        );
        assert!(effective_grants("viewer", r#"["*","repos:write"]"#).is_empty());
        assert!(effective_grants("viewer", r#"{"version":1,"additional":["*"]}"#).is_empty());
        assert!(effective_grants("unknown", grants).is_empty());
        assert!(effective_grants("maintainer", "[]").contains(&Capability::ReviewWrite));
    }
}
