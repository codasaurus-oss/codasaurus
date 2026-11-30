//! GitHub installation ownership and lifecycle.

use super::DbPool;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum InstallationStatus {
    Active,
    Suspended,
    Removed,
}

impl InstallationStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Suspended => "suspended",
            Self::Removed => "removed",
        }
    }
}

async fn tombstoned(pool: &DbPool, installation_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM installation_tombstones WHERE installation_id = $1)",
    )
    .bind(installation_id)
    .fetch_one(pool.as_pg())
    .await
}

/// Claim an installation for an organization. The first verified owner wins:
/// an existing row owned by another organization (or a tombstoned id) is
/// refused rather than reassigned. Returns whether this organization owns it.
pub async fn claim_for_organization(
    pool: &DbPool,
    organization_id: &str,
    installation_id: i64,
) -> Result<bool, sqlx::Error> {
    if installation_id <= 0 || tombstoned(pool, installation_id).await? {
        return Ok(false);
    }
    sqlx::query(
        "INSERT INTO github_installations (id, organization_id, status)
         VALUES ($1, $2::text::uuid, 'active') ON CONFLICT (id) DO NOTHING",
    )
    .bind(installation_id)
    .bind(organization_id)
    .execute(pool.as_pg())
    .await?;
    let owner: Option<(String, String)> = sqlx::query_as(
        "SELECT organization_id::text, status FROM github_installations WHERE id = $1",
    )
    .bind(installation_id)
    .fetch_optional(pool.as_pg())
    .await?;
    Ok(matches!(
        owner,
        Some((owner, status)) if owner == organization_id && status != "removed"
    ))
}

/// One-time install-claim state. The token travels as GitHub's `state`
/// parameter and is consumed by [`claim_with_token`].
pub(crate) async fn create_claim_token(
    pool: &DbPool,
    organization_id: &str,
    requested_by: i64,
) -> Result<String, sqlx::Error> {
    let token = super::invites::generate_raw_token();
    sqlx::query(
        "INSERT INTO installation_claim_tokens (token, organization_id, requested_by, expires_at)
         VALUES ($1, $2::text::uuid, $3, NOW() + INTERVAL '10 minutes')",
    )
    .bind(&token)
    .bind(organization_id)
    .bind(requested_by)
    .execute(pool.as_pg())
    .await?;
    Ok(token)
}

/// Result of a verified claim attempt.
pub(crate) enum ClaimOutcome {
    /// This organization owns the installation.
    Claimed,
    /// The token is unknown, expired, or already used.
    TokenUnusable,
    /// The token was issued to a different organization.
    OrganizationMismatch,
    /// A provider event already marked the installation removed or suspended.
    Tombstoned,
    /// Another organization claimed the installation first.
    OwnedByAnotherOrganization,
}

/// Bind a verified installation to the organization named by a claim token, in
/// one transaction. The first verified owner is final: an existing row owned
/// by another organization is reported, never reassigned.
pub(crate) async fn claim_with_token(
    pool: &DbPool,
    organization_id: &str,
    installation_id: i64,
    token: &str,
) -> Result<ClaimOutcome, sqlx::Error> {
    let mut tx = pool.as_pg().begin().await?;
    let token_organization: Option<String> = sqlx::query_scalar(
        "SELECT organization_id::text FROM installation_claim_tokens
         WHERE token = $1 AND consumed_at IS NULL AND expires_at > NOW()
         FOR UPDATE",
    )
    .bind(token)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(token_organization) = token_organization else {
        return Ok(ClaimOutcome::TokenUnusable);
    };
    if token_organization != organization_id {
        return Ok(ClaimOutcome::OrganizationMismatch);
    }

    let tombstoned: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM installation_tombstones WHERE installation_id = $1)",
    )
    .bind(installation_id)
    .fetch_one(&mut *tx)
    .await?;
    let outcome = if tombstoned {
        ClaimOutcome::Tombstoned
    } else {
        sqlx::query(
            "INSERT INTO github_installations (id, organization_id, status)
             VALUES ($1, $2::text::uuid, 'active') ON CONFLICT (id) DO NOTHING",
        )
        .bind(installation_id)
        .bind(organization_id)
        .execute(&mut *tx)
        .await?;
        let owner: Option<String> = sqlx::query_scalar(
            "SELECT organization_id::text FROM github_installations WHERE id = $1",
        )
        .bind(installation_id)
        .fetch_optional(&mut *tx)
        .await?;
        match owner {
            Some(owner) if owner != organization_id => ClaimOutcome::OwnedByAnotherOrganization,
            _ => ClaimOutcome::Claimed,
        }
    };

    sqlx::query("UPDATE installation_claim_tokens SET consumed_at = NOW() WHERE token = $1")
        .bind(token)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(outcome)
}

/// The organization that owns an active installation, or `None` when it is
/// unknown, suspended, or removed. This is the verified root for webhook paths.
pub(crate) async fn owner_organization(
    pool: &DbPool,
    installation_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT organization_id::text FROM github_installations
         WHERE id = $1 AND status = 'active'",
    )
    .bind(installation_id)
    .fetch_optional(pool.as_pg())
    .await
}

pub(crate) async fn active_for_organization(
    pool: &DbPool,
    organization_id: &str,
    installation_id: i64,
) -> Result<Option<bool>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT organization_id = $2::text::uuid AND status = 'active'
         FROM github_installations WHERE id = $1",
    )
    .bind(installation_id)
    .bind(organization_id)
    .fetch_optional(pool.as_pg())
    .await
}

/// Stop reviewing repositories that GitHub detached from an owned installation.
pub async fn deactivate_detached_repositories(
    pool: &DbPool,
    installation_id: i64,
    repo_ids: &[i64],
) -> Result<u64, sqlx::Error> {
    let result = sqlx::query(
        "UPDATE repos AS r SET active = FALSE, updated_at = NOW()
         FROM github_installations AS i
         WHERE i.id = $1
           AND r.installation_id = i.id AND r.organization_id = i.organization_id
           AND r.active AND r.github_id = ANY($2)",
    )
    .bind(installation_id)
    .bind(repo_ids)
    .execute(pool.as_pg())
    .await?;
    Ok(result.rows_affected())
}

/// Persist a signed event for the recorded owner. Unknown installations are
/// tombstoned globally instead of being attributed to a workspace, so a late
/// provider event cannot revive an installation nobody claimed.
pub(crate) async fn record_status(
    pool: &DbPool,
    installation_id: i64,
    status: InstallationStatus,
) -> Result<bool, sqlx::Error> {
    if installation_id <= 0 {
        return Ok(false);
    }
    let mut tx = pool.as_pg().begin().await?;
    let existing: Option<(String, String)> = sqlx::query_as(
        "SELECT organization_id::text, status FROM github_installations WHERE id = $1",
    )
    .bind(installation_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((owner, current)) = existing else {
        if status != InstallationStatus::Active {
            sqlx::query(
                "INSERT INTO installation_tombstones (installation_id, status) VALUES ($1, $2)
                 ON CONFLICT (installation_id) DO UPDATE SET status = EXCLUDED.status,
                     recorded_at = NOW()
                 WHERE installation_tombstones.status <> 'removed'",
            )
            .bind(installation_id)
            .bind(status.as_str())
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        return Ok(false);
    };
    if current == "removed" || current == status.as_str() {
        tx.commit().await?;
        return Ok(false);
    }
    sqlx::query("UPDATE github_installations SET status = $2 WHERE id = $1")
        .bind(installation_id)
        .bind(status.as_str())
        .execute(&mut *tx)
        .await?;
    if status == InstallationStatus::Removed {
        sqlx::query(
            "UPDATE repos SET active = FALSE, updated_at = NOW()
             WHERE organization_id = $1::text::uuid AND installation_id = $2 AND active",
        )
        .bind(&owner)
        .bind(installation_id)
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query(
        "INSERT INTO audit_log (organization_id, event_type, target_type, target_id)
         VALUES ($1::text::uuid, $2, 'installation', $3)",
    )
    .bind(&owner)
    .bind(match status {
        InstallationStatus::Active => "installation.unsuspended",
        InstallationStatus::Suspended => "installation.suspended",
        InstallationStatus::Removed => "installation.deleted",
    })
    .bind(installation_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::super::DEFAULT_ORGANIZATION_ID;
    use super::*;

    #[tokio::test]
    async fn signed_status_follows_the_installation_owner() -> anyhow::Result<()> {
        let pool = super::super::create_pool(&super::super::test_database_url()).await?;
        let slug = format!("installation-{}", uuid::Uuid::new_v4().simple());
        let organization: String = sqlx::query_scalar(
            "INSERT INTO organizations (slug, name) VALUES ($1, $1) RETURNING id::text",
        )
        .bind(&slug)
        .fetch_one(pool.as_pg())
        .await?;
        let id = (uuid::Uuid::new_v4().as_u128() & i64::MAX as u128) as i64;
        sqlx::query(
            "INSERT INTO github_installations (id, organization_id) VALUES ($1, $2::text::uuid)",
        )
        .bind(id)
        .bind(&organization)
        .execute(pool.as_pg())
        .await?;
        assert!(!claim_for_organization(&pool, DEFAULT_ORGANIZATION_ID, id).await?);
        assert!(record_status(&pool, id, InstallationStatus::Suspended).await?);
        let audit_owner: String = sqlx::query_scalar(
            "SELECT organization_id::text FROM audit_log
             WHERE event_type = 'installation.suspended' AND target_id = $1",
        )
        .bind(id)
        .fetch_one(pool.as_pg())
        .await?;
        assert_eq!(audit_owner, organization);
        assert_eq!(
            active_for_organization(&pool, &organization, id).await?,
            Some(false)
        );
        assert!(record_status(&pool, id, InstallationStatus::Removed).await?);
        assert!(!record_status(&pool, id, InstallationStatus::Active).await?);
        Ok(())
    }

    #[tokio::test]
    async fn removed_installations_cannot_be_restored_by_a_delayed_provider_event() {
        let pool = super::super::create_pool(&super::super::test_database_url())
            .await
            .unwrap();
        let id = (uuid::Uuid::new_v4().as_u128() & i64::MAX as u128) as i64;
        assert!(claim_for_organization(&pool, DEFAULT_ORGANIZATION_ID, id)
            .await
            .unwrap());
        assert!(record_status(&pool, id, InstallationStatus::Suspended)
            .await
            .unwrap());
        assert_eq!(
            active_for_organization(&pool, DEFAULT_ORGANIZATION_ID, id)
                .await
                .unwrap(),
            Some(false)
        );
        assert!(record_status(&pool, id, InstallationStatus::Active)
            .await
            .unwrap());
        assert!(claim_for_organization(&pool, DEFAULT_ORGANIZATION_ID, id)
            .await
            .unwrap());
        assert!(record_status(&pool, id, InstallationStatus::Removed)
            .await
            .unwrap());
        assert!(!record_status(&pool, id, InstallationStatus::Active)
            .await
            .unwrap());
        assert!(!claim_for_organization(&pool, DEFAULT_ORGANIZATION_ID, id)
            .await
            .unwrap());
    }

    #[tokio::test]
    async fn unknown_installation_is_tombstoned_and_cannot_be_claimed() {
        let pool = super::super::create_pool(&super::super::test_database_url())
            .await
            .unwrap();
        let id = (uuid::Uuid::new_v4().as_u128() & i64::MAX as u128) as i64;
        assert!(!record_status(&pool, id, InstallationStatus::Suspended)
            .await
            .unwrap());
        assert!(!claim_for_organization(&pool, DEFAULT_ORGANIZATION_ID, id)
            .await
            .unwrap());
        let slug = format!("tombstone-{}", uuid::Uuid::new_v4().simple());
        let organization: String = sqlx::query_scalar(
            "INSERT INTO organizations (slug, name) VALUES ($1, $1) RETURNING id::text",
        )
        .bind(&slug)
        .fetch_one(pool.as_pg())
        .await
        .unwrap();
        assert!(!claim_for_organization(&pool, &organization, id)
            .await
            .unwrap());
        let tombstone: Option<String> = sqlx::query_scalar(
            "SELECT status FROM installation_tombstones WHERE installation_id = $1",
        )
        .bind(id)
        .fetch_optional(pool.as_pg())
        .await
        .unwrap();
        assert_eq!(tombstone.as_deref(), Some("suspended"));
        let claimed: Option<i64> =
            sqlx::query_scalar("SELECT id FROM github_installations WHERE id = $1")
                .bind(id)
                .fetch_optional(pool.as_pg())
                .await
                .unwrap();
        assert_eq!(claimed, None);
        sqlx::query("DELETE FROM installation_tombstones WHERE installation_id = $1")
            .bind(id)
            .execute(pool.as_pg())
            .await
            .unwrap();
    }
}
