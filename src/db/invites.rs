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
    // The compatibility trigger must not enroll the invited user into the
    // default workspace; the invite's organization membership is explicit.
    sqlx::query("SET LOCAL codasaurus.explicit_membership = 'on'")
        .execute(&mut *tx)
        .await?;

    let claimed: Option<Invite> = sqlx::query_as(
        "UPDATE invites SET accepted_at = NOW()
         WHERE id = $1 AND accepted_at IS NULL AND expires_at > NOW()
           AND organization_id = $2::text::uuid
         RETURNING *, organization_id::text AS organization_scope",
    )
    .bind(invite.id)
    .bind(&invite.organization_scope)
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
        .bind(&claimed.organization_scope)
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
        let created: User = sqlx::query_as(
            "INSERT INTO users (email, password_hash, role, auth_provider, is_bootstrap, capabilities)
             VALUES ($1, $2, $3, 'local', false, $4)
             RETURNING *",
        )
        .bind(email)
        .bind(new_password_hash.as_deref())
        .bind(&claimed.role)
        .bind(&claimed.capabilities)
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO organization_memberships (organization_id, user_id, role, capabilities)
             VALUES ($1::text::uuid, $2, $3, $4)",
        )
        .bind(&claimed.organization_scope)
        .bind(created.id)
        .bind(&claimed.role)
        .bind(&claimed.capabilities)
        .execute(&mut *tx)
        .await?;
        created
    };

    tx.commit().await?;
    Ok(user)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::DEFAULT_ORGANIZATION_ID;

    async fn test_pool() -> Option<DbPool> {
        if std::env::var("CODASAURUS_TEST_DATABASE_URL").is_err() {
            eprintln!("skipping: CODASAURUS_TEST_DATABASE_URL is not set");
            return None;
        }
        Some(
            crate::db::create_pool(&crate::db::test_database_url())
                .await
                .expect("test database pool"),
        )
    }

    async fn memberships(pool: &DbPool, user_id: i64) -> Vec<(String, String)> {
        sqlx::query_as(
            "SELECT organization_id::text, role FROM organization_memberships
             WHERE user_id = $1 ORDER BY organization_id::text",
        )
        .bind(user_id)
        .fetch_all(pool.as_pg())
        .await
        .expect("memberships")
    }

    async fn create_organization(pool: &DbPool) -> String {
        let slug = format!("invite-{}", uuid::Uuid::new_v4().simple());
        sqlx::query_scalar(
            "INSERT INTO organizations (slug, name) VALUES ($1, $1) RETURNING id::text",
        )
        .bind(&slug)
        .fetch_one(pool.as_pg())
        .await
        .expect("organization")
    }

    async fn cleanup(pool: &DbPool, organization: &str, emails: &[&str]) {
        for email in emails {
            let _ = sqlx::query("DELETE FROM users WHERE email = $1")
                .bind(email)
                .execute(pool.as_pg())
                .await;
        }
        for statement in [
            "DELETE FROM invites WHERE organization_id = $1::text::uuid",
            "DELETE FROM organization_memberships WHERE organization_id = $1::text::uuid",
            "DELETE FROM organizations WHERE id = $1::text::uuid",
        ] {
            let _ = sqlx::query(statement)
                .bind(organization)
                .execute(pool.as_pg())
                .await;
        }
    }

    /// A second organization's invite must join that organization, never the
    /// bootstrap one.
    #[tokio::test]
    async fn invite_for_second_organization_is_accepted_into_that_organization(
    ) -> anyhow::Result<()> {
        let Some(pool) = test_pool().await else {
            return Ok(());
        };
        let organization = create_organization(&pool).await;
        let invited = format!("invitee-{}@example.test", uuid::Uuid::new_v4().simple());
        let (_invite, raw) = create_invite(
            &pool,
            &organization,
            Some(&invited),
            "viewer",
            "owner@example.test",
            7,
            "[]",
        )
        .await?;
        let pending = get_pending_by_token(&pool, &raw)
            .await?
            .expect("pending invite");
        assert_eq!(pending.organization_scope, organization);
        let user = accept_local(&pool, &pending, &invited, "password12345", None).await?;
        let joined = memberships(&pool, user.id).await;
        assert_eq!(joined, vec![(organization.clone(), "viewer".to_string())]);
        assert!(
            !joined.iter().any(|(org, _)| org == DEFAULT_ORGANIZATION_ID),
            "a second-org invite must not create a bootstrap membership"
        );

        cleanup(&pool, &organization, &[&invited]).await;
        Ok(())
    }

    /// An account that already belongs to the bootstrap organization joins a
    /// second organization when it accepts that organization's invite.
    #[tokio::test]
    async fn existing_account_accepts_a_second_organization_invite_into_that_organization(
    ) -> anyhow::Result<()> {
        let Some(pool) = test_pool().await else {
            return Ok(());
        };
        let organization = create_organization(&pool).await;
        let email = format!("member-{}@example.test", uuid::Uuid::new_v4().simple());
        let existing =
            crate::db::users::create_user(&pool, &email, "password12345", "viewer").await?;
        sqlx::query(
            "INSERT INTO organization_memberships (organization_id, user_id, role)
             VALUES ($1::text::uuid, $2, 'viewer') ON CONFLICT DO NOTHING",
        )
        .bind(DEFAULT_ORGANIZATION_ID)
        .bind(existing.id)
        .execute(pool.as_pg())
        .await?;

        let (_invite, raw) = create_invite(
            &pool,
            &organization,
            None,
            "maintainer",
            "owner@example.test",
            7,
            "[]",
        )
        .await?;
        let pending = get_pending_by_token(&pool, &raw)
            .await?
            .expect("pending invite");
        assert_eq!(pending.organization_scope, organization);
        accept_local(
            &pool,
            &pending,
            &email,
            "unused-for-existing",
            Some(&existing),
        )
        .await?;

        let joined = memberships(&pool, existing.id).await;
        assert!(
            joined.contains(&(organization.clone(), "maintainer".to_string())),
            "the existing account joins the inviting organization: {joined:?}"
        );
        assert!(
            joined.iter().any(|(org, _)| org == DEFAULT_ORGANIZATION_ID),
            "the existing bootstrap membership is preserved"
        );

        cleanup(&pool, &organization, &[&email]).await;
        Ok(())
    }
}
