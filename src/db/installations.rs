//! GitHub installation ownership during the single-organization cutover.

use super::{DbPool, DEFAULT_ORGANIZATION_ID};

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

/// Register an installation from the configured GitHub App without replacing
/// an existing owner. Callers must verify the installation source.
pub async fn claim_default(pool: &DbPool, installation_id: i64) -> Result<bool, sqlx::Error> {
    if installation_id <= 0 {
        return Ok(false);
    }
    if let Some(active) = active_default(pool, installation_id).await? {
        return Ok(active);
    }
    sqlx::query(
        "INSERT INTO github_installations (id, organization_id)
         VALUES ($1, $2::text::uuid) ON CONFLICT (id) DO NOTHING",
    )
    .bind(installation_id)
    .bind(DEFAULT_ORGANIZATION_ID)
    .execute(pool.as_pg())
    .await?;
    Ok(active_default(pool, installation_id)
        .await?
        .unwrap_or(false))
}

async fn active_default(pool: &DbPool, installation_id: i64) -> Result<Option<bool>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT organization_id = $2::text::uuid AND status = 'active'
         FROM github_installations WHERE id = $1",
    )
    .bind(installation_id)
    .bind(DEFAULT_ORGANIZATION_ID)
    .fetch_optional(pool.as_pg())
    .await
}

/// Stop reviewing repositories that GitHub detached from an owned installation.
pub async fn deactivate_default_repositories(
    pool: &DbPool,
    installation_id: i64,
    repo_ids: &[i64],
) -> Result<u64, sqlx::Error> {
    let result = sqlx::query(
        "UPDATE repos AS r SET active = FALSE, updated_at = NOW()
         FROM github_installations AS i
         WHERE i.id = $1 AND i.organization_id = $2::text::uuid
           AND r.installation_id = i.id AND r.organization_id = i.organization_id
           AND r.active AND r.github_id = ANY($3)",
    )
    .bind(installation_id)
    .bind(DEFAULT_ORGANIZATION_ID)
    .bind(repo_ids)
    .execute(pool.as_pg())
    .await?;
    Ok(result.rows_affected())
}

/// Persist a provider lifecycle event. Removal is terminal for an installation ID,
/// and suspension preserves the administrator's repository enablement choices.
pub(crate) async fn record_default_status(
    pool: &DbPool,
    installation_id: i64,
    status: InstallationStatus,
) -> Result<bool, sqlx::Error> {
    if installation_id <= 0 {
        return Ok(false);
    }
    let mut tx = pool.as_pg().begin().await?;
    let changed = sqlx::query(
        "INSERT INTO github_installations (id, organization_id, status)
         VALUES ($1, $2::text::uuid, $3)
         ON CONFLICT (id) DO UPDATE SET status = EXCLUDED.status
         WHERE github_installations.organization_id = EXCLUDED.organization_id
           AND github_installations.status <> 'removed'
           AND github_installations.status <> EXCLUDED.status",
    )
    .bind(installation_id)
    .bind(DEFAULT_ORGANIZATION_ID)
    .bind(status.as_str())
    .execute(&mut *tx)
    .await?
    .rows_affected()
        != 0;
    if changed && status == InstallationStatus::Removed {
        sqlx::query(
            "UPDATE repos SET active = FALSE, updated_at = NOW()
             WHERE organization_id = $1::text::uuid AND installation_id = $2 AND active",
        )
        .bind(DEFAULT_ORGANIZATION_ID)
        .bind(installation_id)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn removed_installations_cannot_be_restored_by_a_delayed_provider_event() {
        let pool = super::super::create_pool(&super::super::test_database_url())
            .await
            .unwrap();
        let id = (uuid::Uuid::new_v4().as_u128() & i64::MAX as u128) as i64;
        assert!(claim_default(&pool, id).await.unwrap());
        assert!(
            record_default_status(&pool, id, InstallationStatus::Suspended)
                .await
                .unwrap()
        );
        assert!(!claim_default(&pool, id).await.unwrap());
        assert!(record_default_status(&pool, id, InstallationStatus::Active)
            .await
            .unwrap());
        assert!(claim_default(&pool, id).await.unwrap());
        assert!(
            record_default_status(&pool, id, InstallationStatus::Removed)
                .await
                .unwrap()
        );
        assert!(
            !record_default_status(&pool, id, InstallationStatus::Active)
                .await
                .unwrap()
        );
        assert!(!claim_default(&pool, id).await.unwrap());
    }
}
