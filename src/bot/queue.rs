//! Durable review job queue (Postgres `FOR UPDATE SKIP LOCKED`).
//!
//! Jobs carry an ownership lease and a `run_at` timestamp. A claim is a single
//! atomic statement; finishing a job is only valid while the lease still
//! matches. This keeps at-least-once execution safe when a worker stalls.

use crate::db::{db_fetch_one, DbPool};
use anyhow::Result;

const QUEUE_NAME: &str = "reviews";

#[derive(Debug, Clone)]
pub struct ReviewJob {
    pub id: i64,
    pub repo: String,
    pub repository_id: Option<i64>,
    pub organization_id: String,
    pub pr_number: i64,
    pub head_sha: String,
    pub installation_id: Option<i64>,
    pub action: String,
    pub attempts: i64,
    pub max_attempts: i64,
    pub lease_id: String,
    pub priority: i16,
    pub queue_name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Scheduled { delay_secs: i64 },
    Dead,
    LeaseLost,
}

pub(crate) struct VerifiedDelivery<'a> {
    pub id: &'a str,
    pub github_id: i64,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum DeliveryOutcome {
    Enqueued(i64),
    Duplicate,
    ConnectionChanged,
}

#[derive(Debug, Clone, Copy)]
pub struct QueueStats {
    pub pending: i64,
    pub running: i64,
    pub failed: i64,
    pub dead: i64,
    pub oldest_ready_age_secs: i64,
}

pub struct NewReviewJob<'a> {
    pub organization_id: &'a str,
    pub repo: &'a str,
    pub pr_number: i64,
    pub head_sha: &'a str,
    pub installation_id: Option<i64>,
    pub action: &'a str,
}

fn default_priority() -> i16 {
    std::env::var("CODASAURUS_QUEUE_DEFAULT_PRIORITY")
        .ok()
        .and_then(|value| value.parse::<i16>().ok())
        .unwrap_or(100)
        .clamp(-100, 100)
}

/// Enqueue (or refresh) a review job for this SHA. Idempotent per (repo, pr, sha).
pub async fn enqueue(
    pool: &DbPool,
    organization_id: &str,
    repo: &str,
    pr_number: i64,
    head_sha: &str,
    installation_id: Option<i64>,
    action: &str,
) -> Result<i64> {
    enqueue_with_priority(
        pool,
        NewReviewJob {
            organization_id,
            repo,
            pr_number,
            head_sha,
            installation_id,
            action,
        },
        default_priority(),
    )
    .await
}

/// Enqueue with an explicit priority (smaller runs first).
pub async fn enqueue_with_priority(
    pool: &DbPool,
    job: NewReviewJob<'_>,
    priority: i16,
) -> Result<i64> {
    let (id, _) = persist_job(pool, job, priority, None).await?;
    id.ok_or_else(|| anyhow::anyhow!("Unconditional enqueue returned no job"))
}

/// Verify the connection, record the delivery and enqueue its work atomically.
pub(crate) async fn enqueue_delivery(
    pool: &DbPool,
    job: NewReviewJob<'_>,
    delivery: VerifiedDelivery<'_>,
) -> Result<DeliveryOutcome> {
    let (job_id, eligible) = persist_job(pool, job, default_priority(), Some(delivery)).await?;
    Ok(match (job_id, eligible) {
        (Some(id), _) => DeliveryOutcome::Enqueued(id),
        (None, true) => DeliveryOutcome::Duplicate,
        (None, false) => DeliveryOutcome::ConnectionChanged,
    })
}

async fn persist_job(
    pool: &DbPool,
    job: NewReviewJob<'_>,
    priority: i16,
    delivery: Option<VerifiedDelivery<'_>>,
) -> Result<(Option<i64>, bool)> {
    let (id, eligible): (Option<i64>, bool) = sqlx::query_as(
        "WITH active_installation AS MATERIALIZED (
            SELECT id, organization_id FROM github_installations
            WHERE organization_id = $9::text::uuid AND id = $4
                AND status = 'active' AND $7::text IS NOT NULL
            FOR SHARE
         ), eligible AS MATERIALIZED (
            SELECT r.id, r.organization_id
            FROM repos r
            JOIN active_installation i ON i.id = r.installation_id
                AND i.organization_id = r.organization_id
            WHERE r.full_name = $1 AND r.github_id = $8 AND r.active
            FOR SHARE OF r
         ), receipt AS (
            INSERT INTO webhook_deliveries (delivery_id, organization_id)
            SELECT $7::text, organization_id FROM eligible WHERE $7::text IS NOT NULL
            ON CONFLICT(delivery_id) DO NOTHING RETURNING organization_id
         ), queued AS (
            INSERT INTO review_jobs (
                repo, pr_number, head_sha, installation_id, action, status, attempts, priority,
                organization_id, repository_id
            )
            SELECT $1, $2, $3, $4, $5, 'pending', 0, $6, $9::text::uuid,
                CASE WHEN $7::text IS NOT NULL THEN (SELECT id FROM eligible)
                     ELSE (
                         SELECT id FROM repos
                         WHERE organization_id = $9::text::uuid AND full_name = $1
                         FOR SHARE
                     )
                END
            WHERE $7::text IS NULL OR EXISTS (SELECT FROM receipt)
            ON CONFLICT (organization_id,
                         (COALESCE('id:' || repository_id::text, 'name:' || repo)),
                         pr_number, head_sha) DO UPDATE SET
                status = CASE WHEN review_jobs.status IN ('failed', 'superseded') THEN 'pending'
                              ELSE review_jobs.status END,
                attempts = CASE WHEN review_jobs.status = 'superseded' THEN 0 ELSE review_jobs.attempts END,
                run_at = CASE WHEN review_jobs.status = 'superseded' THEN NOW() ELSE review_jobs.run_at END,
                installation_id = COALESCE(excluded.installation_id, review_jobs.installation_id),
                action = CASE WHEN review_jobs.status IN ('failed', 'superseded') THEN excluded.action
                              ELSE review_jobs.action END,
                updated_at = NOW()
            RETURNING id
         )
         SELECT (SELECT id FROM queued), EXISTS (SELECT FROM eligible)",
    )
    .bind(job.repo)
    .bind(job.pr_number)
    .bind(job.head_sha)
    .bind(job.installation_id)
    .bind(job.action)
    .bind(priority)
    .bind(delivery.as_ref().map(|delivery| delivery.id))
    .bind(delivery.as_ref().map(|delivery| delivery.github_id))
    .bind(job.organization_id)
    .fetch_one(pool.as_pg())
    .await?;
    if id.is_some() {
        // Wake-up hint only. Polling remains the correctness path.
        let _ = sqlx::query("SELECT pg_notify('review_jobs_ready', '')")
            .execute(pool.as_pg())
            .await;
        crate::metrics::record_queue_enqueued();
    }
    Ok((id, eligible))
}

/// Atomically process up to `limit` due jobs, dead-lettering exhausted attempts.
pub async fn claim_batch(pool: &DbPool, stale_secs: i64, limit: i64) -> Result<Vec<ReviewJob>> {
    let lease_id = uuid::Uuid::new_v4();
    let rows = sqlx::query_as::<
        _,
        (
            i64,
            String,
            Option<i64>,
            i64,
            String,
            Option<i64>,
            String,
            i32,
            i16,
            i32,
            Option<String>,
            bool,
            String,
        ),
    >(
        "WITH picked AS (
           SELECT id, status = 'running' AS reclaimed, attempts >= max_attempts AS exhausted
             FROM review_jobs
            WHERE queue_name = $4
              AND ((status = 'pending' AND run_at <= NOW())
                OR (status = 'failed' AND run_at <= NOW())
                OR (status = 'running'
                    AND (leased_until IS NULL OR leased_until < NOW())))
            ORDER BY priority ASC, run_at ASC, id ASC
            FOR UPDATE SKIP LOCKED
            LIMIT $3
         )
         UPDATE review_jobs SET
           status = CASE WHEN picked.exhausted THEN 'dead' ELSE 'running' END,
           attempts = review_jobs.attempts + CASE WHEN picked.exhausted THEN 0 ELSE 1 END,
           lease_id = CASE WHEN picked.exhausted THEN NULL ELSE $1::uuid END,
           leased_until = CASE WHEN picked.exhausted THEN NULL
                               ELSE NOW() + ($2::bigint * INTERVAL '1 second') END,
           last_error = CASE
               WHEN picked.exhausted AND picked.reclaimed THEN 'lease expired on final attempt'
               WHEN picked.exhausted THEN COALESCE(review_jobs.last_error, 'attempt limit reached')
               ELSE review_jobs.last_error
           END,
           updated_at = NOW()
         FROM picked
         WHERE review_jobs.id = picked.id
         RETURNING review_jobs.id, repo, repository_id, pr_number, head_sha, installation_id, action,
                   attempts, priority, max_attempts, lease_id::text, picked.reclaimed, review_jobs.organization_id::text",
    )
    .bind(lease_id.to_string())
    .bind(stale_secs)
    .bind(limit)
    .bind(QUEUE_NAME)
    .fetch_all(pool.as_pg())
    .await?;

    Ok(rows
        .into_iter()
        .filter_map(
            |(
                id,
                repo,
                repository_id,
                pr_number,
                head_sha,
                installation_id,
                action,
                attempts,
                priority,
                max_attempts,
                lease,
                reclaimed,
                organization_id,
            )| {
                let Some(lease_id) = lease else {
                    crate::metrics::record_queue_dead();
                    return None;
                };
                if reclaimed {
                    crate::metrics::record_queue_reclaim();
                }
                Some(ReviewJob {
                    id,
                    repo,
                    repository_id,
                    organization_id,
                    pr_number,
                    head_sha,
                    installation_id,
                    action,
                    attempts: i64::from(attempts),
                    max_attempts: i64::from(max_attempts),
                    lease_id,
                    priority,
                    queue_name: QUEUE_NAME.to_string(),
                })
            },
        )
        .collect())
}

pub async fn claim_next(pool: &DbPool, stale_secs: i64) -> Result<Option<ReviewJob>> {
    Ok(claim_batch(pool, stale_secs, 1).await?.into_iter().next())
}

#[derive(sqlx::FromRow)]
pub(crate) struct ConnectedRepository {
    pub full_name: String,
    pub github_id: i64,
    pub installation_id: i64,
}

pub(crate) async fn connected_repository(
    pool: &DbPool,
    organization_id: &str,
    repository_id: i64,
) -> Result<Option<ConnectedRepository>, sqlx::Error> {
    sqlx::query_as(
        "SELECT r.full_name, r.github_id, r.installation_id
         FROM repos r JOIN github_installations i
           ON i.organization_id = r.organization_id AND i.id = r.installation_id
         WHERE r.organization_id = $1::text::uuid AND r.id = $2
           AND r.active AND r.github_id > 0 AND i.status = 'active'",
    )
    .bind(organization_id)
    .bind(repository_id)
    .fetch_optional(pool.as_pg())
    .await
}

/// Refresh the lease while a job is running. False means ownership was lost.
pub async fn heartbeat(pool: &DbPool, id: i64, lease_id: &str, lease_secs: i64) -> Result<bool> {
    let n = sqlx::query(
        "UPDATE review_jobs SET leased_until = NOW() + ($3::bigint * INTERVAL '1 second')
          WHERE id = $1 AND lease_id::text = $2 AND status = 'running'",
    )
    .bind(id)
    .bind(lease_id)
    .bind(lease_secs)
    .execute(pool.as_pg())
    .await?
    .rows_affected();
    Ok(n > 0)
}

/// Mark success only if this worker still owns the lease. False means a stale
/// worker tried to overwrite a reclaimed run.
pub async fn mark_done(pool: &DbPool, id: i64, lease_id: &str) -> Result<bool> {
    let recorded = finish_job(pool, id, lease_id, "done").await?;
    if recorded {
        crate::metrics::record_queue_completed();
    }
    Ok(recorded)
}

pub async fn mark_superseded(pool: &DbPool, id: i64, lease_id: &str) -> Result<bool> {
    finish_job(pool, id, lease_id, "superseded").await
}

/// Wait for another worker's SHA claim without charging a review attempt.
pub async fn defer_for_sha_claim(pool: &DbPool, id: i64, lease_id: &str) -> Result<bool> {
    let result = sqlx::query(
        "UPDATE review_jobs SET status = 'pending', attempts = GREATEST(attempts - 1, 0),
             run_at = NOW() + INTERVAL '15 seconds', updated_at = NOW(),
             lease_id = NULL, leased_until = NULL
         WHERE id = $1 AND lease_id::text = $2 AND status = 'running'",
    )
    .bind(id)
    .bind(lease_id)
    .execute(pool.as_pg())
    .await?;
    Ok(result.rows_affected() == 1)
}

async fn finish_job(pool: &DbPool, id: i64, lease_id: &str, status: &str) -> Result<bool> {
    let n = sqlx::query(
        "UPDATE review_jobs SET status = $3, updated_at = NOW(), last_error = NULL,
           lease_id = NULL, leased_until = NULL
          WHERE id = $1 AND lease_id::text = $2 AND status = 'running'",
    )
    .bind(id)
    .bind(lease_id)
    .bind(status)
    .execute(pool.as_pg())
    .await?
    .rows_affected();
    Ok(n > 0)
}

/// Record a failure with exponential backoff and jitter, or dead-letter it.
pub async fn mark_failed(
    pool: &DbPool,
    id: i64,
    lease_id: &str,
    err: &str,
    attempts: i64,
    max_attempts: i64,
) -> Result<Outcome> {
    let msg: String = err.chars().take(500).collect();
    if attempts >= max_attempts {
        let n = sqlx::query(
            "UPDATE review_jobs SET status = 'dead', updated_at = NOW(), last_error = $1,
               lease_id = NULL, leased_until = NULL
             WHERE id = $2 AND lease_id::text = $3 AND status = 'running'",
        )
        .bind(&msg)
        .bind(id)
        .bind(lease_id)
        .execute(pool.as_pg())
        .await?
        .rows_affected();
        if n > 0 {
            crate::metrics::record_queue_dead();
            return Ok(Outcome::Dead);
        }
        return Ok(Outcome::LeaseLost);
    }
    let base = 2_i64.pow(attempts.min(10) as u32).min(3600);
    let jitter = ((id % 41) - 20) as f64 / 100.0;
    let delay_secs = ((base as f64) * (1.0 + jitter)).round().max(1.0) as i64;
    let n = sqlx::query(
        "UPDATE review_jobs SET status = 'failed', updated_at = NOW(), last_error = $1,
           run_at = NOW() + ($2::bigint * INTERVAL '1 second'),
           lease_id = NULL, leased_until = NULL
         WHERE id = $3 AND lease_id::text = $4 AND status = 'running'",
    )
    .bind(&msg)
    .bind(delay_secs)
    .bind(id)
    .bind(lease_id)
    .execute(pool.as_pg())
    .await?
    .rows_affected();
    if n == 0 {
        return Ok(Outcome::LeaseLost);
    }
    crate::metrics::record_queue_retry();
    Ok(Outcome::Scheduled { delay_secs })
}

/// Schedule a review at a future time (cron-like use from the CLI).
pub async fn schedule_review(
    pool: &DbPool,
    organization_id: &str,
    repo: &str,
    pr_number: i64,
    head_sha: &str,
    run_at: chrono::DateTime<chrono::Utc>,
    priority: i16,
) -> Result<i64> {
    let row: (i64,) = db_fetch_one!(
        pool,
        (i64,),
        "INSERT INTO review_jobs (repo, pr_number, head_sha, action, status, attempts, priority, run_at, organization_id, repository_id)
         SELECT incoming.repo, incoming.pr_number, incoming.sha, 'scheduled', 'pending', 0,
                incoming.priority, incoming.run_at, incoming.organization_id,
                (SELECT id FROM repos WHERE organization_id = incoming.organization_id
                     AND full_name = incoming.repo FOR SHARE)
         FROM (VALUES (?::text, ?::bigint, ?::text, ?::smallint, ?::timestamptz, ?::text::uuid))
              AS incoming(repo, pr_number, sha, priority, run_at, organization_id)
         ON CONFLICT (organization_id,
                      (COALESCE('id:' || repository_id::text, 'name:' || repo)),
                      pr_number, head_sha) DO UPDATE SET
           run_at = excluded.run_at,
           priority = excluded.priority,
           -- An explicit schedule must run even if this SHA was already reviewed;
           -- leave an in-flight run alone.
           status = CASE WHEN review_jobs.status = 'running' THEN 'running' ELSE 'pending' END,
           attempts = CASE WHEN review_jobs.status = 'running' THEN review_jobs.attempts ELSE 0 END,
           lease_id = CASE WHEN review_jobs.status = 'running' THEN review_jobs.lease_id ELSE NULL END,
           leased_until = CASE WHEN review_jobs.status = 'running' THEN review_jobs.leased_until ELSE NULL END,
           last_error = CASE WHEN review_jobs.status = 'running' THEN review_jobs.last_error ELSE NULL END,
           updated_at = NOW()
         RETURNING id",
        repo,
        pr_number,
        head_sha,
        priority,
        run_at,
        organization_id
    )?;
    Ok(row.0)
}

/// Put a dead job back in the queue for an operator-driven retry.
pub async fn replay_dead_job(pool: &DbPool, organization_id: &str, id: i64) -> Result<bool> {
    let n = sqlx::query(
        "UPDATE review_jobs SET status = 'pending', attempts = 0, run_at = NOW(),
           last_error = NULL, updated_at = NOW()
         WHERE id = $1 AND status = 'dead' AND organization_id = $2::text::uuid",
    )
    .bind(id)
    .bind(organization_id)
    .execute(pool.as_pg())
    .await?
    .rows_affected();
    Ok(n > 0)
}

/// Runnable backlog used by webhook admission control. History (`done`, `dead`,
/// `superseded`) and jobs scheduled in the future are deliberately excluded.
const RUNNABLE_DEPTH_SQL: &str = "SELECT COUNT(*)::bigint FROM review_jobs
 WHERE queue_name = $1
   AND (status = 'running'
        OR (status IN ('pending', 'failed') AND run_at <= NOW()))";

/// Count runnable work for ingress backpressure. The existing partial indexes
/// (`idx_review_jobs_ready`, `idx_review_jobs_running_updated`) keep this cheap
/// even when the table holds a large finished-job history.
pub async fn runnable_depth(pool: &DbPool) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(RUNNABLE_DEPTH_SQL)
        .bind(QUEUE_NAME)
        .fetch_one(pool.as_pg())
        .await
}

pub async fn queue_depth(pool: &DbPool) -> Result<QueueStats, sqlx::Error> {
    let row: (i64, i64, i64, i64, Option<i64>) = sqlx::query_as(
        "SELECT
           COUNT(*) FILTER (WHERE status = 'pending'),
           COUNT(*) FILTER (WHERE status = 'running'),
           COUNT(*) FILTER (WHERE status = 'failed'),
           COUNT(*) FILTER (WHERE status = 'dead'),
           MAX(EXTRACT(EPOCH FROM (NOW() - run_at))::bigint) FILTER (WHERE status IN ('pending', 'failed'))
         FROM review_jobs WHERE queue_name = $1",
    )
    .bind(QUEUE_NAME)
    .fetch_one(pool.as_pg())
    .await?;
    Ok(QueueStats {
        pending: row.0,
        running: row.1,
        failed: row.2,
        dead: row.3,
        oldest_ready_age_secs: row.4.unwrap_or(0).max(0),
    })
}

#[cfg(test)]
mod admission_tests {
    use super::*;
    use sqlx::Row;

    #[tokio::test]
    async fn runnable_depth_counts_only_due_and_running_jobs() {
        let _guard = crate::db::TEST_POOL_LOCK.lock().await;
        let pool = crate::db::create_pool(&crate::db::test_database_url())
            .await
            .unwrap();
        let unique = uuid::Uuid::new_v4().simple().to_string();
        let baseline = runnable_depth(&pool).await.unwrap();
        let rows = [
            ("pending", -60_i64),
            ("pending", 3_600),
            ("failed", -60),
            ("failed", 3_600),
            ("running", 3_600),
            ("done", -60),
            ("dead", -60),
            ("superseded", -60),
        ];
        for (i, (status, offset)) in rows.iter().enumerate() {
            sqlx::query(
                "INSERT INTO review_jobs (repo, pr_number, head_sha, status, queue_name, run_at, organization_id)
                 VALUES ($1, $2, $3, $4, 'reviews', NOW() + ($5 * INTERVAL '1 second'), $6::text::uuid)",
            )
            .bind(format!("fixture/depth-{unique}-{i}"))
            .bind(i as i64 + 1)
            .bind(format!("sha-{unique}-{i}"))
            .bind(*status)
            .bind(*offset)
            .bind(crate::db::DEFAULT_ORGANIZATION_ID)
            .execute(pool.as_pg())
            .await
            .unwrap();
        }
        assert_eq!(runnable_depth(&pool).await.unwrap(), baseline + 3);

        sqlx::query("DELETE FROM review_jobs WHERE repo LIKE $1")
            .bind(format!("fixture/depth-{unique}-%"))
            .execute(pool.as_pg())
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn runnable_depth_query_does_not_seq_scan_populated_table() {
        let _guard = crate::db::TEST_POOL_LOCK.lock().await;
        let pool = crate::db::create_pool(&crate::db::test_database_url())
            .await
            .unwrap();
        let unique = uuid::Uuid::new_v4().simple().to_string();
        sqlx::query(
            "INSERT INTO review_jobs (repo, pr_number, head_sha, status, queue_name, run_at, organization_id)
             SELECT $1 || '-' || g, g, $2 || '-' || g,
                    CASE WHEN g <= 25 THEN 'pending'
                         WHEN g <= 50 THEN 'failed'
                         WHEN g <= 75 THEN 'running' ELSE 'done' END,
                    'reviews',
                    CASE WHEN g > 75 THEN NOW() + INTERVAL '1 day'
                         ELSE NOW() - INTERVAL '1 minute' END,
                    $3::text::uuid
             FROM generate_series(1, 10000) g",
        )
        .bind(format!("fixture/depth-bulk-{unique}"))
        .bind(&unique)
        .bind(crate::db::DEFAULT_ORGANIZATION_ID)
        .execute(pool.as_pg())
        .await
        .unwrap();
        sqlx::query("ANALYZE review_jobs")
            .execute(pool.as_pg())
            .await
            .unwrap();

        let plan: Vec<String> = sqlx::query(&format!("EXPLAIN {RUNNABLE_DEPTH_SQL}"))
            .bind(QUEUE_NAME)
            .fetch_all(pool.as_pg())
            .await
            .unwrap()
            .iter()
            .map(|row| row.get::<String, _>(0))
            .collect();
        let plan = plan.join("\n");
        assert!(!plan.contains("Seq Scan"), "depth query plan: {plan}");
        assert!(plan.contains("idx_review_jobs"), "depth query plan: {plan}");

        sqlx::query("DELETE FROM review_jobs WHERE repo LIKE $1")
            .bind(format!("fixture/depth-bulk-{unique}-%"))
            .execute(pool.as_pg())
            .await
            .unwrap();
        sqlx::query("ANALYZE review_jobs")
            .execute(pool.as_pg())
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn a_queued_repository_keeps_its_identity_through_a_rename_and_name_reuse() {
        let _guard = crate::db::TEST_POOL_LOCK.lock().await;
        let pool = crate::db::create_pool(&crate::db::test_database_url())
            .await
            .unwrap();
        let unique = uuid::Uuid::new_v4();
        let github_id = (unique.as_u128() & (i64::MAX as u128 - 1)) as i64;
        let original_name = format!("fixture/repository-{unique}");
        let renamed = format!("fixture/renamed-{unique}");
        let org = crate::db::DEFAULT_ORGANIZATION_ID;
        let installation = github_id;
        assert!(
            crate::db::installations::claim_for_organization(&pool, org, installation)
                .await
                .unwrap()
        );

        let mut connection = crate::db::RepoCreate {
            github_id: Some(github_id),
            full_name: original_name.clone(),
            owner: "fixture".into(),
            name: format!("repository-{unique}"),
            default_branch: None,
            installation_id: installation,
            private: true,
        };
        let original = crate::db::repos::create_repo(&pool, org, &connection)
            .await
            .unwrap();
        assert!(
            crate::db::repos::update_repo(&pool, org, original.id, None, Some(true), None)
                .await
                .unwrap()
        );
        let receipt = uuid::Uuid::new_v4().to_string();
        let DeliveryOutcome::Enqueued(job) = enqueue_delivery(
            &pool,
            NewReviewJob {
                organization_id: org,
                repo: &original_name,
                pr_number: 7,
                head_sha: "same-sha",
                installation_id: Some(installation),
                action: "opened",
            },
            VerifiedDelivery {
                id: &receipt,
                github_id,
            },
        )
        .await
        .unwrap() else {
            panic!("verified review was not enqueued")
        };
        sqlx::query("UPDATE repos SET full_name = $2 WHERE id = $1")
            .bind(original.id)
            .bind(&renamed)
            .execute(pool.as_pg())
            .await
            .unwrap();

        let target = connected_repository(&pool, org, original.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(target.full_name, renamed);
        assert_eq!(target.github_id, github_id);
        let same_job = enqueue(
            &pool,
            org,
            &renamed,
            7,
            "same-sha",
            Some(installation),
            "opened",
        )
        .await
        .unwrap();
        assert_eq!(same_job, job);
        let rescheduled =
            schedule_review(&pool, org, &renamed, 7, "same-sha", chrono::Utc::now(), 1)
                .await
                .unwrap();
        assert_eq!(rescheduled, job);

        connection.github_id = Some(github_id + 1);
        let replacement = crate::db::repos::create_repo(&pool, org, &connection)
            .await
            .unwrap();
        let replacement_job = enqueue(
            &pool,
            org,
            &original_name,
            7,
            "same-sha",
            Some(installation),
            "opened",
        )
        .await
        .unwrap();
        assert_ne!(replacement_job, job);
        assert!(crate::db::repos::delete_repo(&pool, org, replacement.id)
            .await
            .unwrap());
        let row: (i64, String) =
            sqlx::query_as("SELECT repository_id, repo FROM review_jobs WHERE id = $1")
                .bind(job)
                .fetch_one(pool.as_pg())
                .await
                .unwrap();
        assert_eq!(row, (original.id, original_name));
        assert!(crate::db::repos::delete_repo(&pool, org, original.id)
            .await
            .unwrap());
        let remains: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT FROM review_jobs WHERE id = $1)")
                .bind(job)
                .fetch_one(pool.as_pg())
                .await
                .unwrap();
        assert!(!remains);
        sqlx::query("DELETE FROM webhook_deliveries WHERE delivery_id = $1")
            .bind(&receipt)
            .execute(pool.as_pg())
            .await
            .unwrap();
        sqlx::query("DELETE FROM github_installations WHERE id = $1")
            .bind(installation)
            .execute(pool.as_pg())
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn pause_during_delivery_does_not_consume_receipt_or_enqueue() {
        let _guard = crate::db::TEST_POOL_LOCK.lock().await;
        let pool = crate::db::create_pool(&crate::db::test_database_url())
            .await
            .unwrap();
        let unique = uuid::Uuid::new_v4();
        let github_id = (unique.as_u128() & i64::MAX as u128) as i64;
        let installation_id = github_id;
        assert!(crate::db::installations::claim_for_organization(
            &pool,
            crate::db::DEFAULT_ORGANIZATION_ID,
            installation_id,
        )
        .await
        .unwrap());
        let repo = crate::db::repos::create_repo(
            &pool,
            crate::db::DEFAULT_ORGANIZATION_ID,
            &crate::db::RepoCreate {
                github_id: Some(github_id),
                full_name: format!("fixture/{unique}"),
                owner: "fixture".into(),
                name: unique.to_string(),
                default_branch: None,
                installation_id,
                private: true,
            },
        )
        .await
        .unwrap();
        let org = crate::db::DEFAULT_ORGANIZATION_ID;
        let enable = || crate::db::repos::update_repo(&pool, org, repo.id, None, Some(true), None);
        assert!(enable().await.unwrap());

        let mut pause = pool.as_pg().begin().await.unwrap();
        sqlx::query("UPDATE repos SET active = FALSE WHERE id = $1")
            .bind(repo.id)
            .execute(&mut *pause)
            .await
            .unwrap();
        let delivery_id = unique.to_string();
        let deliver = || {
            enqueue_delivery(
                &pool,
                NewReviewJob {
                    organization_id: org,
                    repo: &repo.full_name,
                    pr_number: 1,
                    head_sha: "test-sha",
                    installation_id: Some(installation_id),
                    action: "opened",
                },
                VerifiedDelivery {
                    id: &delivery_id,
                    github_id,
                },
            )
        };
        let delivery = deliver();
        tokio::pin!(delivery);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(100), &mut delivery)
                .await
                .is_err()
        );
        pause.commit().await.unwrap();
        assert_eq!(delivery.await.unwrap(), DeliveryOutcome::ConnectionChanged);
        let queued: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT FROM review_jobs WHERE repo = $1)")
                .bind(&repo.full_name)
                .fetch_one(pool.as_pg())
                .await
                .unwrap();
        assert!(!queued);

        assert!(enable().await.unwrap());
        assert!(matches!(
            deliver().await.unwrap(),
            DeliveryOutcome::Enqueued(_)
        ));
        assert_eq!(deliver().await.unwrap(), DeliveryOutcome::Duplicate);
        assert!(crate::db::repos::delete_repo(&pool, org, repo.id)
            .await
            .unwrap());
        sqlx::query("DELETE FROM webhook_deliveries WHERE delivery_id = $1")
            .bind(&delivery_id)
            .execute(pool.as_pg())
            .await
            .unwrap();
        sqlx::query("DELETE FROM github_installations WHERE id = $1")
            .bind(installation_id)
            .execute(pool.as_pg())
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn heartbeat_extends_lease_by_requested_horizon() {
        let _guard = crate::db::TEST_POOL_LOCK.lock().await;
        let pool = crate::db::create_pool(&crate::db::test_database_url())
            .await
            .unwrap();
        let repo = format!("acme/lease-{}", uuid::Uuid::new_v4().simple());
        let _ = sqlx::query("DELETE FROM review_jobs WHERE repo = $1")
            .bind(&repo)
            .execute(pool.as_pg())
            .await;

        let job_id = enqueue(
            &pool,
            crate::db::DEFAULT_ORGANIZATION_ID,
            &repo,
            7,
            "sha-lease",
            None,
            "opened",
        )
        .await
        .unwrap();
        let claimed = claim_batch(&pool, 600, 1).await.unwrap();
        let job = claimed
            .iter()
            .find(|job| job.id == job_id)
            .expect("job claimed");

        let ok = heartbeat(&pool, job.id, &job.lease_id, 3720).await.unwrap();
        assert!(ok, "heartbeat should own the lease");

        let remaining_secs: i64 = sqlx::query_scalar(
            "SELECT GREATEST(0, EXTRACT(EPOCH FROM (leased_until - NOW()))::bigint)
             FROM review_jobs WHERE id = $1",
        )
        .bind(job.id)
        .fetch_one(pool.as_pg())
        .await
        .unwrap();

        assert!(
            remaining_secs > 3600,
            "heartbeat should extend by requested horizon, got {remaining_secs}s"
        );
        assert!(
            remaining_secs < 3800,
            "heartbeat horizon unexpectedly large: {remaining_secs}s"
        );

        let _ = sqlx::query("DELETE FROM review_jobs WHERE repo = $1")
            .bind(&repo)
            .execute(pool.as_pg())
            .await;
    }
}
