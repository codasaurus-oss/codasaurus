//! Tenant-scoped BYOK secrets, encrypted at rest with AES-256-GCM.
//!
//! One row per `(organization_id, key)`; nothing here is readable without the
//! process key, and no function logs a value or its decoded bytes.

use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt;
use std::sync::LazyLock;

use aes_gcm::aead::{Aead, AeadCore, KeyInit, OsRng};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine as _;

use crate::db::{db_execute, db_scalar_optional, DbPool};

const KEY_LEN: usize = 32;
const NONCE_LEN: usize = 12;
const KEY_FILE: &str = "secret.key";

/// Loaded once per process: `CODASAURUS_SECRET_KEY` or the data-dir key file.
static KEY: LazyLock<anyhow::Result<[u8; KEY_LEN]>> = LazyLock::new(load_key);

fn decode_key(encoded: &str) -> Option<[u8; KEY_LEN]> {
    base64::engine::general_purpose::STANDARD
        .decode(encoded.trim())
        .ok()?
        .try_into()
        .ok()
}

fn invalid_key(source: &str) -> anyhow::Error {
    anyhow::anyhow!("{source} must be base64 of exactly {KEY_LEN} bytes")
}

fn load_key() -> anyhow::Result<[u8; KEY_LEN]> {
    if let Some(encoded) = crate::deployment::deployment().secret_key() {
        return decode_key(&encoded).ok_or_else(|| invalid_key("CODASAURUS_SECRET_KEY"));
    }

    let path = crate::storage::data_dir().join(KEY_FILE);
    if path.exists() {
        let encoded = std::fs::read_to_string(&path)?;
        return decode_key(&encoded).ok_or_else(|| invalid_key("the secret key file"));
    }

    let mut bytes = [0u8; KEY_LEN];
    bytes.copy_from_slice(&Aes256Gcm::generate_key(OsRng));
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    // create_new: a replica that loses the race reuses the file it lost to.
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
    {
        Ok(mut file) => {
            let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
            file.write_all(encoded.as_bytes())?;
            Ok(bytes)
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            let encoded = std::fs::read_to_string(&path)?;
            decode_key(&encoded).ok_or_else(|| invalid_key("the secret key file"))
        }
        Err(error) => Err(error.into()),
    }
}

fn key_bytes() -> anyhow::Result<&'static [u8; KEY_LEN]> {
    KEY.as_ref().map_err(|error| anyhow::anyhow!("{error}"))
}

fn cipher(key: &[u8; KEY_LEN]) -> anyhow::Result<Aes256Gcm> {
    Aes256Gcm::new_from_slice(key).map_err(|error| anyhow::anyhow!("invalid key: {error}"))
}

/// `base64(nonce || ciphertext || tag)`, no AAD.
fn encrypt(key: &[u8; KEY_LEN], plaintext: &str) -> anyhow::Result<String> {
    let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
    let ciphertext = cipher(key)?
        .encrypt(&nonce, plaintext.as_bytes())
        .map_err(|error| anyhow::anyhow!("encrypt failed: {error}"))?;
    let mut sealed = Vec::with_capacity(NONCE_LEN + ciphertext.len());
    sealed.extend_from_slice(&nonce);
    sealed.extend_from_slice(&ciphertext);
    Ok(base64::engine::general_purpose::STANDARD.encode(sealed))
}

fn decrypt(key: &[u8; KEY_LEN], encoded: &str) -> anyhow::Result<String> {
    let sealed = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|_| anyhow::anyhow!("stored secret is not valid base64"))?;
    if sealed.len() <= NONCE_LEN {
        return Err(anyhow::anyhow!("stored secret is truncated"));
    }
    let (nonce, ciphertext) = sealed.split_at(NONCE_LEN);
    let plaintext = cipher(key)?
        .decrypt(Nonce::from_slice(nonce), ciphertext)
        .map_err(|_| anyhow::anyhow!("stored secret failed authentication"))?;
    String::from_utf8(plaintext).map_err(|_| anyhow::anyhow!("stored secret is not UTF-8"))
}

pub async fn set_secret(
    pool: &DbPool,
    organization_id: &str,
    key: &str,
    value: &str,
) -> anyhow::Result<()> {
    let value_enc = encrypt(key_bytes()?, value)?;
    db_execute!(
        pool,
        "INSERT INTO organization_secrets (organization_id, key, value_enc, updated_at)
         VALUES (?::text::uuid, ?, ?, CURRENT_TIMESTAMP)
         ON CONFLICT (organization_id, key)
         DO UPDATE SET value_enc = excluded.value_enc, updated_at = CURRENT_TIMESTAMP",
        organization_id,
        key,
        value_enc
    )?;
    Ok(())
}

pub async fn get_secret(
    pool: &DbPool,
    organization_id: &str,
    key: &str,
) -> anyhow::Result<Option<String>> {
    let value_enc: Option<String> = db_scalar_optional!(
        pool,
        String,
        "SELECT value_enc FROM organization_secrets
         WHERE organization_id = ?::text::uuid AND key = ?",
        organization_id,
        key
    )?;
    match value_enc {
        Some(value_enc) => Ok(Some(decrypt(key_bytes()?, &value_enc)?)),
        None => Ok(None),
    }
}

/// Key names only; values are never selected.
pub async fn list_keys(pool: &DbPool, organization_id: &str) -> anyhow::Result<Vec<String>> {
    let sql = pool.prepare_sql(
        "SELECT key FROM organization_secrets
         WHERE organization_id = ?::text::uuid ORDER BY key",
    );
    let keys = sqlx::query_scalar::<_, String>(&sql)
        .bind(organization_id)
        .fetch_all(pool.as_pg())
        .await?;
    Ok(keys)
}

pub async fn delete_secret(pool: &DbPool, organization_id: &str, key: &str) -> anyhow::Result<()> {
    db_execute!(
        pool,
        "DELETE FROM organization_secrets WHERE organization_id = ?::text::uuid AND key = ?",
        organization_id,
        key
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_rejects_tampering_or_a_foreign_key() {
        let key = [7u8; KEY_LEN];
        let plaintext = "sk-line1\nlïne-✓-two";
        let sealed = encrypt(&key, plaintext).unwrap();

        assert_ne!(sealed, plaintext);
        assert_eq!(decrypt(&key, &sealed).unwrap(), plaintext);
        assert_ne!(
            encrypt(&key, plaintext).unwrap(),
            sealed,
            "each write must use a fresh nonce"
        );

        let mut raw = base64::engine::general_purpose::STANDARD
            .decode(&sealed)
            .unwrap();
        let last = raw.len() - 1;
        raw[last] ^= 0x01;
        let tampered = base64::engine::general_purpose::STANDARD.encode(raw);
        assert!(decrypt(&key, &tampered).is_err());
        assert!(decrypt(&[8u8; KEY_LEN], &sealed).is_err());
    }
}
