//! Tenant-scoped BYOK credentials: one organization's key must never resolve
//! for another, and stored values must never be readable as plaintext.
//!
//! Run with `CODASAURUS_TEST_DATABASE_URL` pointing at a disposable database.

mod common;

use std::sync::LazyLock;

use base64::Engine as _;

use codasaurus::db;
use codasaurus::db::organization_secrets::{delete_secret, get_secret, list_keys, set_secret};
use codasaurus::llm::LlmConfig;

static TEST_SERIAL: LazyLock<tokio::sync::Mutex<()>> =
    LazyLock::new(|| tokio::sync::Mutex::new(()));

const ENV_KEYS: &[&str] = &[
    "CODASAURUS_SECRET_KEY",
    "CODASAURUS_API_KEY",
    "CODASAURUS_MODEL",
    "CODASAURUS_BASE_URL",
];

/// Restores every environment variable the test writes, on drop.
struct EnvGuard(Vec<(&'static str, Option<String>)>);

impl EnvGuard {
    fn capture(keys: &[&'static str]) -> Self {
        Self(
            keys.iter()
                .map(|key| (*key, std::env::var(key).ok()))
                .collect(),
        )
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (key, value) in &self.0 {
            match value {
                Some(value) => std::env::set_var(key, value),
                None => std::env::remove_var(key),
            }
        }
    }
}

async fn seed_org(pool: &db::DbPool) -> String {
    let slug = format!("org-cred-{}", uuid::Uuid::new_v4().simple());
    sqlx::query_scalar("INSERT INTO organizations (slug, name) VALUES ($1, $1) RETURNING id::text")
        .bind(&slug)
        .fetch_one(pool.as_pg())
        .await
        .expect("create organization")
}

async fn cleanup_org(pool: &db::DbPool, organization_id: &str) {
    let _ = sqlx::query("DELETE FROM organizations WHERE id = $1::text::uuid")
        .bind(organization_id)
        .execute(pool.as_pg())
        .await;
}

async fn scenario(pool: db::DbPool, org_a: String, org_b: String) {
    set_secret(&pool, &org_a, "llm_api_key", "sk-A")
        .await
        .unwrap();
    set_secret(&pool, &org_a, "llm_model", "org-a-model")
        .await
        .unwrap();

    // (a) one organization's key never resolves for another.
    assert_eq!(
        get_secret(&pool, &org_a, "llm_api_key")
            .await
            .unwrap()
            .as_deref(),
        Some("sk-A")
    );
    assert_eq!(
        get_secret(&pool, &org_b, "llm_api_key").await.unwrap(),
        None
    );

    // (b) the organization's own key beats the deployment environment.
    std::env::set_var("CODASAURUS_API_KEY", "sk-env");
    let a = LlmConfig::from_db_or_env_for_org(&pool, &org_a)
        .await
        .expect("org A config");
    assert_eq!(a.api_key, "sk-A");
    assert_eq!(a.model, "org-a-model");
    let b = LlmConfig::from_db_or_env_for_org(&pool, &org_b)
        .await
        .expect("org B config");
    assert_eq!(b.api_key, "sk-env");
    assert_eq!(b.model, "env-model");

    // A present but undecryptable row must fail closed, not fall back to the
    // shared deployment key.
    sqlx::query(
        "INSERT INTO organization_secrets (organization_id, key, value_enc)
         VALUES ($1::text::uuid, 'llm_api_key', 'not-base64')
         ON CONFLICT (organization_id, key) DO UPDATE SET value_enc = excluded.value_enc",
    )
    .bind(&org_a)
    .execute(pool.as_pg())
    .await
    .expect("insert corrupt secret");
    assert!(
        LlmConfig::from_db_or_env_for_org(&pool, &org_a)
            .await
            .is_none(),
        "a corrupt organization secret must not fall back to the deployment key"
    );

    // (c) encrypt/decrypt round-trip; the stored value is ciphertext.
    let plaintext = "sk-line1\nlïne-✓-two";
    set_secret(&pool, &org_a, "probe_key", plaintext)
        .await
        .unwrap();
    assert_eq!(
        get_secret(&pool, &org_a, "probe_key")
            .await
            .unwrap()
            .as_deref(),
        Some(plaintext)
    );
    let stored: String = sqlx::query_scalar(
        "SELECT value_enc FROM organization_secrets
         WHERE organization_id = $1::text::uuid AND key = $2",
    )
    .bind(&org_a)
    .bind("probe_key")
    .fetch_one(pool.as_pg())
    .await
    .expect("raw ciphertext");
    assert_ne!(stored, plaintext);
    assert!(!stored.contains("sk-line1"));

    // (d) list_keys returns names only, never values or ciphertext.
    let keys = list_keys(&pool, &org_a).await.unwrap();
    for expected in ["llm_api_key", "llm_model", "probe_key"] {
        assert!(keys.iter().any(|key| key == expected), "missing {expected}");
    }
    let plaintexts = [plaintext, stored.as_str()];
    assert!(
        !keys.iter().any(|key| plaintexts.contains(&key.as_str())),
        "list_keys leaked a value"
    );
    assert!(list_keys(&pool, &org_b).await.unwrap().is_empty());

    delete_secret(&pool, &org_a, "probe_key").await.unwrap();
    assert_eq!(get_secret(&pool, &org_a, "probe_key").await.unwrap(), None);
}

#[tokio::test]
async fn org_scoped_credentials_are_isolated() {
    let _guard = TEST_SERIAL.lock().await;
    let _env = EnvGuard::capture(ENV_KEYS);

    std::env::set_var(
        "CODASAURUS_SECRET_KEY",
        base64::engine::general_purpose::STANDARD.encode([7u8; 32]),
    );
    std::env::set_var("CODASAURUS_MODEL", "env-model");
    std::env::set_var("CODASAURUS_BASE_URL", "http://litellm:4000/v1");
    std::env::remove_var("CODASAURUS_API_KEY");

    let pool = db::create_pool(&common::database_url())
        .await
        .expect("create postgres test pool");
    let org_a = seed_org(&pool).await;
    let org_b = seed_org(&pool).await;

    // Spawn so a failed assertion still reaches the cleanup below.
    let outcome = tokio::spawn(scenario(pool.clone(), org_a.clone(), org_b.clone())).await;

    cleanup_org(&pool, &org_a).await;
    cleanup_org(&pool, &org_b).await;
    pool.close().await;

    if let Err(panic) = outcome {
        std::panic::resume_unwind(panic.into_panic());
    }
}
