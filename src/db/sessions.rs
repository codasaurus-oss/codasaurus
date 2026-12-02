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
    session_id: Option<&str>,
    issued_at: i64,
) -> Result<String, sqlx::Error> {
    let mut tx = pool.as_pg().begin().await?;
    super::identities::lock_oidc_identity(&mut tx, issuer, subject).await?;
    if !super::identities::oidc_identity_can_sign_in(&mut tx, issuer, subject).await? {
        return Err(sqlx::Error::RowNotFound);
    }
    if let Some(sid) = session_id {
        lock_oidc_sid(&mut tx, issuer, sid).await?;
    }
    let logged_out: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT FROM oidc_logout_watermarks WHERE issuer = $1
         AND revoked_through >= $4
         AND ((selector = 'sub' AND identifier = $2) OR (selector = 'sid' AND identifier = $3)))",
    )
    .bind(issuer)
    .bind(subject)
    .bind(session_id)
    .bind(issued_at)
    .fetch_one(&mut *tx)
    .await?;
    if logged_out {
        return Err(sqlx::Error::RowNotFound);
    }
    let token = issue_session(
        &mut tx,
        email,
        Some(ProviderSession {
            issuer,
            subject,
            session_id,
            issued_at,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(token)
}

struct ProviderSession<'a> {
    issuer: &'a str,
    subject: &'a str,
    session_id: Option<&'a str>,
    issued_at: i64,
}

async fn issue_session(
    conn: &mut sqlx::PgConnection,
    email: &str,
    identity: Option<ProviderSession<'_>>,
) -> Result<String, sqlx::Error> {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    let token = hex::encode(bytes);
    let inserted = sqlx::query(
        "WITH account AS MATERIALIZED (
             SELECT id, email FROM users WHERE email = $1 FOR KEY SHARE
         )
         INSERT INTO sessions (token, email, expires_at, organization_id, oidc_issuer,
                               oidc_subject, oidc_session_id, oidc_token_issued_at)
         SELECT $2, u.email, NOW() + ($3::bigint * INTERVAL '1 second'), m.organization_id,
                $5, $6, $7, $8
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
    .bind(identity.as_ref().map(|binding| binding.issuer))
    .bind(identity.as_ref().map(|binding| binding.subject))
    .bind(identity.as_ref().and_then(|binding| binding.session_id))
    .bind(identity.as_ref().map(|binding| binding.issued_at))
    .execute(conn)
    .await?
    .rows_affected();
    if inserted == 0 {
        return Err(sqlx::Error::RowNotFound);
    }

    Ok(token)
}

async fn lock_oidc_sid(
    conn: &mut sqlx::PgConnection,
    issuer: &str,
    session_id: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "SELECT pg_advisory_xact_lock(hashtextextended(
            jsonb_build_array('oidc-sid', $1::text, $2::text)::text, 0
         ))",
    )
    .bind(issuer)
    .bind(session_id)
    .execute(conn)
    .await?;
    Ok(())
}

pub(crate) async fn revoke_oidc_sessions(
    pool: &DbPool,
    issuer: &str,
    logout: &crate::oidc::VerifiedLogout,
) -> Result<(), sqlx::Error> {
    let mut tx = pool.as_pg().begin().await?;
    let (selector, identifier) = if let Some(sid) = logout.session_id.as_deref() {
        lock_oidc_sid(&mut tx, issuer, sid).await?;
        ("sid", sid)
    } else if let Some(subject) = logout.subject.as_deref() {
        super::identities::lock_oidc_identity(&mut tx, issuer, subject).await?;
        ("sub", subject)
    } else {
        return Err(sqlx::Error::Protocol(
            "OIDC logout has no session or subject".into(),
        ));
    };
    sqlx::query(
        "INSERT INTO oidc_logout_watermarks (issuer, selector, identifier, revoked_through)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (issuer, selector, identifier) DO UPDATE
         SET revoked_through = GREATEST(oidc_logout_watermarks.revoked_through, EXCLUDED.revoked_through)",
    )
    .bind(issuer)
    .bind(selector)
    .bind(identifier)
    .bind(logout.issued_at)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "DELETE FROM sessions WHERE oidc_issuer = $1
         AND (oidc_token_issued_at <= $4 OR (oidc_token_issued_at IS NULL AND created_at <= to_timestamp($4)))
         AND (($2 = 'sid' AND oidc_session_id = $3 AND ($5::text IS NULL OR oidc_subject = $5))
              OR ($2 = 'sub' AND oidc_subject = $3))",
    )
    .bind(issuer)
    .bind(selector)
    .bind(identifier)
    .bind(logout.issued_at)
    .bind(logout.subject.as_deref())
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

pub(crate) async fn prune_oidc_logout_watermarks(pool: &DbPool) -> Result<(), sqlx::Error> {
    let cutoff = chrono::Utc::now().timestamp() - crate::oidc::MAX_SIGN_IN_TOKEN_AGE_SECS - 120;
    sqlx::query("DELETE FROM oidc_logout_watermarks WHERE revoked_through < $1")
        .bind(cutoff)
        .execute(pool.as_pg())
        .await?;
    Ok(())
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

    #[tokio::test]
    async fn backchannel_logout_is_scoped_and_blocks_delayed_session_issuance() -> anyhow::Result<()>
    {
        use super::{create_oidc_session, get_session, revoke_oidc_sessions};
        use crate::{db, oidc::VerifiedLogout};
        let pool = db::create_pool(&db::test_database_url()).await?;
        let subject = uuid::Uuid::new_v4().to_string();
        let email = format!("{subject}@example.test");
        let issuer = "https://logout.example.test";
        assert_eq!(
            db::identities::resolve_oidc_sign_in(
                &pool,
                issuer,
                &subject,
                Some(&email),
                true,
                "viewer",
            )
            .await?,
            Some(email.clone()),
        );
        let start = chrono::Utc::now().timestamp() - 60;
        let sid_one = format!("{subject}-one");
        let sid_two = format!("{subject}-two");
        let first =
            create_oidc_session(&pool, &email, issuer, &subject, Some(&sid_one), start).await?;
        let second =
            create_oidc_session(&pool, &email, issuer, &subject, Some(&sid_two), start).await?;
        let logout = VerifiedLogout {
            subject: None,
            session_id: Some(sid_one.clone()),
            issued_at: start + 1,
        };
        revoke_oidc_sessions(&pool, issuer, &logout).await?;
        assert_eq!(get_session(&pool, &first).await?, None);
        assert_eq!(get_session(&pool, &second).await?, Some(email.clone()));
        assert!(
            create_oidc_session(&pool, &email, issuer, &subject, Some(&sid_one), start)
                .await
                .is_err()
        );

        let replacement =
            create_oidc_session(&pool, &email, issuer, &subject, Some(&sid_one), start + 2).await?;
        revoke_oidc_sessions(&pool, issuer, &logout).await?;
        assert_eq!(get_session(&pool, &replacement).await?, Some(email));
        revoke_oidc_sessions(
            &pool,
            issuer,
            &VerifiedLogout {
                subject: Some(subject),
                session_id: None,
                issued_at: start + 3,
            },
        )
        .await?;
        assert_eq!(get_session(&pool, &second).await?, None);
        assert_eq!(get_session(&pool, &replacement).await?, None);
        Ok(())
    }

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
