//! Redis-backed rate limits for authentication, dashboard APIs, and webhooks.
//!
//! Expiring counters share rate-limit budgets across application replicas
//! and persist across application restarts.

use std::{
    net::{IpAddr, SocketAddr},
    sync::LazyLock,
    time::Duration,
};

use axum::{
    extract::{ConnectInfo, Request, State},
    http::HeaderMap,
    middleware::Next,
    response::Response,
};
use ipnet::IpNet;
use sha2::{Digest, Sha256};

use crate::{db, redis::StateStore};

use super::{auth, errors::ApiError, AppState};

const RATE_LIMIT_WINDOW: Duration = Duration::from_secs(60);

static TRUSTED_PROXIES: LazyLock<Vec<IpNet>> = LazyLock::new(|| {
    let raw = std::env::var("CODASAURUS_TRUSTED_PROXIES")
        .unwrap_or_else(|_| "127.0.0.0/8,::1/128".into());

    raw.split(',')
        .filter_map(|entry| entry.trim().parse::<IpNet>().ok())
        .collect()
});

fn env_u32(key: &str, default: u32) -> u32 {
    std::env::var(key)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}

/// Requests per minute per authenticated session or client IP.
fn api_rate_limit_per_min() -> u32 {
    env_u32("CODASAURUS_API_RATE_LIMIT_PER_MIN", 100)
}

/// Higher limit accommodates bursts of GitHub webhook deliveries.
fn webhook_rate_limit_per_min() -> u32 {
    env_u32("CODASAURUS_WEBHOOK_RATE_LIMIT_PER_MIN", 300)
}

/// Peers permitted to supply client addresses through forwarding headers.
pub fn trusted_proxies() -> &'static [IpNet] {
    &TRUSTED_PROXIES
}

/// Resolves the client address using forwarding headers from trusted peers only.
pub fn client_ip(peer: IpAddr, headers: &HeaderMap, trusted: &[IpNet]) -> String {
    let is_trusted = |ip: &IpAddr| trusted.iter().any(|net| net.contains(ip));

    if !is_trusted(&peer) {
        return peer.to_string();
    }

    if let Some(forwarded) = headers
        .get("x-forwarded-for")
        .and_then(|value| value.to_str().ok())
    {
        for hop in forwarded.rsplit(',').map(str::trim) {
            if hop.parse::<IpAddr>().is_ok_and(|ip| !is_trusted(&ip)) {
                return hop.to_owned();
            }
        }
    }

    headers
        .get("x-real-ip")
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| peer.to_string())
}

/// Checks a Redis-backed fixed-window counter, returning the retry delay
/// when the limit is exceeded or Redis is unavailable.
pub async fn check(
    store: &StateStore,
    key: &str,
    limit: u32,
    window: Duration,
) -> Result<(), Duration> {
    match store.incr_expires(key, window).await {
        Ok(count) if count <= u64::from(limit) => Ok(()),
        Ok(_) => Err(window),
        Err(error) => {
            tracing::error!(
                error = %error,
                "redis rate limit check failed; failing closed"
            );
            Err(window)
        }
    }
}

fn too_many(retry_after: Duration, message: &str) -> ApiError {
    ApiError::too_many_requests_after(message, retry_after.as_secs().max(1))
}

/// Hashes session tokens so raw credentials never appear in Redis keys.
fn session_rate_key(token: &str) -> String {
    let digest = Sha256::digest(token.as_bytes());
    format!("rl:s:{digest:x}")
}

/// Applies a shared rate-limit budget per valid session, falling back to
/// the client IP for missing or invalid sessions.
pub async fn api_rate_limit_middleware(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    req: Request,
    next: Next,
) -> Result<Response, ApiError> {
    // Invalid cookies must not allow clients to rotate rate-limit keys.
    let key = match auth::extract_token(req.headers()) {
        Some(token)
            if db::sessions::get_session(&state.pool, &token)
                .await
                .ok()
                .flatten()
                .is_some() =>
        {
            session_rate_key(&token)
        }
        _ => format!(
            "rl:ip:{}",
            client_ip(peer.ip(), req.headers(), trusted_proxies())
        ),
    };

    check(
        &state.redis,
        &key,
        api_rate_limit_per_min(),
        RATE_LIMIT_WINDOW,
    )
    .await
    .map_err(|retry_after| too_many(retry_after, "Too many requests. Please slow down."))?;

    Ok(next.run(req).await)
}

/// Applies a per-IP rate limit to webhook deliveries.
pub async fn check_webhook_rate_limit(
    store: &StateStore,
    peer: IpAddr,
    headers: &HeaderMap,
) -> Result<(), ApiError> {
    let key = format!("rl:hook:{}", client_ip(peer, headers, trusted_proxies()));

    check(store, &key, webhook_rate_limit_per_min(), RATE_LIMIT_WINDOW)
        .await
        .map_err(|retry_after| too_many(retry_after, "Too many webhook deliveries."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_ip_ignores_forwarded_header_from_untrusted_peer() {
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-for", "10.0.0.5".parse().unwrap());

        let peer = "203.0.113.9".parse().unwrap();

        assert_eq!(client_ip(peer, &headers, &[]), "203.0.113.9");
    }

    #[test]
    fn client_ip_ignores_real_ip_header_from_untrusted_peer() {
        let mut headers = HeaderMap::new();
        headers.insert("x-real-ip", "10.0.0.5".parse().unwrap());

        let peer = "203.0.113.9".parse().unwrap();
        let trusted = ["127.0.0.0/8".parse().unwrap()];

        assert_eq!(client_ip(peer, &headers, &trusted), "203.0.113.9");
    }

    #[test]
    fn client_ip_trusts_forwarded_header_from_allowlisted_peer() {
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-for", "10.0.0.5".parse().unwrap());

        let peer = "127.0.0.1".parse().unwrap();
        let trusted = ["127.0.0.0/8".parse().unwrap()];

        assert_eq!(client_ip(peer, &headers, &trusted), "10.0.0.5");
    }

    #[test]
    fn client_ip_uses_rightmost_untrusted_hop() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-forwarded-for",
            "10.0.0.5, 127.0.0.2, 203.0.113.9".parse().unwrap(),
        );

        let peer = "127.0.0.1".parse().unwrap();
        let trusted = ["127.0.0.0/8".parse().unwrap()];

        assert_eq!(client_ip(peer, &headers, &trusted), "203.0.113.9");
    }

    #[test]
    fn client_ip_skips_invalid_forwarded_hops() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-forwarded-for",
            "10.0.0.5, invalid, 127.0.0.2".parse().unwrap(),
        );

        let peer = "127.0.0.1".parse().unwrap();
        let trusted = ["127.0.0.0/8".parse().unwrap()];

        assert_eq!(client_ip(peer, &headers, &trusted), "10.0.0.5");
    }

    #[test]
    fn client_ip_falls_back_to_peer_when_all_xff_hops_trusted() {
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-for", "127.0.0.2, 127.0.0.3".parse().unwrap());

        let peer = "127.0.0.1".parse().unwrap();
        let trusted = ["127.0.0.0/8".parse().unwrap()];

        assert_eq!(client_ip(peer, &headers, &trusted), "127.0.0.1");
    }

    #[test]
    fn client_ip_falls_back_to_real_ip_from_trusted_peer() {
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-for", "127.0.0.2".parse().unwrap());
        headers.insert("x-real-ip", "203.0.113.9".parse().unwrap());

        let peer = "127.0.0.1".parse().unwrap();
        let trusted = ["127.0.0.0/8".parse().unwrap()];

        assert_eq!(client_ip(peer, &headers, &trusted), "203.0.113.9");
    }

    #[test]
    fn session_rate_key_hash_contains_no_raw_token() {
        let token = "SESSION_TOKEN_SENTINEL_9f3a2b";
        let key = session_rate_key(token);

        assert!(!key.contains(token), "key leaked raw token: {key}");
        assert_ne!(
            key,
            session_rate_key("DIFFERENT_TOKEN_SENTINEL"),
            "different tokens must map to different keys"
        );
    }

    #[test]
    fn session_rate_key_preserves_existing_format() {
        let token = "test-session-token";
        let expected = format!("rl:s:{}", hex::encode(Sha256::digest(token.as_bytes())));

        assert_eq!(session_rate_key(token), expected);
    }
}
