//! Review comment IDs and commit SHA tracking (multi-replica safe leases).

use crate::db::{db_execute, db_scalar_optional, DbPool};
use anyhow::Result;
use std::sync::OnceLock;

/// Lease/stale window must exceed the review timeout or a second worker can
/// reclaim a still-running review (duplicate APPROVE / check runs).
fn stale_claim_secs() -> i64 {
    let timeout = crate::bot_runtime::BotRuntimeConfig::default().review_timeout_secs as i64;
    timeout.saturating_add(120).max(600)
}

fn lease_owner_id() -> &'static str {
    static OWNER: OnceLock<String> = OnceLock::new();
    OWNER.get_or_init(|| uuid::Uuid::new_v4().to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShaClaim {
    Acquired,
    Completed,
    InProgress,
}

pub struct ReviewState {
    pool: DbPool,
}

impl ReviewState {
    pub fn from_pool(pool: &DbPool) -> Self {
        Self { pool: pool.clone() }
    }

    fn comment_key(repo: &str, pr_number: i64, kind: &str) -> String {
        format!("{repo}/{pr_number}:{kind}")
    }

    fn legacy_comment_key(repo: &str, pr_number: i64) -> String {
        format!("{repo}/{pr_number}")
    }

    pub async fn get_comment_id_async(
        &self,
        repo: &str,
        pr_number: i64,
        kind: &str,
    ) -> Result<Option<i64>> {
        let key = Self::comment_key(repo, pr_number, kind);
        let result: Option<i64> = db_scalar_optional!(
            &self.pool,
            i64,
            "SELECT comment_id FROM review_comments WHERE repo_pr = ?",
            &key
        )?;
        if result.is_some() {
            return Ok(result);
        }
        if kind == "walkthrough" {
            let legacy = Self::legacy_comment_key(repo, pr_number);
            let result: Option<i64> = db_scalar_optional!(
                &self.pool,
                i64,
                "SELECT comment_id FROM review_comments WHERE repo_pr = ?",
                &legacy
            )?;
            return Ok(result);
        }
        Ok(None)
    }

    pub async fn set_comment_id_async(
        &self,
        repo: &str,
        pr_number: i64,
        kind: &str,
        comment_id: i64,
    ) -> Result<()> {
        let key = Self::comment_key(repo, pr_number, kind);
        db_execute!(
            &self.pool,
            "INSERT INTO review_comments (repo_pr, comment_id) VALUES (?, ?)
             ON CONFLICT(repo_pr) DO UPDATE SET comment_id = excluded.comment_id",
            &key,
            comment_id
        )?;
        Ok(())
    }

    pub async fn try_claim_sha(&self, repo: &str, pr_number: i64, sha: &str) -> Result<bool> {
        Ok(self.claim_sha(repo, pr_number, sha, false).await? == ShaClaim::Acquired)
    }

    /// Force-claim a completed SHA for a manual re-review.
    pub async fn force_claim_sha(&self, repo: &str, pr_number: i64, sha: &str) -> Result<bool> {
        Ok(self.claim_sha(repo, pr_number, sha, true).await? == ShaClaim::Acquired)
    }

    pub async fn claim_sha(
        &self,
        repo: &str,
        pr_number: i64,
        sha: &str,
        force: bool,
    ) -> Result<ShaClaim> {
        let key = format!("{repo}/{pr_number}");
        let mut tx = self.pool.as_pg().begin().await?;
        let result = sqlx::query(
            "INSERT INTO reviewed_commits (repo_pr, head_sha, status, lease_owner, created_at)
             VALUES ($1, $2, 'in_progress', $3, NOW())
             ON CONFLICT(repo_pr) DO UPDATE SET
                 head_sha = excluded.head_sha, status = excluded.status,
                 lease_owner = excluded.lease_owner, created_at = excluded.created_at
             WHERE reviewed_commits.head_sha <> excluded.head_sha
                OR ($4 AND reviewed_commits.status = 'completed')
                OR (reviewed_commits.status = 'in_progress'
                    AND reviewed_commits.created_at <= NOW() - ($5::bigint * INTERVAL '1 second'))",
        )
        .bind(&key)
        .bind(sha)
        .bind(lease_owner_id())
        .bind(force)
        .bind(stale_claim_secs())
        .execute(&mut *tx)
        .await?;

        let claim = if result.rows_affected() > 0 {
            ShaClaim::Acquired
        } else {
            // The upsert retains its lock on the conflicting row until commit.
            let completed: bool = sqlx::query_scalar(
                "SELECT status = 'completed' FROM reviewed_commits WHERE repo_pr = $1",
            )
            .bind(&key)
            .fetch_one(&mut *tx)
            .await?;
            if completed {
                ShaClaim::Completed
            } else {
                ShaClaim::InProgress
            }
        };
        tx.commit().await?;
        Ok(claim)
    }

    pub async fn set_reviewed_sha_async(
        &self,
        repo: &str,
        pr_number: i64,
        sha: &str,
    ) -> Result<()> {
        self.complete_sha(repo, pr_number, sha, None).await
    }

    pub(crate) async fn complete_sha(
        &self,
        repo: &str,
        pr_number: i64,
        sha: &str,
        published_review_id: Option<i64>,
    ) -> Result<()> {
        let completed: bool = sqlx::query_scalar(
            "WITH completed AS (
                 UPDATE reviewed_commits SET status = 'completed', created_at = NOW()
                 WHERE repo_pr = $1 AND head_sha = $2 AND lease_owner = $3
                 RETURNING 1
             ), cleared AS (
                 DELETE FROM review_github_checks
                 WHERE review_id = $4 AND EXISTS (SELECT FROM completed)
             )
             SELECT EXISTS (SELECT FROM completed)",
        )
        .bind(format!("{repo}/{pr_number}"))
        .bind(sha)
        .bind(lease_owner_id())
        .bind(published_review_id)
        .fetch_one(self.pool.as_pg())
        .await?;
        anyhow::ensure!(completed, "review SHA claim ownership lost");
        Ok(())
    }

    pub async fn release_sha_claim(&self, repo: &str, pr_number: i64, sha: &str) -> Result<()> {
        let key = format!("{repo}/{pr_number}");
        let owner = lease_owner_id();
        sqlx::query(
            "DELETE FROM reviewed_commits
             WHERE repo_pr = $1 AND head_sha = $2 AND status = 'in_progress'
               AND lease_owner = $3",
        )
        .bind(&key)
        .bind(sha)
        .bind(owner)
        .execute(self.pool.as_pg())
        .await?;
        Ok(())
    }
}
