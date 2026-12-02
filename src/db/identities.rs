//! Account resolution and first sign-in for a verified OIDC identity.

use argon2::password_hash::rand_core::{OsRng, RngCore};
use sha2::{Digest, Sha256};

use super::{DbPool, DEFAULT_ORGANIZATION_ID};

pub(crate) async fn lock_oidc_identity(
    conn: &mut sqlx::PgConnection,
    issuer: &str,
    subject: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "SELECT pg_advisory_xact_lock(hashtextextended(
            jsonb_build_array('oidc', $1::text, $2::text)::text, 0
         ))",
    )
    .bind(issuer)
    .bind(subject)
    .execute(conn)
    .await?;
    Ok(())
}

pub(crate) async fn oidc_identity_can_sign_in(
    conn: &mut sqlx::PgConnection,
    issuer: &str,
    subject: &str,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT NOT EXISTS (SELECT FROM oidc_account_lifecycle
         WHERE issuer = $1 AND subject = $2 AND status <> 'active')",
    )
    .bind(issuer)
    .bind(subject)
    .fetch_one(conn)
    .await
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProviderAccountStatus {
    Active,
    Inactive,
    Removed,
}

pub(crate) async fn record_provider_account_status(
    pool: &DbPool,
    issuer: &str,
    subject: &str,
    sequence: i64,
    status: ProviderAccountStatus,
) -> Result<(), sqlx::Error> {
    let mut tx = pool.as_pg().begin().await?;
    lock_oidc_identity(&mut tx, issuer, subject).await?;
    let changed = sqlx::query(
        "INSERT INTO oidc_account_lifecycle (issuer, subject, sequence, status)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (issuer, subject) DO UPDATE
         SET sequence = EXCLUDED.sequence, status = EXCLUDED.status
         WHERE oidc_account_lifecycle.sequence < EXCLUDED.sequence
           AND oidc_account_lifecycle.status <> 'removed'",
    )
    .bind(issuer)
    .bind(subject)
    .bind(sequence)
    .bind(match status {
        ProviderAccountStatus::Active => "active",
        ProviderAccountStatus::Inactive => "inactive",
        ProviderAccountStatus::Removed => "removed",
    })
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;
    if changed && status != ProviderAccountStatus::Active {
        sqlx::query(
            "DELETE FROM sessions s USING oidc_identities i, users u
             WHERE i.issuer = $1 AND i.subject = $2 AND u.id = i.user_id
               AND s.email = u.email
               AND ((s.oidc_issuer = i.issuer AND s.oidc_subject = i.subject)
                    OR s.oidc_issuer IS NULL)",
        )
        .bind(issuer)
        .bind(subject)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

pub async fn resolve_oidc_sign_in(
    pool: &DbPool,
    issuer: &str,
    subject: &str,
    verified_email: Option<&str>,
    open_join: bool,
    claimed_role: &str,
) -> Result<Option<String>, sqlx::Error> {
    let Some(email) = verified_email else {
        return Ok(None);
    };
    let claimed_role = if matches!(claimed_role, "owner" | "maintainer" | "viewer") {
        claimed_role
    } else {
        "viewer"
    };
    let mut tx = pool.as_pg().begin().await?;

    // Serialize concurrent enrolments for one identity through the commit. The
    // email and provider identity constraints still protect independent keys.
    lock_oidc_identity(&mut tx, issuer, subject).await?;
    if !oidc_identity_can_sign_in(&mut tx, issuer, subject).await? {
        return Ok(None);
    }

    let existing: Option<(i64, String)> = sqlx::query_as(
        "SELECT u.id, u.email FROM oidc_identities i JOIN users u ON u.id = i.user_id
         WHERE i.issuer = $1 AND i.subject = $2",
    )
    .bind(issuer)
    .bind(subject)
    .fetch_optional(&mut *tx)
    .await?;
    let invites: Vec<(i64, String, String, String)> = sqlx::query_as(
        "SELECT id, organization_id::text, role, capabilities FROM invites
             WHERE id IN (
                 SELECT DISTINCT ON (organization_id) id FROM invites
                 WHERE lower(email) = $1 AND accepted_at IS NULL AND expires_at > NOW()
                 ORDER BY organization_id, created_at DESC, id DESC
             ) AND accepted_at IS NULL AND expires_at > NOW()
             ORDER BY organization_id FOR UPDATE",
    )
    .bind(email)
    .fetch_all(&mut *tx)
    .await?;

    let (user_id, email) = if let Some(account) = existing {
        account
    } else {
        let existing_user: Option<i64> =
            sqlx::query_scalar("SELECT id FROM users WHERE lower(email) = lower($1)")
                .bind(email)
                .fetch_optional(&mut *tx)
                .await?;
        if existing_user.is_none() && invites.is_empty() && !open_join {
            return Ok(None);
        }
        let default_capabilities = invites
            .iter()
            .find(|(_, organization, _, _)| organization == DEFAULT_ORGANIZATION_ID)
            .map_or("[]", |(_, _, _, capabilities)| capabilities.as_str());
        // The compatibility trigger must not enroll a user from a secondary
        // organization's invitation into the default workspace.
        sqlx::query("SET LOCAL codasaurus.explicit_oidc_membership = 'on'")
            .execute(&mut *tx)
            .await?;
        let id: Option<i64> = sqlx::query_scalar(
            "INSERT INTO users (email, role, auth_provider, capabilities)
             SELECT $1, $2, 'oidc', $3
             WHERE NOT EXISTS (SELECT FROM users WHERE lower(email) = $1)
             ON CONFLICT (email) DO NOTHING RETURNING id",
        )
        .bind(email)
        .bind(claimed_role)
        .bind(default_capabilities)
        .fetch_optional(&mut *tx)
        .await?;
        let id = match id {
            Some(id) => id,
            None => {
                sqlx::query_scalar("SELECT id FROM users WHERE lower(email) = lower($1)")
                    .bind(email)
                    .fetch_one(&mut *tx)
                    .await?
            }
        };
        sqlx::query(
            "INSERT INTO oidc_identities (issuer, subject, user_id) VALUES ($1, $2, $3)
             ON CONFLICT (user_id, issuer) DO NOTHING",
        )
        .bind(issuer)
        .bind(subject)
        .bind(id)
        .execute(&mut *tx)
        .await?;
        if invites.is_empty() {
            sqlx::query(
                "INSERT INTO organization_memberships (organization_id, user_id, role)
                 VALUES ($1::text::uuid, $2, $3)
                 ON CONFLICT (organization_id, user_id) DO NOTHING",
            )
            .bind(DEFAULT_ORGANIZATION_ID)
            .bind(id)
            .bind(claimed_role)
            .execute(&mut *tx)
            .await?;
        }
        (id, email.to_owned())
    };

    for (invite_id, organization_id, role, capabilities) in invites {
        let joined = sqlx::query(
            "INSERT INTO organization_memberships (organization_id, user_id, role, capabilities)
             VALUES ($1::text::uuid, $2, $3, $4) ON CONFLICT DO NOTHING",
        )
        .bind(&organization_id)
        .bind(user_id)
        .bind(role)
        .bind(capabilities)
        .execute(&mut *tx)
        .await?;
        // Consume older outstanding invitations for the same verified email so
        // membership removal cannot be undone by replaying an older invitation.
        sqlx::query(
            "UPDATE invites SET accepted_at = NOW()
             WHERE organization_id = $2::text::uuid AND accepted_at IS NULL
               AND lower(email) = (SELECT lower(email) FROM invites WHERE id = $1)",
        )
        .bind(invite_id)
        .bind(&organization_id)
        .execute(&mut *tx)
        .await?;
        if joined.rows_affected() == 1 {
            sqlx::query(
                "INSERT INTO audit_log (organization_id, event_type, actor, target_type, target_id)
                 VALUES ($1::text::uuid, 'user.accept', $2, 'invite', $3)",
            )
            .bind(organization_id)
            .bind(&email)
            .bind(invite_id)
            .execute(&mut *tx)
            .await?;
        }
    }

    let has_membership: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT FROM organization_memberships WHERE user_id = $1)",
    )
    .bind(user_id)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(has_membership.then_some(email))
}

fn hash_session_token(token: &str) -> String {
    let digest = Sha256::digest(token.as_bytes());
    hex::encode(digest)
}

/// A dashboard session resolved directly from `sessions`, including the
/// orgless sessions onboarding creates before a workspace exists.
#[derive(sqlx::FromRow, Clone)]
pub struct OnboardingSession {
    pub user_id: i64,
    pub email: String,
    pub organization_id: Option<String>,
}

pub async fn onboarding_session(
    pool: &DbPool,
    token: &str,
) -> Result<Option<OnboardingSession>, sqlx::Error> {
    sqlx::query_as(
        "SELECT u.id AS user_id, s.email, s.organization_id::text AS organization_id
         FROM sessions s JOIN users u ON u.email = s.email
         WHERE s.token = $1 AND s.expires_at > NOW()",
    )
    .bind(hash_session_token(token))
    .fetch_optional(pool.as_pg())
    .await
}

/// Issue an orgless session: the user exists but has no organization yet.
/// Returns the raw session token (cookie value); only its hash is stored.
pub async fn create_orgless_session(
    pool: &DbPool,
    email: &str,
    max_age_secs: i64,
) -> Result<String, sqlx::Error> {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    let token = hex::encode(bytes);
    let inserted = sqlx::query(
        "INSERT INTO sessions (token, email, expires_at, organization_id)
         SELECT $1, u.email, NOW() + ($3::bigint * INTERVAL '1 second'), NULL
         FROM users u WHERE u.email = $2",
    )
    .bind(hash_session_token(&token))
    .bind(email)
    .bind(max_age_secs)
    .execute(pool.as_pg())
    .await?
    .rows_affected();
    if inserted == 0 {
        return Err(sqlx::Error::RowNotFound);
    }
    Ok(token)
}

/// Point a session at an organization the user belongs to.
///
/// Kept separate from `db::sessions::switch_organization` because that helper
/// resolves the current session through the membership view, which excludes the
/// orgless session onboarding must rebind.
pub async fn bind_session_organization(
    pool: &DbPool,
    token: &str,
    user_id: i64,
    organization_id: &str,
) -> Result<bool, sqlx::Error> {
    let updated = sqlx::query(
        "UPDATE sessions s SET organization_id = $3::text::uuid
         WHERE s.token = $1 AND s.expires_at > NOW()
           AND s.email = (SELECT email FROM users WHERE id = $2)
           AND EXISTS (SELECT FROM organization_memberships m
                       WHERE m.organization_id = $3::text::uuid AND m.user_id = $2)",
    )
    .bind(hash_session_token(token))
    .bind(user_id)
    .bind(organization_id)
    .execute(pool.as_pg())
    .await?
    .rows_affected();
    Ok(updated == 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{create_pool, test_database_url, TEST_POOL_LOCK};

    async fn test_pool() -> DbPool {
        create_pool(&test_database_url())
            .await
            .expect("create postgres test pool")
    }

    fn unique_email(prefix: &str) -> String {
        format!("{prefix}-{}@example.test", uuid::Uuid::new_v4().simple())
    }

    #[tokio::test]
    async fn first_sign_in_with_claimed_role_creates_user_and_membership() -> anyhow::Result<()> {
        let _guard = TEST_POOL_LOCK.lock().await;
        let pool = test_pool().await;
        let email = unique_email("first-sign-in");
        let issuer = "https://claim.example.test";
        let subject = uuid::Uuid::new_v4().to_string();

        assert_eq!(
            resolve_oidc_sign_in(&pool, issuer, &subject, Some(&email), true, "maintainer").await?,
            Some(email.clone())
        );
        let (role, membership_role): (String, String) = sqlx::query_as(
            "SELECT u.role, m.role FROM users u
             JOIN organization_memberships m ON m.user_id = u.id
             WHERE lower(u.email) = lower($1)",
        )
        .bind(&email)
        .fetch_one(pool.as_pg())
        .await?;
        assert_eq!(role, "maintainer");
        assert_eq!(membership_role, "maintainer");
        Ok(())
    }

    #[tokio::test]
    async fn existing_owner_email_links_identity_and_keeps_owner() -> anyhow::Result<()> {
        let _guard = TEST_POOL_LOCK.lock().await;
        let pool = test_pool().await;
        let email = unique_email("owner-link");
        let issuer = "https://link.example.test";
        let subject = uuid::Uuid::new_v4().to_string();
        let owner_id: i64 =
            sqlx::query_scalar("INSERT INTO users (email, role) VALUES ($1, 'owner') RETURNING id")
                .bind(&email)
                .fetch_one(pool.as_pg())
                .await?;
        assert_eq!(
            resolve_oidc_sign_in(&pool, issuer, &subject, Some(&email), false, "viewer").await?,
            Some(email.clone())
        );
        let users: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE lower(email) = lower($1)")
                .bind(&email)
                .fetch_one(pool.as_pg())
                .await?;
        assert_eq!(users, 1);
        let linked: i64 = sqlx::query_scalar(
            "SELECT user_id FROM oidc_identities WHERE issuer = $1 AND subject = $2",
        )
        .bind(issuer)
        .bind(&subject)
        .fetch_one(pool.as_pg())
        .await?;
        assert_eq!(linked, owner_id);
        let roles: Vec<(String, String)> = sqlx::query_as(
            "SELECT u.role, m.role FROM users u
             JOIN organization_memberships m ON m.user_id = u.id
             WHERE u.id = $1",
        )
        .bind(owner_id)
        .fetch_all(pool.as_pg())
        .await?;
        assert_eq!(roles, vec![("owner".to_owned(), "owner".to_owned())]);
        Ok(())
    }

    #[tokio::test]
    async fn closed_join_without_invite_does_not_enroll() -> anyhow::Result<()> {
        let _guard = TEST_POOL_LOCK.lock().await;
        let pool = test_pool().await;
        let email = unique_email("closed-join");
        let issuer = "https://closed.example.test";
        let subject = uuid::Uuid::new_v4().to_string();

        assert_eq!(
            resolve_oidc_sign_in(&pool, issuer, &subject, Some(&email), false, "viewer").await?,
            None
        );
        let users: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE lower(email) = lower($1)")
                .bind(&email)
                .fetch_one(pool.as_pg())
                .await?;
        assert_eq!(users, 0);
        Ok(())
    }

    #[tokio::test]
    async fn unverified_email_is_rejected_without_creating_anything() -> anyhow::Result<()> {
        let _guard = TEST_POOL_LOCK.lock().await;
        let pool = test_pool().await;
        let issuer = "https://unverified.example.test";
        let subject = uuid::Uuid::new_v4().to_string();

        assert_eq!(
            resolve_oidc_sign_in(&pool, issuer, &subject, None, true, "owner").await?,
            None
        );
        let identities: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM oidc_identities WHERE issuer = $1 AND subject = $2",
        )
        .bind(issuer)
        .bind(&subject)
        .fetch_one(pool.as_pg())
        .await?;
        assert_eq!(identities, 0);
        Ok(())
    }
}
