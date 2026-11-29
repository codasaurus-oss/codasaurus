//! Invite-link storage (hashed tokens only).

use argon2::password_hash::rand_core::{OsRng, RngCore};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::prelude::FromRow;

use crate::db::models::User;
use crate::db::{db_execute, db_fetch_all, db_fetch_one, db_fetch_optional, DbPool};

#[derive(Serialize, Deserialize, Debug, Clone, FromRow)]
pub struct Invite {
    pub id: i64,
    #[serde(skip)]
    pub organization_scope: String,
    pub token_hash: String,
    pub email: Option<String>,
    pub role: String,
    #[serde(default)]
    pub capabilities: String,
    pub created_by: String,
    pub expires_at: DateTime<Utc>,
    pub accepted_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

pub fn hash_token(raw: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(raw.as_bytes());
    hex::encode(hasher.finalize())
}

pub fn generate_raw_token() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    hex::encode(bytes)
}

pub async fn create_invite(
    pool: &DbPool,
    email: Option<&str>,
    role: &str,
    created_by: &str,
    days_valid: i64,
    capabilities: &str,
) -> Result<(Invite, String), sqlx::Error> {
    create_for_organization(
        pool,
        super::DEFAULT_ORGANIZATION_ID,
        email,
        role,
        created_by,
        days_valid,
        capabilities,
    )
    .await
}

pub(crate) async fn create_for_organization(
    pool: &DbPool,
    organization_id: &str,
    email: Option<&str>,
    role: &str,
    created_by: &str,
    days_valid: i64,
    capabilities: &str,
) -> Result<(Invite, String), sqlx::Error> {
    let raw = generate_raw_token();
    let token_hash = hash_token(&raw);
    let days = days_valid.clamp(1, 30);
    let expires_at = Utc::now() + chrono::Duration::days(days);
    let invite = db_fetch_one!(
        pool,
        Invite,
        "INSERT INTO invites (token_hash, email, role, created_by, expires_at, capabilities, organization_id)
         VALUES (?, ?, ?, ?, ?, ?, ?::text::uuid)
         RETURNING *, organization_id::text AS organization_scope",
        &token_hash,
        email,
        role,
        created_by,
        expires_at,
        capabilities,
        organization_id
    )?;
    Ok((invite, raw))
}

pub async fn list_pending(
    pool: &DbPool,
    organization_id: &str,
) -> Result<Vec<Invite>, sqlx::Error> {
    db_fetch_all!(
        pool,
        Invite,
        "SELECT *, organization_id::text AS organization_scope FROM invites
         WHERE organization_id = ?::text::uuid AND accepted_at IS NULL AND expires_at > NOW()
         ORDER BY created_at DESC",
        organization_id
    )
}

pub async fn get_pending_by_token(
    pool: &DbPool,
    raw_token: &str,
) -> Result<Option<Invite>, sqlx::Error> {
    let token_hash = hash_token(raw_token);
    db_fetch_optional!(
        pool,
        Invite,
        "SELECT *, organization_id::text AS organization_scope FROM invites
         WHERE token_hash = ? AND accepted_at IS NULL AND expires_at > NOW()",
        &token_hash
    )
}

pub async fn revoke(pool: &DbPool, organization_id: &str, id: i64) -> Result<bool, sqlx::Error> {
    let n = db_execute!(
        pool,
        "DELETE FROM invites WHERE organization_id = ?::text::uuid AND id = ? AND accepted_at IS NULL",
        organization_id,
        id
    )?;
    Ok(n > 0)
}

/// Accept a local invite: atomically claim invite, then create user (single transaction).
pub async fn accept_local(
    pool: &DbPool,
    invite: &Invite,
    email: &str,
    password: &str,
    existing: Option<&User>,
) -> Result<User, sqlx::Error> {
    let new_password_hash = existing
        .is_none()
        .then(|| crate::db::users::hash_password(password))
        .transpose()?;
    let mut tx = pool.as_pg().begin().await?;

    let claimed: Option<Invite> = sqlx::query_as(
        "UPDATE invites SET accepted_at = NOW()
         WHERE id = $1 AND accepted_at IS NULL AND expires_at > NOW()
           AND organization_id = $2::text::uuid
         RETURNING *, organization_id::text AS organization_scope",
    )
    .bind(invite.id)
    .bind(super::DEFAULT_ORGANIZATION_ID)
    .fetch_optional(&mut *tx)
    .await?;

    let claimed = claimed.ok_or_else(|| {
        sqlx::Error::Protocol("Invite not found, expired, or already accepted".into())
    })?;

    let user: User = if let Some(existing) = existing {
        let account = sqlx::query_as(
            "UPDATE users SET role = $3, capabilities = $4
             WHERE id = $1 AND password_hash = $2 AND auth_provider = 'local'
               AND NOT is_bootstrap RETURNING *",
        )
        .bind(existing.id)
        .bind(&existing.password_hash)
        .bind(&claimed.role)
        .bind(&claimed.capabilities)
        .fetch_one(&mut *tx)
        .await?;
        let inserted = sqlx::query(
            "INSERT INTO organization_memberships (organization_id, user_id, role, capabilities)
             VALUES ($1::text::uuid, $2, $3, $4) ON CONFLICT DO NOTHING",
        )
        .bind(super::DEFAULT_ORGANIZATION_ID)
        .bind(existing.id)
        .bind(&claimed.role)
        .bind(&claimed.capabilities)
        .execute(&mut *tx)
        .await?;
        if inserted.rows_affected() != 1 {
            return Err(sqlx::Error::Protocol(
                "Account already belongs to the organization".into(),
            ));
        }
        account
    } else {
        sqlx::query_as(
        "INSERT INTO users (email, password_hash, role, auth_provider, is_bootstrap, capabilities)
         VALUES ($1, $2, $3, 'local', false, $4)
         RETURNING *",
    )
    .bind(email)
    .bind(new_password_hash.as_deref())
    .bind(&claimed.role)
    .bind(&claimed.capabilities)
    .fetch_one(&mut *tx)
    .await?
    };

    tx.commit().await?;
    Ok(user)
}
