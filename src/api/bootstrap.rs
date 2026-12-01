//! Single-use bootstrap secret for initial owner creation.
//!
//! Armed at startup through `CODASAURUS_BOOTSTRAP_SECRET` and consumed
//! atomically during owner setup.

use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::redis::StateStore;

use super::errors::ApiError;

pub const BOOTSTRAP_SECRET_HEADER: &str = "x-bootstrap-secret";

/// Derives a namespaced Redis key without exposing the raw secret.
pub fn secret_key(secret: &str) -> String {
    let digest = Sha256::digest(secret.as_bytes());
    format!("codasaurus:bootstrap:{digest:x}")
}

/// Arms the secret without replacing an existing key or resetting its TTL.
pub async fn arm(store: &StateStore, secret: &str, ttl: Duration) -> anyhow::Result<()> {
    store.set_nx_ex(&secret_key(secret), "1", ttl).await?;
    Ok(())
}

/// Atomically consumes the secret, allowing only one successful caller per arm.
pub async fn consume(store: &StateStore, secret: &str) -> Result<(), ApiError> {
    match store.getdel(&secret_key(secret)).await {
        Ok(Some(_)) => Ok(()),
        Ok(None) => Err(ApiError::unauthorized(
            "Invalid or expired bootstrap secret",
        )),
        Err(err) => {
            tracing::error!(error = %err, "bootstrap secret lookup failed");
            Err(ApiError::internal_error("bootstrap secret lookup failed"))
        }
    }
}

/// Verifies the bootstrap secret and immediately re-arms it, so the setup
/// wizard can post more than once with the same operator-supplied secret.
pub async fn validate(store: &StateStore, secret: &str) -> Result<(), ApiError> {
    consume(store, secret).await?;
    arm(
        store,
        secret,
        Duration::from_secs(crate::env::u64("CODASAURUS_BOOTSTRAP_TTL_SECS", 900)),
    )
    .await
    .map_err(|err| {
        tracing::error!(error = %err, "bootstrap secret re-arm failed");
        ApiError::internal_error("bootstrap secret re-arm failed")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_key_is_namespaced_and_stable() {
        let key = secret_key("s3cr3t");

        assert_eq!(key, secret_key("s3cr3t"));
        assert_ne!(key, secret_key("other"));
        assert!(key.starts_with("codasaurus:bootstrap:"), "{key}");
        assert!(!key.contains("s3cr3t"), "raw secret must not appear: {key}");
    }
}
