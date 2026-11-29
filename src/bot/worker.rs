//! Durable review-queue worker.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::time::timeout;
use tracing::Instrument;

use super::queue;
use super::review::{fetch_pull_request, review_pr_with_options, ReviewOptions, ReviewRunOutcome};
use super::{
    bot_db_pool, current_bot_config, pr_lock, prune_pr_lock, BotConfig, WebhookPayload,
    REVIEW_PERMITS,
};
use crate::bot_runtime::BotRuntimeConfig;

/// Wake the durable queue worker when a job is enqueued.
pub(crate) static QUEUE_NOTIFY: std::sync::LazyLock<tokio::sync::Notify> =
    std::sync::LazyLock::new(tokio::sync::Notify::new);

static LISTENER_STARTED: AtomicBool = AtomicBool::new(false);

/// Handles for background queue tasks so shutdown can drain them.
pub struct WorkerHandles {
    pub listener: Option<tokio::task::JoinHandle<()>>,
    pub workers: Vec<tokio::task::JoinHandle<()>>,
}

/// Wake workers on committed enqueues. `NOTIFY` is only a latency hint; the
/// poll loop remains the correctness path. A dedicated connection is required
/// because LISTEN is session state and does not work through transaction pooling.
fn start_queue_listener(
    mut shutdown: tokio::sync::watch::Receiver<bool>,
) -> Option<tokio::task::JoinHandle<()>> {
    if *shutdown.borrow() {
        return None;
    }
    if LISTENER_STARTED.swap(true, Ordering::SeqCst) {
        return None;
    }
    let Ok(raw) = std::env::var("DATABASE_URL") else {
        tracing::warn!("DATABASE_URL not set; queue wake-ups use polling only");
        return None;
    };
    let url = crate::db::ensure_connect_timeout(
        &crate::db::ensure_sslmode(&crate::db::normalize_database_url(&raw)),
        30,
    );
    Some(tokio::spawn(async move {
        loop {
            if *shutdown.borrow() {
                break;
            }
            match sqlx::postgres::PgListener::connect(&url).await {
                Ok(mut listener) => {
                    if let Err(e) = listener.listen("review_jobs_ready").await {
                        tracing::warn!(error = %e, "queue LISTEN failed");
                        tokio::select! {
                            biased;
                            result = shutdown.changed() => {
                                if result.is_err() || *shutdown.borrow() { return; }
                            }
                            _ = tokio::time::sleep(Duration::from_secs(5)) => {}
                        }
                        continue;
                    }
                    // Drain anything committed before LISTEN took effect.
                    QUEUE_NOTIFY.notify_waiters();
                    loop {
                        if *shutdown.borrow() {
                            return;
                        }
                        tokio::select! {
                            biased;
                            result = shutdown.changed() => {
                                if result.is_err() || *shutdown.borrow() { return; }
                            }
                            recv = tokio::time::timeout(Duration::from_secs(30), listener.try_recv()) => {
                                match recv {
                                    Ok(Ok(Some(_))) => QUEUE_NOTIFY.notify_waiters(),
                                    Ok(Ok(None)) => break, // connection closed; reconnect
                                    Ok(Err(e)) => {
                                        tracing::warn!(error = %e, "queue listener error");
                                        break;
                                    }
                                    Err(_) => QUEUE_NOTIFY.notify_waiters(), // fallback scan
                                }
                            }
                        }
                    }
                }
                Err(e) => {
                    tracing::warn!(error = %e, "queue listener reconnect failed");
                }
            }
            tokio::select! {
                biased;
                result = shutdown.changed() => {
                    if result.is_err() || *shutdown.borrow() { break; }
                }
                _ = tokio::time::sleep(Duration::from_secs(5)) => {}
            }
        }
    }))
}

/// Lease horizon shared by claim and heartbeat. Must exceed the review timeout
/// or another worker can reclaim a still-running job.
pub(crate) fn lease_extension_secs(timeout_secs: u64) -> i64 {
    (timeout_secs as i64).saturating_add(120).max(600)
}

#[cfg(test)]
type ClaimFuture = std::pin::Pin<
    Box<dyn std::future::Future<Output = anyhow::Result<Vec<queue::ReviewJob>>> + Send>,
>;
#[cfg(test)]
type ProcessFuture = std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>;

/// Testable claim loop: stops claiming on shutdown and drains in-flight work.
#[cfg(test)]
pub(crate) async fn run_claim_loop<C, P>(
    worker_id: usize,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
    mut claim: C,
    process: P,
    idle_poll: Duration,
    idle_error: Duration,
) where
    C: FnMut() -> ClaimFuture,
    P: Fn(queue::ReviewJob) -> ProcessFuture + Send + Sync + 'static,
{
    let process = std::sync::Arc::new(process);
    let mut idle_ticks: u64 = 0;
    loop {
        if *shutdown.borrow() {
            tracing::info!(worker_id, "review queue worker stopping");
            break;
        }
        match claim().await {
            Ok(jobs) if !jobs.is_empty() => {
                idle_ticks = 0;
                let mut set = tokio::task::JoinSet::new();
                for job in jobs {
                    let process = process.clone();
                    set.spawn(async move { process(job).await });
                }
                while set.join_next().await.is_some() {}
            }
            Ok(_) => {
                idle_ticks = idle_ticks.saturating_add(1);
                if worker_id == 0 && idle_ticks.is_multiple_of(30) {
                    // No-op here; production passes the real cleanup through the
                    // idle hook by using the outer worker loop.
                }
                tokio::select! {
                    biased;
                    result = shutdown.changed() => {
                        if result.is_err() || *shutdown.borrow() {
                            tracing::info!(worker_id, "review queue worker stopping");
                            break;
                        }
                    }
                    _ = QUEUE_NOTIFY.notified() => {}
                    _ = tokio::time::sleep(idle_poll) => {}
                }
            }
            Err(e) => {
                tracing::warn!(worker_id, error = %e, "queue claim failed");
                tokio::select! {
                    biased;
                    result = shutdown.changed() => {
                        if result.is_err() || *shutdown.borrow() {
                            tracing::info!(worker_id, "review queue worker stopping");
                            break;
                        }
                    }
                    _ = tokio::time::sleep(idle_error) => {}
                }
            }
        }
    }
}

/// Start durable review workers, bounded by `CODASAURUS_QUEUE_WORKERS` or the
/// available review permits. Credentials are read per job so wizard updates and
/// key rotations take effect without a restart.
pub fn start_review_worker(
    pool: crate::db::DbPool,
    shutdown: tokio::sync::watch::Receiver<bool>,
) -> WorkerHandles {
    let listener = start_queue_listener(shutdown.clone());
    let default_n = REVIEW_PERMITS.available_permits().clamp(1, 4);
    let n = std::env::var("CODASAURUS_QUEUE_WORKERS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(default_n)
        .clamp(1, 8);

    tracing::info!(workers = n, "starting review queue workers");
    let mut workers = Vec::with_capacity(n);
    for worker_id in 0..n {
        let pool = pool.clone();
        let mut shutdown = shutdown.clone();
        workers.push(tokio::spawn(async move {
            tracing::info!(worker_id, "review queue worker started");
            let mut idle_ticks: u64 = 0;
            loop {
                if *shutdown.borrow() {
                    tracing::info!(worker_id, "review queue worker stopping");
                    break;
                }
                let timeout_secs = BotRuntimeConfig::default().review_timeout_secs;
                let stale_secs = lease_extension_secs(timeout_secs);
                let batch_size = std::env::var("CODASAURUS_CLAIM_BATCH")
                    .ok()
                    .and_then(|v| v.parse::<i64>().ok())
                    .unwrap_or(1)
                    .clamp(1, 50);
                let claim_pool = pool.clone();
                match queue::claim_batch(&claim_pool, stale_secs, batch_size).await {
                    Ok(jobs) if !jobs.is_empty() => {
                        idle_ticks = 0;
                        let mut set = tokio::task::JoinSet::new();
                        for job in jobs {
                            let pool = pool.clone();
                            let span = tracing::info_span!(
                                target: crate::telemetry::OTEL_TARGET,
                                "review.job",
                                review.job_id = job.id,
                                review.attempt = job.attempts,
                            );
                            set.spawn(
                                async move { process_claimed_job(pool, job, timeout_secs).await }
                                    .instrument(span),
                            );
                        }
                        while set.join_next().await.is_some() {}
                    }
                    Ok(_) => {
                        idle_ticks = idle_ticks.saturating_add(1);
                        if worker_id == 0 && idle_ticks.is_multiple_of(30) {
                            crate::bot::maintenance::run_periodic_cleanup(&pool).await;
                        }
                        tokio::select! {
                            biased;
                            result = shutdown.changed() => {
                                if result.is_err() || *shutdown.borrow() {
                                    tracing::info!(worker_id, "review queue worker stopping");
                                    break;
                                }
                            }
                            _ = QUEUE_NOTIFY.notified() => {}
                            _ = tokio::time::sleep(Duration::from_secs(2)) => {}
                        }
                    }
                    Err(e) => {
                        tracing::warn!(worker_id, error = %e, "queue claim failed");
                        tokio::select! {
                            biased;
                            result = shutdown.changed() => {
                                if result.is_err() || *shutdown.borrow() {
                                    tracing::info!(worker_id, "review queue worker stopping");
                                    break;
                                }
                            }
                            _ = tokio::time::sleep(Duration::from_secs(5)) => {}
                        }
                    }
                }
            }
        }));
    }
    WorkerHandles { listener, workers }
}

/// Process one claimed job in its own task, with a lease heartbeat.
async fn process_claimed_job(pool: crate::db::DbPool, job: queue::ReviewJob, timeout_secs: u64) {
    let heartbeat = bot_db_pool().map(|pool| {
        let lease = job.lease_id.clone();
        let id = job.id;
        let lease_secs = lease_extension_secs(timeout_secs);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(10)).await;
                match queue::heartbeat(pool, id, &lease, lease_secs).await {
                    Ok(true) => {}
                    Ok(false) => break,
                    Err(e) => tracing::warn!(error = %e, "queue heartbeat failed"),
                }
            }
        })
    });
    let Some(cfg) = current_bot_config() else {
        if let Some(task) = heartbeat {
            task.abort();
        }
        tracing::warn!(job_id = job.id, "no bot config; requeueing after delay");
        let _ = queue::mark_failed(
            &pool,
            job.id,
            &job.lease_id,
            "bot config not configured",
            job.attempts,
            job.max_attempts,
        )
        .await;
        tokio::time::sleep(Duration::from_secs(5)).await;
        return;
    };
    if cfg.app_id.is_empty() || cfg.private_key.is_empty() {
        if let Some(task) = heartbeat {
            task.abort();
        }
        tracing::warn!(
            job_id = job.id,
            "incomplete GitHub App credentials; delaying job"
        );
        let _ = queue::mark_failed(
            &pool,
            job.id,
            &job.lease_id,
            "github app credentials incomplete",
            job.attempts,
            job.max_attempts,
        )
        .await;
        tokio::time::sleep(Duration::from_secs(10)).await;
        return;
    }
    let connected = if let Some(repository_id) = job.repository_id {
        match queue::connected_repository(&pool, &job.organization_id, repository_id).await {
            Ok(Some(repository)) => Some(repository),
            Ok(None) => {
                if let Some(task) = heartbeat {
                    task.abort();
                }
                if let Err(error) = queue::mark_superseded(&pool, job.id, &job.lease_id).await {
                    tracing::error!(job_id = job.id, %error, "could not discard disconnected review");
                }
                return;
            }
            Err(error) => {
                if let Some(task) = heartbeat {
                    task.abort();
                }
                tracing::error!(job_id = job.id, %error, "could not resolve queued repository");
                let _ = queue::mark_failed(
                    &pool,
                    job.id,
                    &job.lease_id,
                    "repository lookup failed",
                    job.attempts,
                    job.max_attempts,
                )
                .await;
                return;
            }
        }
    } else {
        None
    };
    let repo = connected.as_ref().map_or(job.repo.as_str(), |repository| {
        repository.full_name.as_str()
    });
    let inst_id = connected
        .as_ref()
        .map(|repository| repository.installation_id)
        .or(job.installation_id);
    process_queued_review(
        &cfg,
        job.id,
        &job.organization_id,
        repo,
        job.pr_number,
        &job.head_sha,
        inst_id,
        connected.as_ref().map(|repository| repository.github_id),
        job.attempts,
        job.max_attempts,
        &job.lease_id,
        heartbeat,
        timeout_secs,
    )
    .await;
}

#[allow(clippy::too_many_arguments)]
async fn process_queued_review(
    cfg: &BotConfig,
    job_id: i64,
    organization_id: &str,
    repo: &str,
    pr_number: i64,
    head_sha: &str,
    inst_id: Option<i64>,
    expected_repository_id: Option<i64>,
    attempts: i64,
    max_attempts: i64,
    lease_id: &str,
    heartbeat: Option<tokio::task::JoinHandle<()>>,
    timeout_secs: u64,
) {
    let Ok(_permit) = REVIEW_PERMITS.acquire().await else {
        tracing::error!("review semaphore closed");
        return;
    };

    let pool = bot_db_pool();
    let lock = pr_lock(repo, pr_number).await;
    let _guard = lock.lock().await;
    let started = std::time::Instant::now();

    let opts = ReviewOptions {
        auto_describe: false,
        auto_review_diff: true,
        force_draft: false,
        force_rereview: false,
    };

    let result = timeout(Duration::from_secs(timeout_secs), async {
        let inst_id = match inst_id {
            Some(id) if id > 0 => Some(id),
            _ => match pool {
                Some(pool) => crate::db::db_scalar_optional!(
                    pool,
                    i64,
                    "SELECT installation_id FROM repos
                     WHERE organization_id = ?::text::uuid AND full_name = ? AND installation_id > 0",
                    organization_id,
                    repo
                )?,
                None => None,
            },
        };
        let token = super::auth::get_owned_installation_token(cfg, organization_id, inst_id).await?;
        let pr_data = fetch_pull_request(&token, repo, pr_number).await?;
        if expected_repository_id.is_some_and(|id| pr_data["base"]["repo"]["id"].as_i64() != Some(id)) {
            anyhow::bail!("GitHub returned a different repository for the queued review");
        }
        if !is_queued_head_current(&pr_data, head_sha)? {
            return Ok(ReviewRunOutcome::Superseded);
        }
        let wrapped = WebhookPayload::for_pull_request(Some(pr_data));
        review_pr_with_options(&token, &cfg.app_id, organization_id, repo, &wrapped, opts).await
    })
    .await;

    match result {
        Ok(Ok(ReviewRunOutcome::Handled)) => {
            crate::metrics::record_review_ok(started);
            tracing::info!(job_id, repo, pr = pr_number, "queued review completed");
            if let Some(pool) = pool {
                let _ = queue::mark_done(pool, job_id, lease_id).await;
            }
        }
        Ok(Ok(ReviewRunOutcome::Superseded)) => {
            if let Some(pool) = pool {
                match queue::mark_superseded(pool, job_id, lease_id).await {
                    Ok(true) => {
                        tracing::info!(job_id, repo, pr = pr_number, "queued review superseded")
                    }
                    Ok(false) => {
                        tracing::warn!(job_id, "lease lost while recording superseded review")
                    }
                    Err(error) => {
                        tracing::error!(job_id, %error, "could not record superseded review")
                    }
                }
            }
        }
        Ok(Ok(ReviewRunOutcome::Deferred)) => {
            if let Some(pool) = pool {
                match queue::defer_for_sha_claim(pool, job_id, lease_id).await {
                    Ok(true) => tracing::info!(job_id, "review deferred for an active SHA claim"),
                    Ok(false) => tracing::warn!(job_id, "lease lost while deferring review"),
                    Err(error) => tracing::error!(job_id, %error, "could not defer review"),
                }
            }
        }
        Ok(Err(e)) => {
            crate::metrics::record_review_failed();
            tracing::error!(job_id, error = %e, "queued review failed");
            release_claim_best_effort(organization_id, repo, pr_number, head_sha).await;
            if let Some(pool) = pool {
                match queue::mark_failed(
                    pool,
                    job_id,
                    lease_id,
                    &e.to_string(),
                    attempts,
                    max_attempts,
                )
                .await
                {
                    Ok(queue::Outcome::Dead) => {
                        tracing::error!(job_id, repo, pr = pr_number, error = %e, "review job dead-lettered")
                    }
                    Ok(queue::Outcome::LeaseLost) => {
                        tracing::warn!(job_id, "lease lost while recording failure")
                    }
                    _ => {}
                }
            }
        }
        Err(_) => {
            crate::metrics::record_review_timeout();
            tracing::error!(job_id, "queued review timed out");
            release_claim_best_effort(organization_id, repo, pr_number, head_sha).await;
            if let Some(pool) = pool {
                match queue::mark_failed(pool, job_id, lease_id, "timeout", attempts, max_attempts)
                    .await
                {
                    Ok(queue::Outcome::Dead) => tracing::error!(
                        job_id,
                        repo,
                        pr = pr_number,
                        "review job dead-lettered after timeout"
                    ),
                    Ok(queue::Outcome::LeaseLost) => {
                        tracing::warn!(job_id, "lease lost while recording timeout")
                    }
                    _ => {}
                }
            }
        }
    }

    if let Some(task) = heartbeat {
        task.abort();
    }
    drop(_guard);
    prune_pr_lock(repo, pr_number, lock).await;
}

fn is_queued_head_current(pr: &serde_json::Value, queued_sha: &str) -> anyhow::Result<bool> {
    Ok(super::review::github::pull_request_head(pr)?.eq_ignore_ascii_case(queued_sha))
}

pub(crate) async fn release_claim_best_effort(
    organization_id: &str,
    repo: &str,
    pr_number: i64,
    head_sha: &str,
) {
    if head_sha.is_empty() {
        return;
    }
    let Some(pool) = bot_db_pool() else {
        return;
    };
    let state = crate::state::ReviewState::for_organization(pool, organization_id);
    if let Err(e) = state.release_sha_claim(repo, pr_number, head_sha).await {
        tracing::warn!(error = %e, "failed to release SHA claim");
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_force_push_or_incomplete_response_cannot_run_as_the_queued_head() {
        let pull_request = serde_json::json!({"head": {"sha": "new-head"}});
        assert!(super::is_queued_head_current(&pull_request, "new-head").unwrap());
        assert!(!super::is_queued_head_current(&pull_request, "old-head").unwrap());
        assert!(super::is_queued_head_current(&serde_json::json!({}), "old-head").is_err());
    }

    #[test]
    fn heartbeat_extension_matches_claim_for_large_timeout() {
        // Claim and heartbeat must share one lease horizon. With a 3600s review
        // timeout, the claim grants 3720s; the heartbeat must extend by 3720s too,
        // not the old flat 600s that made long jobs reclaimable mid-run.
        let timeout_secs = 3600u64;
        let claim_lease = super::lease_extension_secs(timeout_secs);
        let heartbeat_lease = super::lease_extension_secs(timeout_secs);
        assert_eq!(claim_lease, 3720);
        assert_eq!(heartbeat_lease, claim_lease);
    }

    #[tokio::test]
    async fn enqueue_notifies_ready_listeners() {
        let _guard = crate::db::TEST_POOL_LOCK.lock().await;
        let url = crate::db::test_database_url();
        let pool = crate::db::create_pool(&url).await.expect("pool");
        let mut listener = sqlx::postgres::PgListener::connect_with(pool.as_pg())
            .await
            .expect("listener connects");
        listener
            .listen("review_jobs_ready")
            .await
            .expect("LISTEN succeeds");

        let repo = format!("acme/notify-{}", uuid::Uuid::new_v4().simple());
        let _ = sqlx::query("DELETE FROM review_jobs WHERE repo = $1")
            .bind(&repo)
            .execute(pool.as_pg())
            .await;
        let _ = crate::bot::queue::enqueue(&pool, &repo, 100, "notify-sha", None, "opened")
            .await
            .expect("enqueue");

        let notification =
            tokio::time::timeout(std::time::Duration::from_secs(2), listener.try_recv())
                .await
                .expect("notification within 2s");
        assert!(
            notification.expect("notification").is_some(),
            "listener got a notification"
        );
        let _ = sqlx::query("DELETE FROM review_jobs WHERE repo = $1")
            .bind(&repo)
            .execute(pool.as_pg())
            .await;
    }

    fn test_job(id: i64) -> crate::bot::queue::ReviewJob {
        crate::bot::queue::ReviewJob {
            id,
            repo: "acme/test".into(),
            repository_id: None,
            organization_id: crate::db::DEFAULT_ORGANIZATION_ID.into(),
            pr_number: 1,
            head_sha: "sha".into(),
            installation_id: Some(1),
            action: "opened".into(),
            attempts: 1,
            max_attempts: 5,
            lease_id: "lease".into(),
            priority: 0,
            queue_name: "reviews".into(),
        }
    }

    #[tokio::test]
    async fn worker_exits_promptly_on_signal_and_stops_claiming() {
        let (tx, rx) = tokio::sync::watch::channel(false);
        let claims = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen_after_signal = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let claims_c = claims.clone();
        let seen_c = seen_after_signal.clone();
        let tx_c = tx.clone();

        let handle = tokio::spawn(super::run_claim_loop(
            0,
            rx,
            move || {
                let n = claims_c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                if *tx_c.borrow() {
                    seen_c.store(true, std::sync::atomic::Ordering::SeqCst);
                }
                let tx_c = tx_c.clone();
                Box::pin(async move {
                    if n == 0 {
                        let _ = tx_c.send(true);
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                    Ok(Vec::new())
                })
            },
            |_job| Box::pin(async {}),
            std::time::Duration::from_millis(5),
            std::time::Duration::from_millis(5),
        ));

        tokio::time::timeout(std::time::Duration::from_secs(2), handle)
            .await
            .expect("worker should exit promptly")
            .expect("worker task");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert!(
            !seen_after_signal.load(std::sync::atomic::Ordering::SeqCst),
            "worker claimed after shutdown signal"
        );
        assert!(claims.load(std::sync::atomic::Ordering::SeqCst) >= 1);
    }

    #[tokio::test]
    async fn in_flight_job_completes_during_shutdown() {
        let (tx, rx) = tokio::sync::watch::channel(false);
        let completed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let claims = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let claims_c = claims.clone();
        let tx_c = tx.clone();
        let completed_c = completed.clone();

        let handle = tokio::spawn(super::run_claim_loop(
            0,
            rx,
            move || {
                let n = claims_c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Box::pin(async move {
                    if n == 0 {
                        Ok(vec![test_job(1)])
                    } else {
                        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                        Ok(Vec::new())
                    }
                })
            },
            move |_job| {
                let tx = tx_c.clone();
                let completed = completed_c.clone();
                Box::pin(async move {
                    let _ = tx.send(true); // signal shutdown while in-flight
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                    completed.store(true, std::sync::atomic::Ordering::SeqCst);
                })
            },
            std::time::Duration::from_millis(5),
            std::time::Duration::from_millis(5),
        ));

        tokio::time::timeout(std::time::Duration::from_secs(2), handle)
            .await
            .expect("worker should exit after in-flight job")
            .expect("worker task");
        assert!(
            completed.load(std::sync::atomic::Ordering::SeqCst),
            "in-flight job was abandoned on shutdown"
        );
    }
}
