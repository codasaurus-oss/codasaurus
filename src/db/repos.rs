use crate::db::models::*;
use crate::db::{db_execute, db_fetch_all, db_fetch_one, db_fetch_optional, DbPool};

pub async fn list_repos(pool: &DbPool, organization_id: &str) -> Result<Vec<Repo>, sqlx::Error> {
    db_fetch_all!(
        pool,
        Repo,
        "SELECT r.*, i.status AS installation_status FROM repos r
         LEFT JOIN github_installations i ON i.id = r.installation_id
             AND i.organization_id = r.organization_id
         WHERE r.organization_id = ?::text::uuid ORDER BY r.full_name",
        organization_id
    )
}

pub async fn get_organization_repo(
    pool: &DbPool,
    organization_id: &str,
    id: i64,
) -> Result<Option<Repo>, sqlx::Error> {
    db_fetch_optional!(
        pool,
        Repo,
        "SELECT r.*, i.status AS installation_status FROM repos r
         LEFT JOIN github_installations i ON i.id = r.installation_id
             AND i.organization_id = r.organization_id
         WHERE r.organization_id = ?::text::uuid AND r.id = ?",
        organization_id,
        id
    )
}

pub async fn get_organization_repo_by_full_name(
    pool: &DbPool,
    organization_id: &str,
    full_name: &str,
) -> Result<Option<Repo>, sqlx::Error> {
    db_fetch_optional!(
        pool,
        Repo,
        "SELECT * FROM repos WHERE organization_id = ?::text::uuid AND full_name = ?",
        organization_id,
        full_name
    )
}

/// Resolve the workspace only when both GitHub identifiers match an active connection.
pub(crate) async fn connected_organization(
    pool: &DbPool,
    full_name: &str,
    github_id: i64,
    installation_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT r.organization_id::text FROM repos r
         JOIN github_installations i ON i.id = r.installation_id
             AND i.organization_id = r.organization_id
         WHERE r.full_name = $1 AND r.github_id = $2 AND i.id = $3 AND i.status = 'active'",
    )
    .bind(full_name)
    .bind(github_id)
    .bind(installation_id)
    .fetch_optional(pool.as_pg())
    .await
}

/// True when the organization exists; operator CLI inputs must name a real workspace.
pub async fn organization_exists(
    pool: &DbPool,
    organization_id: &str,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM organizations WHERE id = $1::text::uuid)")
        .bind(organization_id)
        .fetch_one(pool.as_pg())
        .await
}

pub async fn create_repo(
    pool: &DbPool,
    organization_id: &str,
    repo: &RepoCreate,
) -> Result<Repo, sqlx::Error> {
    create_repo_with_active(pool, organization_id, repo, false).await
}

/// Discover a paused repository from a signed PR delivery. Only an already
/// active installation in the selected workspace can introduce a repository.
/// Installation sync owns updates to existing connections.
pub(crate) async fn discover_from_pull_request(
    pool: &DbPool,
    organization_id: &str,
    repo: &RepoCreate,
) -> Result<bool, sqlx::Error> {
    let inserted = sqlx::query(
        "INSERT INTO repos (
            organization_id, github_id, full_name, owner, name, default_branch, installation_id, private
         )
         SELECT organization_id, $2, $3, $4, $5, $6, id, $7
         FROM github_installations
         WHERE organization_id = $1::text::uuid AND id = $8 AND status = 'active'
         FOR SHARE
         ON CONFLICT DO NOTHING",
    )
    .bind(organization_id)
    .bind(repo.github_id)
    .bind(&repo.full_name)
    .bind(&repo.owner)
    .bind(&repo.name)
    .bind(&repo.default_branch)
    .bind(repo.private)
    .bind(repo.installation_id)
    .execute(pool.as_pg())
    .await?;
    Ok(inserted.rows_affected() != 0)
}

async fn create_repo_with_active(
    pool: &DbPool,
    organization_id: &str,
    repo: &RepoCreate,
    active: bool,
) -> Result<Repo, sqlx::Error> {
    db_fetch_one!(
        pool,
        Repo,
        "INSERT INTO repos (organization_id, github_id, full_name, owner, name, default_branch, installation_id, private, active)
         VALUES (?::text::uuid, ?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(full_name) DO UPDATE SET
           github_id = COALESCE(repos.github_id, excluded.github_id),
           installation_id = excluded.installation_id,
           private = excluded.private,
           -- Reactivate on reinstall; never deactivate an already-active repo via upsert.
           active = repos.active OR excluded.active,
           updated_at = CURRENT_TIMESTAMP
         WHERE repos.organization_id = excluded.organization_id
           AND (repos.github_id IS NULL OR repos.github_id = excluded.github_id)
         RETURNING *",
        organization_id,
        repo.github_id,
        &repo.full_name,
        &repo.owner,
        &repo.name,
        &repo.default_branch,
        repo.installation_id,
        repo.private,
        active
    )
}

/// Compare repository changes with the start of the GitHub read using the database clock.
pub(crate) async fn sync_started_at(
    pool: &DbPool,
) -> Result<chrono::DateTime<chrono::Utc>, sqlx::Error> {
    sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(pool.as_pg())
        .await
}

/// Bulk upsert from a fresh installation sync. Renames and transfers are
/// reconciled before conflicting rows are retried individually.
pub async fn upsert_repos(
    pool: &DbPool,
    organization_id: &str,
    repos: &[RepoCreate],
    sync_started_at: chrono::DateTime<chrono::Utc>,
) -> Result<u64, sqlx::Error> {
    upsert_repos_batch(pool, organization_id, repos, Some(sync_started_at)).await
}

/// Bulk registration for installation webhooks, which activate repos by default.
pub async fn upsert_repos_from_installation(
    pool: &DbPool,
    organization_id: &str,
    repos: &[RepoCreate],
) -> Result<u64, sqlx::Error> {
    upsert_repos_batch(pool, organization_id, repos, None).await
}

async fn upsert_repos_batch(
    pool: &DbPool,
    organization_id: &str,
    repos: &[RepoCreate],
    sync_started_at: Option<chrono::DateTime<chrono::Utc>>,
) -> Result<u64, sqlx::Error> {
    let active = sync_started_at.is_none();
    let mut total = 0u64;
    for chunk in repos.chunks(500) {
        let github_ids: Vec<Option<i64>> = chunk.iter().map(|repo| repo.github_id).collect();
        let full_names: Vec<&str> = chunk.iter().map(|repo| repo.full_name.as_str()).collect();
        let owners: Vec<&str> = chunk.iter().map(|repo| repo.owner.as_str()).collect();
        let names: Vec<&str> = chunk.iter().map(|repo| repo.name.as_str()).collect();
        let branches: Vec<Option<&str>> = chunk
            .iter()
            .map(|repo| repo.default_branch.as_deref())
            .collect();
        let installations: Vec<i64> = chunk.iter().map(|repo| repo.installation_id).collect();
        let private_flags: Vec<bool> = chunk.iter().map(|repo| repo.private).collect();
        let result = sqlx::query(
            "INSERT INTO repos (
                organization_id, github_id, full_name, owner, name,
                default_branch, installation_id, private, active
             )
             SELECT $1::text::uuid, github_id, full_name, owner, name,
                    default_branch, installation_id, private, $9::bool
             FROM UNNEST($2::bigint[], $3::text[], $4::text[], $5::text[],
                         $6::text[], $7::bigint[], $8::bool[])
                 AS t(github_id, full_name, owner, name, default_branch,
                      installation_id, private)
             ON CONFLICT(full_name) DO UPDATE SET
               github_id = COALESCE(repos.github_id, excluded.github_id),
               installation_id = excluded.installation_id,
               private = excluded.private,
               active = repos.active OR excluded.active,
               updated_at = CURRENT_TIMESTAMP
             WHERE repos.organization_id = excluded.organization_id
               AND (repos.github_id IS NULL OR repos.github_id = excluded.github_id)",
        )
        .bind(organization_id)
        .bind(&github_ids)
        .bind(&full_names)
        .bind(&owners)
        .bind(&names)
        .bind(&branches)
        .bind(&installations)
        .bind(&private_flags)
        .bind(active)
        .execute(pool.as_pg())
        .await;
        match result {
            Ok(result) => total += result.rows_affected(),
            Err(error) => {
                tracing::warn!(error = %error, "bulk repo upsert failed; retrying rows");
                // Only the current GitHub sync response can reconcile a rename.
                // A delayed webhook may still carry the previous name.
                let reconcile_since = sync_started_at.filter(
                    |_| matches!(&error, sqlx::Error::Database(db) if db.is_unique_violation()),
                );
                let mut remaining = Vec::new();
                for repo in chunk {
                    if let Some(started_at) = reconcile_since {
                        if reconcile_repo_location(pool, organization_id, repo, started_at).await? {
                            total += 1;
                            continue;
                        }
                    }
                    remaining.push(repo);
                }
                for repo in remaining {
                    if create_repo_with_active(pool, organization_id, repo, active)
                        .await
                        .is_ok()
                    {
                        total += 1;
                    }
                }
            }
        }
    }
    Ok(total)
}

/// Preserve the local row when GitHub reports a new name for the same ID.
/// A move between installations also requires a new GitHub owner and both
/// installations to be owned by the same workspace.
async fn reconcile_repo_location(
    pool: &DbPool,
    organization_id: &str,
    repo: &RepoCreate,
    sync_started_at: chrono::DateTime<chrono::Utc>,
) -> Result<bool, sqlx::Error> {
    let Some(github_id) = repo.github_id.filter(|id| *id > 0) else {
        return Ok(false);
    };
    let updated = sqlx::query(
        "UPDATE repos AS r
         SET full_name = $1, owner = $2, name = $3, private = $4,
             installation_id = destination.id, updated_at = clock_timestamp()
         FROM github_installations AS destination
         WHERE r.github_id = $5 AND destination.id = $6
           AND destination.organization_id = r.organization_id
           AND destination.organization_id = $7::text::uuid AND destination.status = 'active'
           AND r.full_name <> $1 AND r.updated_at <= $8
           AND (
               r.installation_id = destination.id OR (
                   lower(r.owner) <> lower($2)
                   AND EXISTS (
                       SELECT 1 FROM github_installations AS source
                       WHERE source.id = r.installation_id
                         AND source.organization_id = r.organization_id
                   )
               )
           )
           AND NOT EXISTS (SELECT 1 FROM repos WHERE full_name = $1)",
    )
    .bind(&repo.full_name)
    .bind(&repo.owner)
    .bind(&repo.name)
    .bind(repo.private)
    .bind(github_id)
    .bind(repo.installation_id)
    .bind(organization_id)
    .bind(sync_started_at)
    .execute(pool.as_pg())
    .await;
    match updated {
        Ok(result) => Ok(result.rows_affected() != 0),
        // Another sync may have claimed the target name since the update began.
        Err(sqlx::Error::Database(error)) if error.is_unique_violation() => Ok(false),
        Err(error) => Err(error),
    }
}

pub async fn update_repo(
    pool: &DbPool,
    organization_id: &str,
    id: i64,
    config_json: Option<&str>,
    active: Option<bool>,
    default_branch: Option<&str>,
) -> Result<bool, sqlx::Error> {
    let updated = db_execute!(
        pool,
        "UPDATE repos SET config_json = COALESCE(?, config_json), active = COALESCE(?, active),
             default_branch = COALESCE(?, default_branch), updated_at = CURRENT_TIMESTAMP
         WHERE organization_id = ?::text::uuid AND id = ?",
        config_json,
        active,
        default_branch,
        organization_id,
        id
    )?;
    Ok(updated != 0)
}

pub async fn delete_repo(
    pool: &DbPool,
    organization_id: &str,
    id: i64,
) -> Result<bool, sqlx::Error> {
    let mut tx = pool.as_pg().begin().await?;
    let name: Option<String> = sqlx::query_scalar(
        "SELECT full_name FROM repos WHERE organization_id = $1::text::uuid AND id = $2 FOR UPDATE",
    )
    .bind(organization_id)
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(name) = name else {
        tx.rollback().await?;
        return Ok(false);
    };
    let prefix = format!("{name}/");
    for (statement, value) in [
        ("DELETE FROM review_jobs WHERE organization_id = $1::text::uuid AND repo = $2 AND repository_id IS NULL", name.as_str()),
        ("DELETE FROM review_comments WHERE organization_id = $1::text::uuid AND starts_with(repo_pr, $2)", prefix.as_str()),
        ("DELETE FROM reviewed_commits WHERE organization_id = $1::text::uuid AND starts_with(repo_pr, $2)", prefix.as_str()),
        ("DELETE FROM dismissed_findings WHERE organization_id = $1::text::uuid AND repo_full_name = $2", name.as_str()),
        ("DELETE FROM learned_rules WHERE organization_id = $1::text::uuid AND repo_full_name = $2", name.as_str()),
    ] {
        sqlx::query(statement).bind(organization_id).bind(value).execute(&mut *tx).await?;
    }
    // Prefer explicit cleanup so installs without ON DELETE CASCADE still succeed.
    sqlx::query(
        "DELETE FROM findings WHERE organization_id = $1::text::uuid AND review_id IN (
            SELECT id FROM reviews WHERE organization_id = $1::text::uuid AND repo_id = $2
         )",
    )
    .bind(organization_id)
    .bind(id)
    .execute(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM reviews WHERE organization_id = $1::text::uuid AND repo_id = $2")
        .bind(organization_id)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM repos WHERE organization_id = $1::text::uuid AND id = $2")
        .bind(organization_id)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(true)
}
