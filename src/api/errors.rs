use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

/// API error types for all endpoint handlers.
#[derive(Debug)]
pub enum ApiError {
    NotFound(String),
    Gone(String),
    BadRequest(String),
    Internal(String),
    Unauthorized(String),
    Forbidden(String),
    /// message, `Retry-After` seconds (0 = omit the header)
    TooManyRequests(String, u64),
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, message, retry_after) = match &self {
            ApiError::NotFound(msg) => (StatusCode::NOT_FOUND, msg, 0),
            ApiError::Gone(msg) => (StatusCode::GONE, msg, 0),
            ApiError::BadRequest(msg) => (StatusCode::BAD_REQUEST, msg, 0),
            ApiError::Internal(msg) => (StatusCode::INTERNAL_SERVER_ERROR, msg, 0),
            ApiError::Unauthorized(msg) => (StatusCode::UNAUTHORIZED, msg, 0),
            ApiError::Forbidden(msg) => (StatusCode::FORBIDDEN, msg, 0),
            ApiError::TooManyRequests(msg, secs) => (StatusCode::TOO_MANY_REQUESTS, msg, *secs),
        };
        let body = (status, Json(json!({ "error": message }))).into_response();
        if retry_after > 0 {
            let mut body = body;
            body.headers_mut().insert(
                axum::http::header::RETRY_AFTER,
                axum::http::HeaderValue::from_str(&retry_after.to_string())
                    .unwrap_or_else(|_| axum::http::HeaderValue::from_static("60")),
            );
            body
        } else {
            body
        }
    }
}

impl From<sqlx::Error> for ApiError {
    fn from(err: sqlx::Error) -> Self {
        Self::internal_error(err)
    }
}

impl ApiError {
    /// Log the real cause and return a generic response body.
    pub fn internal_error(err: impl std::fmt::Display) -> Self {
        tracing::error!(error = %err, "internal API error");
        ApiError::Internal("Internal server error".into())
    }

    /// Log the real cause server-side and return a fixed, safe public message.
    pub fn upstream(public: &'static str, err: impl std::fmt::Display) -> Self {
        tracing::error!(error = %err, "upstream or database operation failed");
        ApiError::BadRequest(public.into())
    }

    pub fn not_found(msg: impl Into<String>) -> Self {
        ApiError::NotFound(msg.into())
    }

    pub fn gone(msg: impl Into<String>) -> Self {
        ApiError::Gone(msg.into())
    }

    pub fn bad_request(msg: impl Into<String>) -> Self {
        ApiError::BadRequest(msg.into())
    }

    pub fn internal(msg: impl Into<String>) -> Self {
        ApiError::Internal(msg.into())
    }

    pub fn unauthorized(msg: impl Into<String>) -> Self {
        ApiError::Unauthorized(msg.into())
    }

    pub fn forbidden(msg: impl Into<String>) -> Self {
        ApiError::Forbidden(msg.into())
    }

    pub fn too_many_requests_after(msg: impl Into<String>, retry_after_secs: u64) -> Self {
        ApiError::TooManyRequests(msg.into(), retry_after_secs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn upstream_error_never_echoes_internal_detail() {
        let resp = ApiError::upstream(
            "Could not reach Jira",
            "SENTINEL_DO_NOT_LEAK github_pat_abc",
        )
        .into_response();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        let body = axum::body::to_bytes(resp.into_body(), 1 << 20)
            .await
            .unwrap();
        let body = String::from_utf8_lossy(&body);
        assert_eq!(body, r#"{"error":"Could not reach Jira"}"#);
        assert!(!body.contains("SENTINEL_DO_NOT_LEAK"));
    }
}
