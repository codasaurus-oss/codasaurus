use crate::db::{db_execute, db_scalar_optional, DbPool};
use argon2::password_hash::rand_core::{OsRng, RngCore};
use sha2::{Digest, Sha256};

#[derive(sqlx::FromRow)]
pub(crate) struct DashboardSessionUser {
    pub organization_id: String,
    pub capabilities: String,
    pub email: String,
    pub role: String,
    pub auth_provider: String,
    pub is_bootstrap: bool,
}

fn hash_token(token: &str) -> String {
    let digest = Sha256::digest(token.as_bytes());
    hex::encode(digest)
}

pub(crate) fn max_age_secs() -> i64 {
    crate::env::u64("CODASAURUS_SESSION_MAX_AGE_SECS", 604_800).min(i32::MAX as u64) as i64
}

/// Create a session for the given email. Returns the raw session token (cookie value).
/// Only the SHA-256 hash is stored. Issuance and membership revocation synchronize
/// on the membership row, and the database uses the same lifetime as the cookie.
pub async fn create_session(pool: &DbPool, email: &str) -> Result<String, sqlx::Error> {
    let mut conn = pool.as_pg().acquire().await?;
    issue_session(&mut conn, email, None).await
}

pub(crate) async fn create_oidc_session(
    pool: &DbPool,
    email: &str,
    issuer: &str,
    subject: &str,
) -> Result<String, sqlx::Error> {
    let mut tx = pool.as_pg().begin().await?;
    super::identities::lock_oidc_identity(&mut tx, issuer, subject).await?;
    if !super::identities::oidc_identity_can_sign_in(&mut tx, issuer, subject).await? {
        return Err(sqlx::Error::RowNotFound);
    }
    let token = issue_session(&mut tx, email, Some((issuer, subject))).await?;
    tx.commit().await?;
    Ok(token)
}

async fn issue_session(
    conn: &mut sqlx::PgConnection,
    email: &str,
    identity: Option<(&str, &str)>,
) -> Result<String, sqlx::Error> {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    let token = hex::encode(bytes);
    let (issuer, subject) = identity.unzip();
    let inserted = sqlx::query(
        "WITH account AS MATERIALIZED (
             SELECT id, email FROM users WHERE email = $1 FOR KEY SHARE
         )
         INSERT INTO sessions (token, email, expires_at, organization_id, oidc_issuer, oidc_subject)
         SELECT $2, u.email, NOW() + ($3::bigint * INTERVAL '1 second'), m.organization_id, $5, $6
         FROM account AS u
         JOIN organization_memberships AS m ON m.user_id = u.id
         WHERE $5::text IS NULL OR EXISTS (
             SELECT FROM oidc_identities i WHERE i.user_id = u.id AND i.issuer = $5 AND i.subject = $6
         )
         ORDER BY (m.organization_id = $4::text::uuid) DESC, m.created_at, m.organization_id
         LIMIT 1 FOR KEY SHARE OF m",
    )
    .bind(email)
    .bind(hash_token(&token))
    .bind(max_age_secs())
    .bind(super::DEFAULT_ORGANIZATION_ID)
    .bind(issuer)
    .bind(subject)
    .execute(conn)
    .await?
    .rows_affected();
    if inserted == 0 {
        return Err(sqlx::Error::RowNotFound);
    }

    Ok(token)
}

/// Resolve a valid session with access to its active organization.
/// Expired rows are pruned by periodic maintenance — not on the hot auth path.
pub async fn get_session(pool: &DbPool, token: &str) -> Result<Option<String>, sqlx::Error> {
    let token_hash = hash_token(token);
    db_scalar_optional!(
        pool,
        String,
        "SELECT email FROM dashboard_session_memberships WHERE token = ? AND expires_at > NOW()",
        &token_hash
    )
}

pub(crate) async fn switch_organization(
    pool: &DbPool,
    token: &str,
    organization_id: &str,
) -> Result<bool, sqlx::Error> {
    let result = sqlx::query(
        "WITH authorized AS MATERIALIZED (
             SELECT m.organization_id
             FROM dashboard_session_memberships current_session
             JOIN users u ON u.email = current_session.email
             JOIN organization_memberships m ON m.user_id = u.id
             WHERE current_session.token = $1 AND current_session.expires_at > NOW()
               AND m.organization_id = $2::text::uuid
             FOR KEY SHARE OF m
         )
         UPDATE sessions s SET organization_id = authorized.organization_id
         FROM authorized WHERE s.token = $1 AND s.expires_at > NOW()",
    )
    .bind(hash_token(token))
    .bind(organization_id)
    .execute(pool.as_pg())
    .await?;
    Ok(result.rows_affected() == 1)
}

/// Resolve dashboard identity and its membership role in one round-trip.
pub(crate) async fn get_session_user(
    pool: &DbPool,
    token: &str,
) -> Result<Option<DashboardSessionUser>, sqlx::Error> {
    let token_hash = hash_token(token);
    crate::db::db_fetch_optional!(
        pool,
        DashboardSessionUser,
        "SELECT organization_id::text AS organization_id, capabilities, email, role, auth_provider, is_bootstrap
         FROM dashboard_session_memberships WHERE token = ? AND expires_at > NOW()",
        &token_hash
    )
}

/// Delete a session (logout) by raw token.
pub async fn delete_session(pool: &DbPool, token: &str) -> Result<(), sqlx::Error> {
    let token_hash = hash_token(token);
    db_execute!(pool, "DELETE FROM sessions WHERE token = ?", &token_hash)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::hash_token;

    #[test]
    fn session_tokens_are_hex_of_32_bytes() {
        let mut bytes = [0u8; 32];
        argon2::password_hash::rand_core::RngCore::fill_bytes(
            &mut argon2::password_hash::rand_core::OsRng,
            &mut bytes,
        );
        let token = hex::encode(bytes);
        assert_eq!(token.len(), 64);
        assert!(token.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(hash_token(&token).len(), 64);
        assert_ne!(hash_token(&token), token);
    }
}
