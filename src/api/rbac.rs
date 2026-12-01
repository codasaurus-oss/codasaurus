//! Role-based access control for the dashboard API.
//!
//! Role hierarchy: owner > maintainer > viewer.

use std::borrow::Cow;

use axum::http::HeaderMap;
use serde::{Deserialize, Serialize};

use crate::db::{
    self,
    models::{Repo, UserView},
    reviews::ReviewWithRepo,
    sessions::DashboardSessionUser,
    DbPool,
};

use super::{auth, errors::ApiError, AppState};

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
            Self::Viewer => 1,
            Self::Maintainer => 2,
            Self::Owner => 3,
        }
    }
}

pub fn role_rank(role: &str) -> u8 {
    match role {
        "owner" | "admin" => 3,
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
        role if is_valid_role(role) => role,
        _ => "viewer",
    }
}

#[derive(Debug)]
pub struct OrganizationAccess {
    pub user: UserView,
    pub(crate) organization_id: String,
}

impl OrganizationAccess {
    fn from_session(user: DashboardSessionUser) -> Self {
        Self {
            user: UserView {
                email: user.email,
                role: normalize_role(&user.role).to_owned(),
                is_bootstrap: user.is_bootstrap,
            },
            organization_id: user.organization_id,
        }
    }
}

async fn session_user(
    pool: &DbPool,
    headers: &HeaderMap,
) -> Result<DashboardSessionUser, ApiError> {
    let token = auth::extract_token(headers)
        .ok_or_else(|| ApiError::unauthorized("Authentication required"))?;

    db::sessions::get_session_user(pool, &token)
        .await
        .map_err(ApiError::internal_error)?
        .ok_or_else(|| ApiError::unauthorized("Authentication required"))
}

/// Loads the authenticated user from the session cookie.
pub async fn current_user(pool: &DbPool, headers: &HeaderMap) -> Result<UserView, ApiError> {
    let user = session_user(pool, headers).await?;

    Ok(OrganizationAccess::from_session(user).user)
}

/// Restricts instance-wide compatibility routes to the bootstrap organization.
pub async fn require_role(
    pool: &DbPool,
    headers: &HeaderMap,
    min: MinRole,
) -> Result<UserView, ApiError> {
    Ok(require_default_organization(pool, headers, min).await?.user)
}

pub(crate) async fn require_default_organization(
    pool: &DbPool,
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
    pool: &DbPool,
    headers: &HeaderMap,
    min: MinRole,
) -> Result<OrganizationAccess, ApiError> {
    let user = session_user(pool, headers).await?;

    if role_rank(&user.role) < min.rank() {
        return Err(ApiError::forbidden(
            "Insufficient permissions for this action",
        ));
    }

    Ok(OrganizationAccess::from_session(user))
}

pub async fn require_owner(state: &AppState, headers: &HeaderMap) -> Result<UserView, ApiError> {
    require_role(&state.pool, headers, MinRole::Owner).await
}

pub async fn require_maintainer(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<UserView, ApiError> {
    require_role(&state.pool, headers, MinRole::Maintainer).await
}

pub(crate) async fn require_instance_operator(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<UserView, ApiError> {
    let user = session_user(&state.pool, headers).await?;

    if !user.is_bootstrap {
        return Err(ApiError::forbidden("Instance operator access required"));
    }

    Ok(OrganizationAccess::from_session(user).user)
}

/// Resolves a repository within the authenticated user's organization.
pub async fn require_repo_read(
    state: &AppState,
    headers: &HeaderMap,
    repo_id: i64,
) -> Result<(UserView, Repo), ApiError> {
    let access = require_organization(&state.pool, headers, MinRole::Viewer).await?;

    let repo = db::repos::get_organization_repo(&state.pool, &access.organization_id, repo_id)
        .await?
        .ok_or_else(|| ApiError::not_found(format!("Repo {repo_id} not found")))?;

    Ok((access.user, repo))
}

/// Resolves a review and its repository using a single scoped query.
pub async fn require_review_read(
    state: &AppState,
    headers: &HeaderMap,
    review_id: i64,
) -> Result<(OrganizationAccess, ReviewWithRepo), ApiError> {
    let access = require_organization(&state.pool, headers, MinRole::Viewer).await?;

    let review = db::reviews::get_review_with_repo(&state.pool, &access.organization_id, review_id)
        .await?
        .ok_or_else(|| ApiError::not_found(format!("Review {review_id} not found")))?;

    Ok((access, review))
}

/// Delegable tenant actions. Administrative operations retain dedicated role gates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) enum Capability {
    #[serde(rename = "repos:write")]
    RepositoryWrite,
    #[serde(rename = "reviews:write")]
    ReviewWrite,
}

const ALL_CAPABILITIES: [Capability; 2] = [Capability::RepositoryWrite, Capability::ReviewWrite];

const GRANTS_VERSION: u8 = 1;

#[derive(Deserialize, Serialize)]
pub(crate) struct ExplicitGrants {
    version: u8,
    additional: Vec<Capability>,
}

impl ExplicitGrants {
    pub(crate) fn new(additional: &[Capability]) -> Self {
        Self {
            version: GRANTS_VERSION,
            additional: ALL_CAPABILITIES
                .into_iter()
                .filter(|grant| additional.contains(grant))
                .collect(),
        }
    }
}

/// Borrows built-in grants and owns only explicitly deserialized grants.
fn grants_for_role(role: &str, stored: &str) -> Cow<'static, [Capability]> {
    match role {
        "owner" | "admin" | "maintainer" => Cow::Borrowed(&ALL_CAPABILITIES),
        "viewer" => match serde_json::from_str::<ExplicitGrants>(stored) {
            Ok(grants) if grants.version == GRANTS_VERSION => Cow::Owned(grants.additional),
            _ => Cow::Borrowed(&[]),
        },
        _ => Cow::Borrowed(&[]),
    }
}

pub(crate) fn effective_grants(role: &str, stored: &str) -> Vec<Capability> {
    grants_for_role(role, stored).into_owned()
}

pub(crate) async fn require_capability(
    state: &AppState,
    headers: &HeaderMap,
    action: Capability,
) -> Result<OrganizationAccess, ApiError> {
    let user = session_user(&state.pool, headers).await?;

    if !grants_for_role(&user.role, &user.capabilities).contains(&action) {
        return Err(ApiError::forbidden(
            "Insufficient permissions for this action",
        ));
    }

    Ok(OrganizationAccess::from_session(user))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn role_hierarchy_is_preserved() {
        assert_eq!(role_rank("owner"), MinRole::Owner.rank());
        assert_eq!(role_rank("admin"), MinRole::Owner.rank());
        assert_eq!(role_rank("maintainer"), MinRole::Maintainer.rank());
        assert_eq!(role_rank("viewer"), MinRole::Viewer.rank());
        assert_eq!(role_rank("unknown"), 0);

        assert!(MinRole::Owner.rank() > MinRole::Maintainer.rank());
        assert!(MinRole::Maintainer.rank() > MinRole::Viewer.rank());
    }

    #[test]
    fn role_validation_and_normalization_are_distinct() {
        for role in ["owner", "maintainer", "viewer"] {
            assert!(is_valid_role(role));
            assert_eq!(normalize_role(role), role);
        }

        assert!(!is_valid_role("admin"));
        assert_eq!(normalize_role("admin"), "owner");

        for role in ["", "unknown", "OWNER", "Viewer"] {
            assert!(!is_valid_role(role));
            assert_eq!(normalize_role(role), "viewer");
            assert_eq!(role_rank(role), 0);
        }
    }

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

    #[test]
    fn privileged_roles_receive_all_capabilities() {
        for role in ["owner", "admin", "maintainer"] {
            for stored in ["", "[]", "invalid json"] {
                assert_eq!(effective_grants(role, stored), ALL_CAPABILITIES);
            }
        }
    }

    #[test]
    fn viewer_grants_reject_invalid_or_unsupported_versions() {
        for stored in [
            "",
            "{}",
            "null",
            "invalid json",
            r#"{"version":0,"additional":["repos:write"]}"#,
            r#"{"version":2,"additional":["reviews:write"]}"#,
            r#"{"version":1,"additional":["repos:write","unknown"]}"#,
        ] {
            assert!(effective_grants("viewer", stored).is_empty(), "{stored}");
        }
    }

    #[test]
    fn explicit_grants_are_deduplicated_in_canonical_order() {
        let grants = ExplicitGrants::new(&[
            Capability::ReviewWrite,
            Capability::RepositoryWrite,
            Capability::ReviewWrite,
        ]);

        assert_eq!(grants.version, GRANTS_VERSION);
        assert_eq!(grants.additional, ALL_CAPABILITIES);
    }

    #[test]
    fn stored_grants_preserve_order_and_duplicates() {
        let stored = r#"{
            "version": 1,
            "additional": ["reviews:write", "repos:write", "reviews:write"]
        }"#;

        assert_eq!(
            effective_grants("viewer", stored),
            [
                Capability::ReviewWrite,
                Capability::RepositoryWrite,
                Capability::ReviewWrite,
            ]
        );
    }

    #[test]
    fn built_in_grants_do_not_require_allocation() {
        for role in ["owner", "admin", "maintainer"] {
            assert!(matches!(grants_for_role(role, ""), Cow::Borrowed(_)));
        }
    }
}
