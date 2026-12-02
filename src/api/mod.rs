//! REST API routes for the Codasaurus web dashboard.
//!
//! Public and protected endpoints are composed from their respective modules.
//! Use `build_router` to construct the API with authentication and rate limiting.

pub mod audit;
pub mod auth;
pub mod bootstrap;
pub mod errors;
pub mod github;
pub mod github_auth;
pub mod learning;
pub mod mcp;
pub mod mcp_oauth;
pub mod onboarding;
pub mod openapi;
mod organizations;
pub mod rate_limit;
pub mod rbac;
pub mod repos;
pub mod reviews;
pub mod settings;
pub mod setup;
pub mod stats;
mod triage;
pub mod users;
mod zitadel;

use axum::{middleware, routing::any, Router};

use crate::{db::DbPool, deployment::deployment, redis::StateStore};

use self::errors::ApiError;

/// Shared application state available to API handlers.
#[derive(Clone)]
pub struct AppState {
    pub pool: DbPool,
    pub redis: StateStore,
}

/// Resolves GitHub App credentials from deployment configuration.
pub(crate) fn github_app_credentials() -> Option<(String, String)> {
    let config = deployment();

    Some((config.github_app_id()?, config.github_private_key()?))
}

/// Public setup, authentication, and OpenAPI routes.
pub fn public_router() -> Router<AppState> {
    Router::new()
        .nest("/api/setup", setup::router())
        .nest("/api/auth", auth::router())
        .nest("/api/onboarding", onboarding::router())
        .merge(openapi::router())
}

/// Dashboard routes requiring authentication middleware.
pub fn protected_router() -> Router<AppState> {
    Router::new()
        .nest("/api/stats", stats::router())
        .nest("/api/repos", repos::router())
        .nest("/api/reviews", reviews::router())
        .nest("/api/triage", triage::router())
        .nest("/api/settings", settings::router())
        .nest("/api/learning", learning::router())
        .nest("/api/mcp", mcp::router())
        .nest("/api/mcp/oauth", mcp_oauth::router())
        .nest("/api/github", github::router())
        .nest("/api/audit", audit::router())
        .nest("/api/users", users::router())
        .nest("/api/organizations", organizations::router())
        .route("/api/{*rest}", any(api_not_found))
}

/// Combines API routes without attaching authentication or rate limiting.
///
/// Use [`build_router`] when serving API requests.
pub fn router() -> Router<AppState> {
    public_router().merge(protected_router())
}

/// Builds the API router with authentication and rate limiting on protected routes.
pub fn build_router(state: AppState) -> Router {
    let protected = protected_router()
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            auth::auth_middleware,
        ))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            rate_limit::api_rate_limit_middleware,
        ))
        .with_state(state.clone());

    public_router().with_state(state).merge(protected)
}

/// Keeps unmatched API requests within the protected middleware boundary.
async fn api_not_found() -> ApiError {
    ApiError::not_found("not_found")
}
