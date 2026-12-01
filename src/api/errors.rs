use std::fmt::Display;

use axum::{
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde_json::json;

/// API errors returned by endpoint handlers.
#[derive(Debug)]
pub enum ApiError {
    NotFound(String),
    Gone(String),
    BadRequest(String),
    Internal(String),
    Unauthorized(String),
    Forbidden(String),
    /// Error message and Retry-After seconds; zero omits the header.
    TooManyRequests(String, u64),
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, message, retry_after) = match self {
            Self::NotFound(msg) => (StatusCode::NOT_FOUND, msg, 0),
            Self::Gone(msg) => (StatusCode::GONE, msg, 0),
            Self::BadRequest(msg) => (StatusCode::BAD_REQUEST, msg, 0),
            Self::Internal(msg) => (StatusCode::INTERNAL_SERVER_ERROR, msg, 0),
            Self::Unauthorized(msg) => (StatusCode::UNAUTHORIZED, msg, 0),
            Self::Forbidden(msg) => (StatusCode::FORBIDDEN, msg, 0),
            Self::TooManyRequests(msg, secs) => (StatusCode::TOO_MANY_REQUESTS, msg, secs),
        };

        let mut response = (status, Json(json!({ "error": message }))).into_response();

        if retry_after > 0 {
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from(retry_after));
        }

        response
    }
}

impl From<sqlx::Error> for ApiError {
    fn from(err: sqlx::Error) -> Self {
        Self::internal_error(err)
    }
}

impl ApiError {
    /// Logs the underlying error and returns a generic public message.
    pub fn internal_error(err: impl Display) -> Self {
        tracing::error!(error = %err, "internal API error");
        Self::Internal("Internal server error".into())
    }

    /// Logs the underlying error and returns a fixed public message.
    pub fn upstream(public: &'static str, err: impl Display) -> Self {
        tracing::error!(error = %err, "upstream or database operation failed");
        Self::BadRequest(public.into())
    }

    pub fn not_found(msg: impl Into<String>) -> Self {
        Self::NotFound(msg.into())
    }

    pub fn gone(msg: impl Into<String>) -> Self {
        Self::Gone(msg.into())
    }

    pub fn bad_request(msg: impl Into<String>) -> Self {
        Self::BadRequest(msg.into())
    }

    pub fn internal(msg: impl Into<String>) -> Self {
        Self::Internal(msg.into())
    }

    pub fn unauthorized(msg: impl Into<String>) -> Self {
        Self::Unauthorized(msg.into())
    }

    pub fn forbidden(msg: impl Into<String>) -> Self {
        Self::Forbidden(msg.into())
    }

    pub fn too_many_requests_after(msg: impl Into<String>, retry_after_secs: u64) -> Self {
        Self::TooManyRequests(msg.into(), retry_after_secs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn upstream_error_never_echoes_internal_detail() {
        let response = ApiError::upstream(
            "Could not reach Jira",
            "SENTINEL_DO_NOT_LEAK github_pat_abc",
        )
        .into_response();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);

        let body = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        let body = String::from_utf8_lossy(&body);

        assert_eq!(body, r#"{"error":"Could not reach Jira"}"#);
        assert!(!body.contains("SENTINEL_DO_NOT_LEAK"));
    }

    #[test]
    fn rate_limit_error_includes_retry_after() {
        let response = ApiError::too_many_requests_after("Too many requests", 60).into_response();

        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(response.headers()[header::RETRY_AFTER], "60");
    }

    #[test]
    fn rate_limit_error_omits_zero_retry_after() {
        let response = ApiError::too_many_requests_after("Too many requests", 0).into_response();

        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        assert!(!response.headers().contains_key(header::RETRY_AFTER));
    }

    #[tokio::test]
    async fn internal_error_never_echoes_internal_detail() {
        let response = ApiError::internal_error("SENTINEL_DO_NOT_LEAK").into_response();

        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);

        let body = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();

        assert_eq!(
            String::from_utf8_lossy(&body),
            r#"{"error":"Internal server error"}"#
        );
    }
}
