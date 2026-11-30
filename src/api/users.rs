//! Team members and invite-link management (owner-only).

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::routing::{delete, get, patch, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;

use crate::db;

use super::errors::ApiError;
use super::rbac::{self, is_valid_role};
use super::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/", get(list_users))
        .route("/me/password", post(change_my_password))
        .route("/invites", get(list_invites).post(create_invite))
        .route("/invites/{id}", delete(revoke_invite))
        .route("/{id}/transfer-bootstrap", post(transfer_bootstrap))
        .route("/{id}", patch(update_user).delete(remove_user))
}

fn public_base_url() -> String {
    std::env::var("PUBLIC_URL")
        .ok()
        .filter(|u| !u.trim().is_empty())
        .unwrap_or_else(|| "http://localhost:3000".into())
        .trim_end_matches('/')
        .to_string()
}

fn invite_url(raw_token: &str) -> String {
    format!("{}/#/invite/{}", public_base_url(), raw_token)
}

/// Public user fields; never the password hash.
/// Role is normalized (`admin` → `owner`) like `list_users` so every
/// endpoint agrees on legacy rows.
fn user_json(u: &db::User) -> serde_json::Value {
    json!({
        "id": u.id,
        "email": u.email,
        "role": rbac::normalize_role(&u.role),
        "is_bootstrap": u.is_bootstrap,
    })
}

async fn audit_user(pool: &db::DbPool, event: &str, actor: &str, id: i64) {
    db::audit::log_event(
        pool,
        db::DEFAULT_ORGANIZATION_ID,
        event,
        Some(actor),
        Some("user"),
        Some(id),
    )
    .await;
}

#[derive(Deserialize)]
pub struct CreateInviteBody {
    pub email: Option<String>,
    pub role: String,
    #[serde(default)]
    pub(crate) capabilities: Vec<rbac::Capability>,
}

#[derive(Deserialize)]
pub struct UpdateUserBody {
    pub role: String,
}

#[derive(Deserialize)]
pub struct ChangePasswordBody {
    pub current_password: String,
    pub new_password: String,
}

/// GET /api/users
#[utoipa::path(get, path = "/api/users", tag = "users", responses((status = 200, description = "OK"), (status = 401, description = "Authentication required")))]
pub(crate) async fn list_users(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiError> {
    let access = rbac::require_organization(&state.pool, &headers, rbac::MinRole::Viewer).await?;
    let users = db::organizations::list_members(&state.pool, &access.organization_id).await?;
    Ok(Json(json!({ "users": users })))
}

/// Owner role check shared by invite and role-change handlers.
fn require_valid_role(role: &str) -> Result<(), ApiError> {
    is_valid_role(role)
        .then_some(())
        .ok_or_else(|| ApiError::bad_request("role must be owner, maintainer, or viewer"))
}

#[utoipa::path(post, path = "/api/users/invites", tag = "users", responses((status = 200, description = "OK"), (status = 401, description = "Authentication required")))]
pub(crate) async fn create_invite(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<CreateInviteBody>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let access = rbac::require_organization(&state.pool, &headers, rbac::MinRole::Owner).await?;
    require_valid_role(&body.role)?;
    let email = body
        .email
        .as_ref()
        .map(|e| e.trim().to_lowercase())
        .filter(|e| !e.is_empty());
    let use_oidc = super::auth::invite_requires_oidc(&state.pool, &access.organization_id).await;
    if use_oidc && (!crate::oidc::OidcConfig::enabled(&state.pool).await || email.is_none()) {
        return Err(ApiError::bad_request(
            "An identity provider and an invite email are required",
        ));
    }
    if let Some(ref e) = email {
        if !e.contains('@') {
            return Err(ApiError::bad_request("Invalid email address"));
        }
        let member: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT FROM organization_memberships m JOIN users u ON u.id = m.user_id
             WHERE m.organization_id = $1::text::uuid AND lower(u.email) = $2)",
        )
        .bind(&access.organization_id)
        .bind(e)
        .fetch_one(state.pool.as_pg())
        .await?;
        if member {
            return Err(ApiError::bad_request(
                "A member with that email already exists",
            ));
        }
    }

    let grants = serde_json::to_string(&rbac::ExplicitGrants::new(&body.capabilities))
        .map_err(ApiError::internal_error)?;
    let (invite, raw) = db::invites::create_invite(
        &state.pool,
        &access.organization_id,
        email.as_deref(),
        &body.role,
        &access.user.email,
        7,
        &grants,
    )
    .await
    .map_err(ApiError::internal_error)?;

    db::audit::log_organization_event(
        &state.pool,
        &access.organization_id,
        "user.invite",
        &access.user.email,
        "invite",
        Some(invite.id),
    )
    .await;

    Ok(Json(json!({
        "id": invite.id,
        "email": invite.email,
        "role": invite.role,
        "expires_at": invite.expires_at,
        "url": invite_url(&raw),
        "token": raw,
    })))
}

/// GET /api/users/invites
#[utoipa::path(get, path = "/api/users/invites", tag = "users", responses((status = 200, description = "OK"), (status = 401, description = "Authentication required")))]
pub(crate) async fn list_invites(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiError> {
    let access = rbac::require_organization(&state.pool, &headers, rbac::MinRole::Owner).await?;
    let invites = db::invites::list_pending(&state.pool, &access.organization_id).await?;
    let items: Vec<serde_json::Value> = invites
        .into_iter()
        .map(|i| {
            json!({
                "id": i.id,
                "email": i.email,
                "role": i.role,
                "created_by": i.created_by,
                "expires_at": i.expires_at,
                "created_at": i.created_at,
            })
        })
        .collect();
    Ok(Json(json!({ "invites": items })))
}

/// DELETE /api/users/invites/:id
#[utoipa::path(delete, path = "/api/users/invites/{id}", tag = "users", params(("id" = i64, Path, description = "Resource id")), responses((status = 200, description = "OK"), (status = 401, description = "Authentication required")))]
pub(crate) async fn revoke_invite(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let access = rbac::require_organization(&state.pool, &headers, rbac::MinRole::Owner).await?;
    let ok = db::invites::revoke(&state.pool, &access.organization_id, id).await?;
    if !ok {
        return Err(ApiError::not_found("Invite not found"));
    }
    db::audit::log_organization_event(
        &state.pool,
        &access.organization_id,
        "user.invite_revoke",
        &access.user.email,
        "invite",
        Some(id),
    )
    .await;
    Ok(Json(json!({ "status": "ok" })))
}

/// PATCH /api/users/:id
#[utoipa::path(patch, path = "/api/users/{id}", tag = "users", params(("id" = i64, Path, description = "Resource id")), responses((status = 200, description = "OK"), (status = 401, description = "Authentication required")))]
pub(crate) async fn update_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(body): Json<UpdateUserBody>,
) -> Result<Json<serde_json::Value>, ApiError> {
    change_member(&state, &headers, id, Some(&body.role)).await
}

/// DELETE /api/users/:id
#[utoipa::path(delete, path = "/api/users/{id}", tag = "users", params(("id" = i64, Path, description = "Resource id")), responses((status = 200, description = "OK"), (status = 401, description = "Authentication required")))]
pub(crate) async fn remove_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<serde_json::Value>, ApiError> {
    change_member(&state, &headers, id, None).await
}

async fn change_member(
    state: &AppState,
    headers: &HeaderMap,
    id: i64,
    role: Option<&str>,
) -> Result<Json<serde_json::Value>, ApiError> {
    use db::organizations::MemberChange;
    let access = rbac::require_organization(&state.pool, headers, rbac::MinRole::Owner).await?;
    if let Some(role) = role {
        require_valid_role(role)?;
    }
    match db::organizations::change_member(
        &state.pool,
        &access.organization_id,
        &access.user.email,
        id,
        role,
    )
    .await?
    {
        MemberChange::Updated(user) => Ok(Json(json!(user))),
        MemberChange::Removed => Ok(Json(json!({ "status": "ok" }))),
        MemberChange::Missing => Err(ApiError::not_found("User not found")),
        MemberChange::LastOwner => Err(ApiError::bad_request(
            "This organization requires at least one owner",
        )),
        MemberChange::InstanceOperator => Err(ApiError::bad_request(
            "Transfer instance operator access before changing this membership",
        )),
        MemberChange::Unauthorized => {
            Err(ApiError::forbidden("Organization owner access required"))
        }
    }
}

/// POST /api/users/:id/transfer-bootstrap — hand the instance superuser flag to another owner.
#[utoipa::path(post, path = "/api/users/{id}/transfer-bootstrap", tag = "users", params(("id" = i64, Path, description = "Resource id")), responses((status = 200, description = "OK"), (status = 401, description = "Authentication required")))]
pub(crate) async fn transfer_bootstrap(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let actor = rbac::require_instance_operator(&state, &headers).await?;
    let target = db::users::get_user_by_id(&state.pool, id)
        .await?
        .ok_or_else(|| ApiError::not_found("User not found"))?;
    if target.email == actor.email {
        return Err(ApiError::bad_request("Already the bootstrap owner"));
    }
    if rbac::normalize_role(&target.role) != "owner" {
        return Err(ApiError::bad_request(
            "Bootstrap can only transfer to another owner",
        ));
    }
    let updated = db::users::transfer_bootstrap(&state.pool, &actor.email, id)
        .await?
        .ok_or_else(|| ApiError::forbidden("Operator or recipient changed during transfer"))?;
    audit_user(&state.pool, "user.bootstrap_transfer", &actor.email, id).await;
    Ok(Json(user_json(&updated)))
}

/// POST /api/users/me/password
#[utoipa::path(post, path = "/api/users/me/password", tag = "users", responses((status = 200, description = "OK"), (status = 401, description = "Authentication required")))]
pub(crate) async fn change_my_password(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<ChangePasswordBody>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if super::auth::provider_managed(&state.pool).await {
        return Err(ApiError::gone(
            "Change your password through the configured identity provider",
        ));
    }
    let actor = rbac::current_user(&state.pool, &headers).await?;
    if let Err(msg) = db::users::validate_password_policy(&body.new_password, &actor.email) {
        return Err(ApiError::bad_request(msg));
    }
    // `verify_password` already loads the user; only re-read on failure to
    // tell OIDC accounts ("no local password") apart from a wrong password.
    if db::users::verify_password(&state.pool, &actor.email, &body.current_password)
        .await?
        .is_none()
    {
        let oidc_only = db::users::get_user_by_email(&state.pool, &actor.email)
            .await?
            .is_some_and(|u| u.password_hash.is_empty());
        if oidc_only {
            return Err(ApiError::bad_request(
                "OIDC accounts cannot set a local password here",
            ));
        }
        return Err(ApiError::unauthorized("Current password is incorrect"));
    }
    if !db::users::set_password(&state.pool, &actor.email, &body.new_password).await? {
        return Err(ApiError::not_found("User not found"));
    }
    Ok(Json(json!({ "status": "ok" })))
}
