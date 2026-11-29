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

pub(crate) async fn get_organization_repo(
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

pub async fn get_repo(pool: &DbPool, id: i64) -> Result<Option<Repo>, sqlx::Error> {
    db_fetch_optional!(pool, Repo, "SELECT * FROM repos WHERE id = ?", id)
}

pub async fn get_repo_by_full_name(
    pool: &DbPool,
    full_name: &str,
) -> Result<Option<Repo>, sqlx::Error> {
    db_fetch_optional!(
        pool,
        Repo,
        "SELECT * FROM repos WHERE full_name = ?",
        full_name
    )
}

pub(crate) async fn get_organization_repo_by_full_name(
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

pub async fn create_repo(pool: &DbPool, repo: &RepoCreate) -> Result<Repo, sqlx::Error> {
    create_repo_with_active(pool, repo, false).await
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
    repo: &RepoCreate,
    active: bool,
) -> Result<Repo, sqlx::Error> {
    db_fetch_one!(
        pool,
        Repo,
        "INSERT INTO repos (github_id, full_name, owner, name, default_branch, installation_id, private, active)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)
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

/// Bulk version of [`create_repo`] for installation syncs.
/// Falls back to per-row writes only if a batch fails, preserving the old
/// best-effort behavior for malformed or conflicting GitHub rows.
pub async fn upsert_repos(pool: &DbPool, repos: &[RepoCreate]) -> Result<u64, sqlx::Error> {
    upsert_repos_with_active(pool, repos, false).await
}

/// Bulk registration for installation webhooks, which activate repos by default.
pub async fn upsert_repos_from_installation(
    pool: &DbPool,
    repos: &[RepoCreate],
) -> Result<u64, sqlx::Error> {
    upsert_repos_with_active(pool, repos, true).await
}

async fn upsert_repos_with_active(
    pool: &DbPool,
    repos: &[RepoCreate],
    active: bool,
) -> Result<u64, sqlx::Error> {
    let mut total = 0u64;
    for chunk in repos.chunks(500) {
        let mut query = sqlx::QueryBuilder::new(
            "INSERT INTO repos (github_id, full_name, owner, name, default_branch, installation_id, private, active) ",
        );
        query.push_values(chunk, |mut row, repo| {
            row.push_bind(repo.github_id)
                .push_bind(&repo.full_name)
                .push_bind(&repo.owner)
                .push_bind(&repo.name)
                .push_bind(&repo.default_branch)
                .push_bind(repo.installation_id)
                .push_bind(repo.private)
                .push_bind(active);
        });
        query.push(
            " ON CONFLICT(full_name) DO UPDATE SET
               github_id = COALESCE(repos.github_id, excluded.github_id),
               installation_id = excluded.installation_id,
               private = excluded.private,
               active = repos.active OR excluded.active,
               updated_at = CURRENT_TIMESTAMP
             WHERE repos.organization_id = excluded.organization_id
               AND (repos.github_id IS NULL OR repos.github_id = excluded.github_id)",
        );
        match query.build().execute(pool.as_pg()).await {
            Ok(result) => total += result.rows_affected(),
            Err(error) => {
                tracing::warn!(error = %error, "bulk repo upsert failed; retrying rows");
                for repo in chunk {
                    if create_repo_with_active(pool, repo, active).await.is_ok() {
                        total += 1;
                    }
                }
            }
        }
    }
    Ok(total)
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
