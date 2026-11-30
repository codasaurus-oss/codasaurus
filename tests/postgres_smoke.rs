//! Postgres smoke: migrations, queue claim, users/sessions.
//!
//! Requires `CODASAURUS_TEST_DATABASE_URL` pointing to a dedicated disposable database.

mod common;

use codasaurus::bot::queue::{self, Outcome};
use codasaurus::db;
use std::sync::LazyLock;

static TEST_SERIAL: LazyLock<tokio::sync::Mutex<()>> =
    LazyLock::new(|| tokio::sync::Mutex::new(()));

fn pg_url() -> String {
    common::database_url()
}

#[tokio::test]
async fn queue_recovers_null_leases_and_reports_lost_leases() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = db::create_pool(&pg_url()).await.expect("pool");
    let _ = sqlx::query("DELETE FROM review_jobs")
        .execute(pool.as_pg())
        .await;

    let repo = format!("acme/lease-null-{}", uuid::Uuid::new_v4().simple());
    let id = queue::enqueue(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        &repo,
        92,
        "nulllease",
        None,
        "opened",
    )
    .await
    .expect("enqueue");
    sqlx::query("UPDATE review_jobs SET status = 'running', lease_id = NULL, leased_until = NULL WHERE id = $1")
        .bind(id)
        .execute(pool.as_pg())
        .await
        .expect("simulate pre-v28 running row");
    let job = queue::claim_next(&pool, 600)
        .await
        .expect("reclaim")
        .expect("job");
    assert_eq!(job.id, id);

    assert_eq!(
        queue::mark_failed(&pool, id, "not-the-lease", "boom", 1, 5)
            .await
            .expect("mark_failed"),
        Outcome::LeaseLost
    );
    let _ = sqlx::query("DELETE FROM review_jobs WHERE repo = $1")
        .bind(&repo)
        .execute(pool.as_pg())
        .await;
}

#[tokio::test]
async fn reclaimed_review_waits_for_the_original_sha_claim_to_expire() {
    use codasaurus::state::{ReviewState, ShaClaim};

    let _guard = TEST_SERIAL.lock().await;
    let pool = db::create_pool(&pg_url()).await.unwrap();
    let state = ReviewState::for_organization(&pool, db::DEFAULT_ORGANIZATION_ID);
    let repo = format!("acme/claim-recovery-{}", uuid::Uuid::new_v4().simple());
    let sha = "claim-recovery";
    let id = queue::enqueue_with_priority(
        &pool,
        queue::NewReviewJob {
            organization_id: db::DEFAULT_ORGANIZATION_ID,
            repo: &repo,
            pr_number: 1,
            head_sha: sha,
            installation_id: None,
            action: "opened",
        },
        -100,
    )
    .await
    .unwrap();
    let first = queue::claim_next(&pool, 600).await.unwrap().unwrap();
    assert_eq!(first.id, id);
    assert!(state.try_claim_sha(&repo, 1, sha).await.unwrap());
    sqlx::query("UPDATE reviewed_commits SET lease_owner = 'crashed-replica' WHERE repo_pr = $1")
        .bind(format!("{repo}/1"))
        .execute(pool.as_pg())
        .await
        .unwrap();
    assert!(state.set_reviewed_sha_async(&repo, 1, sha).await.is_err());
    state.release_sha_claim(&repo, 1, sha).await.unwrap();

    sqlx::query("UPDATE review_jobs SET leased_until = NOW() - INTERVAL '1 second' WHERE id = $1")
        .bind(id)
        .execute(pool.as_pg())
        .await
        .unwrap();
    let reclaimed = queue::claim_next(&pool, 600).await.unwrap().unwrap();
    assert_eq!(reclaimed.id, id);
    assert_eq!(reclaimed.attempts, 2);
    assert_eq!(
        state.claim_sha(&repo, 1, sha, false).await.unwrap(),
        ShaClaim::InProgress
    );
    assert!(!queue::defer_for_sha_claim(&pool, id, &first.lease_id)
        .await
        .unwrap());
    assert!(queue::defer_for_sha_claim(&pool, id, &reclaimed.lease_id)
        .await
        .unwrap());
    assert!(queue::claim_next(&pool, 600).await.unwrap().is_none());

    sqlx::query(
        "UPDATE reviewed_commits SET created_at = NOW() - INTERVAL '1 day' WHERE repo_pr = $1",
    )
    .bind(format!("{repo}/1"))
    .execute(pool.as_pg())
    .await
    .unwrap();
    sqlx::query("UPDATE review_jobs SET run_at = NOW() WHERE id = $1")
        .bind(id)
        .execute(pool.as_pg())
        .await
        .unwrap();
    let retry = queue::claim_next(&pool, 600).await.unwrap().unwrap();
    assert_eq!(retry.id, id);
    assert_eq!(retry.attempts, 2);
    assert!(state.try_claim_sha(&repo, 1, sha).await.unwrap());
    state.set_reviewed_sha_async(&repo, 1, sha).await.unwrap();
    assert!(queue::mark_done(&pool, id, &retry.lease_id).await.unwrap());
}

#[tokio::test]
async fn queue_dead_letters_an_expired_final_attempt() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = db::create_pool(&pg_url()).await.unwrap();
    let repo = format!("acme/final-lease-{}", uuid::Uuid::new_v4().simple());
    let id = queue::enqueue_with_priority(
        &pool,
        queue::NewReviewJob {
            organization_id: db::DEFAULT_ORGANIZATION_ID,
            repo: &repo,
            pr_number: 1,
            head_sha: "final-lease",
            installation_id: None,
            action: "opened",
        },
        -100,
    )
    .await
    .unwrap();
    sqlx::query("UPDATE review_jobs SET max_attempts = 1 WHERE id = $1")
        .bind(id)
        .execute(pool.as_pg())
        .await
        .unwrap();
    let claimed = queue::claim_next(&pool, 600).await.unwrap().unwrap();
    assert_eq!(claimed.id, id);
    assert_eq!(claimed.attempts, 1);

    sqlx::query("UPDATE review_jobs SET leased_until = NOW() - INTERVAL '1 second' WHERE id = $1")
        .bind(id)
        .execute(pool.as_pg())
        .await
        .unwrap();
    let jobs = queue::claim_batch(&pool, 600, 1).await.unwrap();
    assert!(jobs.is_empty());

    let (status, attempts, cleared_lease, error): (String, i32, bool, Option<String>) =
        sqlx::query_as(
            "SELECT status, attempts, lease_id IS NULL AND leased_until IS NULL, last_error
             FROM review_jobs WHERE id = $1",
        )
        .bind(id)
        .fetch_one(pool.as_pg())
        .await
        .unwrap();
    assert_eq!(status, "dead");
    assert_eq!(attempts, 1);
    assert!(cleared_lease);
    assert_eq!(error.as_deref(), Some("lease expired on final attempt"));
    assert!(!queue::mark_done(&pool, id, &claimed.lease_id)
        .await
        .unwrap());
    assert!(
        queue::replay_dead_job(&pool, db::DEFAULT_ORGANIZATION_ID, id)
            .await
            .unwrap()
    );
    let retried = queue::claim_next(&pool, 600).await.unwrap().unwrap();
    assert_eq!(retried.id, id);
    assert_eq!(retried.attempts, 1);
    assert_ne!(retried.lease_id, claimed.lease_id);

    sqlx::query("DELETE FROM review_jobs WHERE id = $1")
        .bind(id)
        .execute(pool.as_pg())
        .await
        .unwrap();
}

#[tokio::test]
async fn a_superseded_review_releases_its_lease_and_can_be_enqueued_if_the_sha_returns() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = db::create_pool(&pg_url()).await.expect("pool");
    let repo = format!("acme/superseded-{}", uuid::Uuid::new_v4().simple());
    let id = queue::enqueue_with_priority(
        &pool,
        queue::NewReviewJob {
            organization_id: db::DEFAULT_ORGANIZATION_ID,
            repo: &repo,
            pr_number: 1,
            head_sha: "old-head",
            installation_id: None,
            action: "opened",
        },
        -100,
    )
    .await
    .unwrap();
    let lease = uuid::Uuid::new_v4().to_string();
    sqlx::query("UPDATE review_jobs SET status = 'running', lease_id = $2::text::uuid, attempts = 2 WHERE id = $1")
        .bind(id)
        .bind(&lease)
        .execute(pool.as_pg())
        .await
        .unwrap();

    assert!(!queue::mark_superseded(&pool, id, "stale-worker")
        .await
        .unwrap());
    assert!(queue::mark_superseded(&pool, id, &lease).await.unwrap());
    let row: (String, Option<String>) =
        sqlx::query_as("SELECT status, lease_id::text FROM review_jobs WHERE id = $1")
            .bind(id)
            .fetch_one(pool.as_pg())
            .await
            .unwrap();
    assert_eq!(row, ("superseded".to_owned(), None));

    assert_eq!(
        queue::enqueue(
            &pool,
            db::DEFAULT_ORGANIZATION_ID,
            &repo,
            1,
            "old-head",
            None,
            "synchronize"
        )
        .await
        .unwrap(),
        id
    );
    let queued: (String, i32, String) =
        sqlx::query_as("SELECT status, attempts, action FROM review_jobs WHERE id = $1")
            .bind(id)
            .fetch_one(pool.as_pg())
            .await
            .unwrap();
    assert_eq!(queued, ("pending".to_owned(), 0, "synchronize".to_owned()));
    sqlx::query("DELETE FROM review_jobs WHERE id = $1")
        .bind(id)
        .execute(pool.as_pg())
        .await
        .unwrap();
}

#[tokio::test]
async fn schedule_review_repends_finished_job() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = db::create_pool(&pg_url()).await.expect("pool");
    let _ = sqlx::query("DELETE FROM review_jobs")
        .execute(pool.as_pg())
        .await;

    let repo = format!("acme/schedule-{}", uuid::Uuid::new_v4().simple());
    let id = queue::enqueue(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        &repo,
        5,
        "sched",
        None,
        "opened",
    )
    .await
    .expect("enqueue");
    let job = queue::claim_next(&pool, 600)
        .await
        .expect("claim")
        .expect("job");
    assert!(queue::mark_done(&pool, id, &job.lease_id)
        .await
        .expect("done"));

    let when = chrono::Utc::now() + chrono::Duration::seconds(1);
    let scheduled = queue::schedule_review(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        &repo,
        5,
        "sched",
        when,
        7,
    )
    .await
    .expect("schedule");
    assert_eq!(scheduled, id);

    let (status, priority): (String, i16) =
        sqlx::query_as("SELECT status, priority FROM review_jobs WHERE id = $1")
            .bind(id)
            .fetch_one(pool.as_pg())
            .await
            .expect("row");
    assert_eq!(status, "pending");
    assert_eq!(priority, 7);
    assert!(
        queue::claim_next(&pool, 600)
            .await
            .expect("claim")
            .is_none(),
        "scheduled job must not run before run_at"
    );

    let _ = sqlx::query("DELETE FROM review_jobs WHERE repo = $1")
        .bind(&repo)
        .execute(pool.as_pg())
        .await;
}

#[tokio::test]
async fn migration_v27_adds_lease_and_scheduling_columns() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = db::create_pool(&pg_url())
        .await
        .expect("postgres create_pool / migrations");
    let _ = sqlx::query("DELETE FROM review_jobs")
        .execute(pool.as_pg())
        .await;

    let repo = format!("acme/schema-{}", uuid::Uuid::new_v4().simple());
    let id = queue::enqueue(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        &repo,
        77,
        "schemasha",
        None,
        "opened",
    )
    .await
    .expect("enqueue");
    let row: (
        chrono::DateTime<chrono::Utc>,
        chrono::DateTime<chrono::Utc>,
        i16,
        String,
        i32,
    ) = sqlx::query_as(
        "SELECT created_at, run_at, priority, queue_name, max_attempts
               FROM review_jobs WHERE id = $1",
    )
    .bind(id)
    .fetch_one(pool.as_pg())
    .await
    .expect("new columns exist");
    assert_eq!(row.0, row.1, "run_at backfilled from created_at");
    assert_eq!(row.2, 100);
    assert_eq!(row.3, "reviews");
    assert_eq!(row.4, 5);

    db::migrations::run_migrations(pool.as_pg())
        .await
        .expect("idempotent migrations");
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM review_jobs WHERE id = $1")
        .bind(id)
        .fetch_one(pool.as_pg())
        .await
        .expect("count");
    assert_eq!(count, 1);

    let _ = sqlx::query("DELETE FROM review_jobs WHERE repo = $1")
        .bind(&repo)
        .execute(pool.as_pg())
        .await;
}

#[tokio::test]
async fn queue_lease_backoff_and_dead_letter() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = db::create_pool(&pg_url()).await.expect("pool");
    let _ = sqlx::query("DELETE FROM review_jobs")
        .execute(pool.as_pg())
        .await;
    let repo = format!("acme/lease-{}", uuid::Uuid::new_v4().simple());
    let id = queue::enqueue(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        &repo,
        91,
        "leasesha",
        None,
        "opened",
    )
    .await
    .expect("enqueue");

    let first = queue::claim_next(&pool, 600)
        .await
        .expect("claim")
        .expect("job");
    assert_eq!(first.id, id);
    assert!(queue::claim_next(&pool, 600)
        .await
        .expect("claim")
        .is_none());

    sqlx::query("UPDATE review_jobs SET leased_until = NOW() - INTERVAL '1 second' WHERE id = $1")
        .bind(id)
        .execute(pool.as_pg())
        .await
        .expect("expire lease");
    let second = queue::claim_next(&pool, 600)
        .await
        .expect("reclaim")
        .expect("job");
    assert_ne!(first.lease_id, second.lease_id);
    assert!(
        !queue::mark_done(&pool, id, &first.lease_id)
            .await
            .expect("stale done"),
        "stale lease must not mark done"
    );
    let status: String = sqlx::query_scalar("SELECT status FROM review_jobs WHERE id = $1")
        .bind(id)
        .fetch_one(pool.as_pg())
        .await
        .expect("status");
    assert_eq!(status, "running");

    let outcome = queue::mark_failed(&pool, id, &second.lease_id, "rate limited", 1, 5)
        .await
        .expect("mark_failed");
    assert!(matches!(outcome, Outcome::Scheduled { delay_secs } if delay_secs >= 1));
    let run_at_future: bool =
        sqlx::query_scalar("SELECT run_at > NOW() FROM review_jobs WHERE id = $1")
            .bind(id)
            .fetch_one(pool.as_pg())
            .await
            .expect("run_at");
    assert!(run_at_future, "retry must be scheduled into the future");

    sqlx::query("UPDATE review_jobs SET run_at = NOW() WHERE id = $1")
        .bind(id)
        .execute(pool.as_pg())
        .await
        .expect("make retry due");
    let third = queue::claim_next(&pool, 600)
        .await
        .expect("claim after retry")
        .expect("job");
    let outcome = queue::mark_failed(&pool, id, &third.lease_id, "still failing", 5, 5)
        .await
        .expect("dead letter");
    assert_eq!(outcome, Outcome::Dead);
    assert!(
        queue::replay_dead_job(&pool, db::DEFAULT_ORGANIZATION_ID, id)
            .await
            .expect("replay")
    );
    let status: String = sqlx::query_scalar("SELECT status FROM review_jobs WHERE id = $1")
        .bind(id)
        .fetch_one(pool.as_pg())
        .await
        .expect("status");
    assert_eq!(status, "pending");

    let _ = sqlx::query("DELETE FROM review_jobs WHERE repo = $1")
        .bind(&repo)
        .execute(pool.as_pg())
        .await;
}

#[tokio::test]
async fn postgres_migrations_enqueue_and_claim() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = db::create_pool(&pg_url())
        .await
        .expect("postgres create_pool / migrations");

    pool.ping().await.expect("ping");

    let repo = format!("acme/demo-{}", uuid::Uuid::new_v4().simple());
    let id = queue::enqueue(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        &repo,
        42,
        "deadbeef",
        Some(1),
        "opened",
    )
    .await
    .expect("enqueue");
    assert!(id > 0);

    let job = queue::claim_next(&pool, 600)
        .await
        .expect("claim")
        .expect("expected a job");
    assert_eq!(job.repo, repo);
    assert_eq!(job.pr_number, 42);

    queue::mark_done(&pool, job.id, &job.lease_id)
        .await
        .expect("mark_done");

    let email = format!(
        "pg-smoke-{}@example.com",
        chrono::Utc::now().timestamp_millis()
    );
    let user = db::users::create_user(&pool, &email, "test-pass-123!", "owner")
        .await
        .expect("create_user");
    assert_eq!(user.email, email);
    let token = db::sessions::create_session(&pool, &user.email)
        .await
        .expect("session");
    assert_eq!(token.len(), 64);

    let _ = sqlx::query("DELETE FROM review_jobs WHERE repo = $1")
        .bind(&repo)
        .execute(pool.as_pg())
        .await;
}

async fn sync_github_repositories(
    pool: &db::DbPool,
    repos: &[db::models::RepoCreate],
) -> Result<u64, sqlx::Error> {
    let started_at = postgres_clock(pool).await;
    db::repos::upsert_repos(pool, db::DEFAULT_ORGANIZATION_ID, repos, started_at).await
}

async fn postgres_clock(pool: &db::DbPool) -> chrono::DateTime<chrono::Utc> {
    sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(pool.as_pg())
        .await
        .unwrap()
}

#[tokio::test]
async fn bulk_repo_upsert_preserves_repository_identity_and_local_config() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = db::create_pool(&pg_url()).await.expect("pool");
    let suffix = uuid::Uuid::new_v4().simple();
    let first_github_id = (uuid::Uuid::new_v4().as_u128() & 0x7fff_ffff_ffff_ffff) as i64;
    let second_github_id = (uuid::Uuid::new_v4().as_u128() & 0x7fff_ffff_ffff_ffff) as i64;
    let third_github_id = (uuid::Uuid::new_v4().as_u128() & 0x7fff_ffff_ffff_ffff) as i64;
    let existing_name = format!("acme/bulk-existing-{suffix}");
    let new_name = format!("acme/bulk-new-{suffix}");
    let existing = db::repos::create_repo(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        &db::models::RepoCreate {
            github_id: Some(first_github_id),
            full_name: existing_name.clone(),
            owner: "acme".into(),
            name: format!("bulk-existing-{suffix}"),
            default_branch: Some("main".into()),
            installation_id: 1,
            private: false,
        },
    )
    .await
    .expect("create existing repo");
    let config = r#"{"checks":{"secrets":false}}"#;
    db::repos::update_repo(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        existing.id,
        Some(config),
        Some(true),
        None,
    )
    .await
    .expect("configure existing repo");

    let affected = sync_github_repositories(
        &pool,
        &[
            db::models::RepoCreate {
                github_id: Some(second_github_id),
                full_name: existing_name.clone(),
                owner: "acme".into(),
                name: format!("bulk-existing-{suffix}"),
                default_branch: None,
                installation_id: 3,
                private: true,
            },
            db::models::RepoCreate {
                github_id: Some(third_github_id),
                full_name: new_name.clone(),
                owner: "acme".into(),
                name: format!("bulk-new-{suffix}"),
                default_branch: Some("trunk".into()),
                installation_id: 3,
                private: false,
            },
        ],
    )
    .await
    .expect("bulk upsert");
    assert_eq!(affected, 1);

    let updated = db::repos::get_organization_repo_by_full_name(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        &existing_name,
    )
    .await
    .expect("lookup updated repo")
    .expect("updated repo");
    assert_eq!(updated.github_id, Some(first_github_id));
    assert_eq!(updated.installation_id, 1);
    assert!(!updated.private);
    assert!(updated.active);
    assert_eq!(updated.default_branch.as_deref(), Some("main"));
    assert_eq!(updated.config_json.as_deref(), Some(config));

    let legitimate_sync = db::repos::create_repo(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        &db::models::RepoCreate {
            github_id: Some(first_github_id),
            full_name: existing_name.clone(),
            owner: "acme".into(),
            name: format!("bulk-existing-{suffix}"),
            default_branch: None,
            installation_id: 3,
            private: true,
        },
    )
    .await
    .expect("sync the same repository from its new installation");
    assert_eq!(legitimate_sync.id, existing.id);
    assert_eq!(legitimate_sync.installation_id, 3);
    assert!(legitimate_sync.private);
    assert!(legitimate_sync.active);
    assert_eq!(legitimate_sync.config_json.as_deref(), Some(config));

    let inserted = db::repos::get_organization_repo_by_full_name(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        &new_name,
    )
    .await
    .expect("lookup inserted repo")
    .expect("inserted repo");
    assert!(!inserted.active);

    db::repos::delete_repo(&pool, db::DEFAULT_ORGANIZATION_ID, updated.id)
        .await
        .expect("cleanup");
    db::repos::delete_repo(&pool, db::DEFAULT_ORGANIZATION_ID, inserted.id)
        .await
        .expect("cleanup");
}

#[tokio::test]
async fn repository_sync_preserves_review_history_across_a_github_rename() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = db::create_pool(&pg_url()).await.expect("pool");
    let distinct_id = || (uuid::Uuid::new_v4().as_u128() & i64::MAX as u128) as i64;
    let installation_id = distinct_id();
    let other_installation = distinct_id();
    for id in [installation_id, other_installation] {
        assert!(
            db::installations::claim_for_organization(&pool, db::DEFAULT_ORGANIZATION_ID, id)
                .await
                .unwrap()
        );
    }

    let github_id = distinct_id();
    let suffix = uuid::Uuid::new_v4().simple();
    let repo = |name: &str, github_id: i64, installation_id: i64| db::models::RepoCreate {
        github_id: Some(github_id),
        full_name: format!("acme/{name}-{suffix}"),
        owner: "acme".into(),
        name: format!("{name}-{suffix}"),
        default_branch: Some("main".into()),
        installation_id,
        private: false,
    };
    let old = repo("old", github_id, installation_id);
    let original = db::repos::create_repo(&pool, db::DEFAULT_ORGANIZATION_ID, &old)
        .await
        .unwrap();
    let config = r#"{"checks":{"secrets":false}}"#;
    db::repos::update_repo(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        original.id,
        Some(config),
        None,
        Some("local-branch"),
    )
    .await
    .unwrap();
    let review = db::reviews::create_review(
        &pool,
        &db::models::ReviewCreate {
            repo_id: original.id,
            pr_number: 7,
            pr_title: None,
            pr_author: None,
            pr_base_branch: None,
            pr_head_branch: None,
            pr_head_sha: Some("rename-fixture".into()),
        },
    )
    .await
    .unwrap();

    let wrong_installation = repo("new", github_id, other_installation);
    assert_eq!(
        sync_github_repositories(&pool, &[wrong_installation])
            .await
            .unwrap(),
        0
    );
    let occupied = repo("taken", distinct_id(), installation_id);
    assert_eq!(
        sync_github_repositories(&pool, &[occupied]).await.unwrap(),
        1
    );
    let conflicting_rename = repo("taken", github_id, installation_id);
    assert_eq!(
        sync_github_repositories(&pool, &[conflicting_rename])
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        db::repos::get_organization_repo(&pool, db::DEFAULT_ORGANIZATION_ID, original.id)
            .await
            .unwrap()
            .unwrap()
            .full_name,
        old.full_name
    );

    let renamed = repo("new", github_id, installation_id);
    let replacement = repo("old", distinct_id(), installation_id);
    let batch = [replacement, renamed];
    assert_eq!(sync_github_repositories(&pool, &batch).await.unwrap(), 2);
    assert_eq!(sync_github_repositories(&pool, &batch).await.unwrap(), 2);
    let current = db::repos::get_organization_repo(&pool, db::DEFAULT_ORGANIZATION_ID, original.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(current.full_name, batch[1].full_name);
    assert_eq!(current.name, batch[1].name);
    assert_eq!(current.github_id, Some(github_id));
    assert_eq!(current.config_json.as_deref(), Some(config));
    assert_eq!(current.default_branch.as_deref(), Some("local-branch"));
    assert!(!current.active);
    let reused = db::repos::get_organization_repo_by_full_name(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        &old.full_name,
    )
    .await
    .unwrap()
    .unwrap();
    assert_ne!(reused.id, original.id);
    assert_eq!(reused.github_id, batch[0].github_id);

    let history = sqlx::query_scalar::<_, i64>("SELECT repo_id FROM reviews WHERE id = $1")
        .bind(review.id)
        .fetch_one(pool.as_pg())
        .await
        .unwrap();
    assert_eq!(history, current.id);
}

#[tokio::test]
async fn repository_transfer_stays_in_the_workspace_and_ignores_old_repository_locations() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = db::create_pool(&pg_url()).await.unwrap();
    let distinct_id = || (uuid::Uuid::new_v4().as_u128() & i64::MAX as u128) as i64;
    let source = distinct_id();
    let destination = distinct_id();
    let external = distinct_id();
    for id in [source, destination] {
        assert!(
            db::installations::claim_for_organization(&pool, db::DEFAULT_ORGANIZATION_ID, id)
                .await
                .unwrap()
        );
    }
    let other: String = sqlx::query_scalar(
        "INSERT INTO organizations (slug, name) VALUES ($1, 'Transfer fixture') RETURNING id::text",
    )
    .bind(format!("transfer-{external}"))
    .fetch_one(pool.as_pg())
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO github_installations (id, organization_id) VALUES ($1, $2::text::uuid)",
    )
    .bind(external)
    .bind(&other)
    .execute(pool.as_pg())
    .await
    .unwrap();

    let github_id = distinct_id();
    let name = format!("transferred-{github_id}");
    let listing = |owner: &str, installation_id: i64| db::models::RepoCreate {
        github_id: Some(github_id),
        full_name: format!("{owner}/{name}"),
        owner: owner.into(),
        name: name.clone(),
        default_branch: Some("main".into()),
        installation_id,
        private: true,
    };
    let before = listing("source", source);
    let original = db::repos::create_repo(&pool, db::DEFAULT_ORGANIZATION_ID, &before)
        .await
        .unwrap();
    let policy = r#"{"checks":{"secrets":false}}"#;
    db::repos::update_repo(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        original.id,
        Some(policy),
        None,
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        sync_github_repositories(&pool, &[listing("external", external)])
            .await
            .unwrap(),
        0
    );
    let stale_sync = postgres_clock(&pool).await;
    let after = listing("destination", destination);
    assert_eq!(
        sync_github_repositories(&pool, std::slice::from_ref(&after))
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        db::repos::upsert_repos(
            &pool,
            db::DEFAULT_ORGANIZATION_ID,
            std::slice::from_ref(&before),
            stale_sync
        )
        .await
        .unwrap(),
        0
    );
    assert_eq!(
        db::repos::upsert_repos_from_installation(&pool, db::DEFAULT_ORGANIZATION_ID, &[before])
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        sync_github_repositories(&pool, std::slice::from_ref(&after))
            .await
            .unwrap(),
        1
    );

    assert!(
        !db::repos::get_organization_repo(&pool, db::DEFAULT_ORGANIZATION_ID, original.id)
            .await
            .unwrap()
            .unwrap()
            .active
    );
    db::repos::update_repo(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        original.id,
        None,
        Some(true),
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        db::installations::deactivate_detached_repositories(&pool, source, &[github_id])
            .await
            .unwrap(),
        0
    );
    let repo = db::repos::get_organization_repo(&pool, db::DEFAULT_ORGANIZATION_ID, original.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(repo.full_name, after.full_name);
    assert_eq!(repo.owner, after.owner);
    assert_eq!(repo.github_id, Some(github_id));
    assert_eq!(repo.installation_id, destination);
    assert_eq!(repo.config_json.as_deref(), Some(policy));
    assert!(repo.active);
}

#[tokio::test]
async fn bulk_installation_upsert_activates_new_repos() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = db::create_pool(&pg_url()).await.expect("pool");
    let suffix = uuid::Uuid::new_v4().simple();
    let full_name = format!("acme/installed-{suffix}");
    let installation_id = (uuid::Uuid::new_v4().as_u128() & i64::MAX as u128) as i64;
    assert!(db::installations::claim_for_organization(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        installation_id
    )
    .await
    .unwrap());
    assert!(db::installations::claim_for_organization(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        installation_id
    )
    .await
    .unwrap());
    let affected = db::repos::upsert_repos_from_installation(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        &[db::models::RepoCreate {
            github_id: Some((uuid::Uuid::new_v4().as_u128() & 0x7fff_ffff_ffff_ffff) as i64),
            full_name: full_name.clone(),
            owner: "acme".into(),
            name: format!("installed-{suffix}"),
            default_branch: Some("main".into()),
            installation_id,
            private: false,
        }],
    )
    .await
    .expect("installation upsert");
    assert_eq!(affected, 1);

    let repo = db::repos::get_organization_repo_by_full_name(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        &full_name,
    )
    .await
    .expect("lookup repo")
    .expect("repo");
    assert!(repo.active);
    assert_eq!(
        db::installations::deactivate_detached_repositories(&pool, installation_id, &[])
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        db::installations::deactivate_detached_repositories(
            &pool,
            installation_id,
            &[repo.github_id.unwrap()],
        )
        .await
        .unwrap(),
        1
    );
    assert!(
        !db::repos::get_organization_repo(&pool, db::DEFAULT_ORGANIZATION_ID, repo.id)
            .await
            .unwrap()
            .unwrap()
            .active
    );
    db::repos::delete_repo(&pool, db::DEFAULT_ORGANIZATION_ID, repo.id)
        .await
        .expect("cleanup");
}

#[tokio::test]
async fn installation_claim_cannot_replace_the_existing_organization() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = db::create_pool(&pg_url()).await.expect("pool");
    let installation_id = (uuid::Uuid::new_v4().as_u128() & i64::MAX as u128) as i64;
    let other: String = sqlx::query_scalar(
        "INSERT INTO organizations (slug, name) VALUES ($1, 'Installation fixture') RETURNING id::text",
    )
    .bind(format!("installation-{installation_id}"))
    .fetch_one(pool.as_pg())
    .await.unwrap();
    sqlx::query(
        "INSERT INTO github_installations (id, organization_id) VALUES ($1, $2::text::uuid)",
    )
    .bind(installation_id)
    .bind(&other)
    .execute(pool.as_pg())
    .await
    .unwrap();

    assert!(!db::installations::claim_for_organization(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        installation_id
    )
    .await
    .unwrap());
    let owner: String =
        sqlx::query_scalar("SELECT organization_id::text FROM github_installations WHERE id = $1")
            .bind(installation_id)
            .fetch_one(pool.as_pg())
            .await
            .unwrap();
    assert_eq!(owner, other);
    // A legacy row can reference an installation owned by a different
    // workspace. A signed detach must still leave that row alone.
    let github_id = (uuid::Uuid::new_v4().as_u128() & i64::MAX as u128) as i64;
    let name = format!("mismatched-{github_id}");
    let repo_id: i64 = sqlx::query_scalar(
        "INSERT INTO repos (organization_id, github_id, full_name, owner, name, installation_id, active)
         VALUES ($1::text::uuid, $2, 'acme/' || $3, 'acme', $3, $4, TRUE) RETURNING id",
    )
    .bind(db::DEFAULT_ORGANIZATION_ID)
    .bind(github_id)
    .bind(name)
    .bind(installation_id)
    .fetch_one(pool.as_pg())
    .await
    .unwrap();
    assert_eq!(
        db::installations::deactivate_detached_repositories(&pool, installation_id, &[github_id])
            .await
            .unwrap(),
        0
    );
    assert!(
        db::repos::get_organization_repo(&pool, db::DEFAULT_ORGANIZATION_ID, repo_id)
            .await
            .unwrap()
            .unwrap()
            .active
    );
    db::repos::delete_repo(&pool, db::DEFAULT_ORGANIZATION_ID, repo_id)
        .await
        .unwrap();
}

#[tokio::test]
async fn config_snapshot_reads_only_requested_keys() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = db::create_pool(&pg_url()).await.expect("pool");
    let suffix = uuid::Uuid::new_v4().simple();
    let first = format!("test_config_first_{suffix}");
    let second = format!("test_config_second_{suffix}");
    db::config::set_configs(&pool, &[(&first, "one"), (&second, "two")])
        .await
        .expect("set configs");

    let values = db::config::get_configs(&pool, &[&first, &second])
        .await
        .expect("read configs");
    assert_eq!(values.get(&first).map(String::as_str), Some("one"));
    assert_eq!(values.get(&second).map(String::as_str), Some("two"));
    assert_eq!(values.len(), 2);

    db::config::delete_configs(&pool, &[&first, &second])
        .await
        .expect("cleanup");
}

#[tokio::test]
async fn baseline_batch_persists_all_changed_files() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = db::create_pool(&pg_url()).await.expect("pool");
    let repo = format!("acme/baseline-{}", uuid::Uuid::new_v4().simple());
    let pr_number = 42;
    let first = std::collections::HashSet::from([1usize, 3]);
    let second = std::collections::HashSet::from([2usize]);

    codasaurus::baseline::save_pr_diff_lines_batch(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        &repo,
        pr_number,
        &[("src/first.rs", &first), ("src/second.rs", &second)],
    )
    .await
    .expect("save baseline batch");

    let rows: Vec<(String, i32)> = sqlx::query_as(
        "SELECT file_path, line FROM pr_diff_lines
         WHERE repo_full_name = $1 AND pr_number = $2
         ORDER BY file_path, line",
    )
    .bind(&repo)
    .bind(pr_number)
    .fetch_all(pool.as_pg())
    .await
    .expect("baseline rows");
    assert_eq!(
        rows,
        vec![
            ("src/first.rs".into(), 1),
            ("src/first.rs".into(), 3),
            ("src/second.rs".into(), 2),
        ]
    );
    codasaurus::baseline::clear_pr_diff_lines(&pool, &repo, pr_number)
        .await
        .expect("clear baseline");
}

#[tokio::test]
async fn index_batch_replaces_files_and_removes_stale_edges() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = db::create_pool(&pg_url()).await.expect("pool");
    let repo = format!("acme/index-{}", uuid::Uuid::new_v4().simple());
    let other_workspace: String = sqlx::query_scalar(
        "INSERT INTO organizations (slug, name) VALUES ($1, 'Index workspace') RETURNING id::text",
    )
    .bind(format!("index-{}", uuid::Uuid::new_v4().simple()))
    .fetch_one(pool.as_pg())
    .await
    .expect("other workspace");
    use codasaurus::index::extract::{ExtractedEdge, ExtractedSymbol, FileIndex};
    use codasaurus::index::store;

    let files = vec![
        FileIndex {
            file_path: "src/a.rs".into(),
            symbols: vec![ExtractedSymbol {
                name: "old".into(),
                kind: "function".into(),
                signature: None,
                line: 1,
            }],
            edges: vec![ExtractedEdge {
                from_symbol: "old".into(),
                to_symbol: "entry".into(),
                edge_kind: "CALLS".into(),
            }],
        },
        FileIndex {
            file_path: "src/b.rs".into(),
            symbols: vec![ExtractedSymbol {
                name: "entry".into(),
                kind: "function".into(),
                signature: None,
                line: 2,
            }],
            edges: vec![],
        },
    ];
    store::replace_files_index(&pool, db::DEFAULT_ORGANIZATION_ID, &repo, &files)
        .await
        .expect("replace index batch");
    assert!(store::index_status(&pool, &other_workspace, &repo)
        .await
        .is_none());
    store::replace_files_index(&pool, &other_workspace, &repo, &files)
        .await
        .expect("index the same keys in another workspace");

    let symbols = store::symbols_in_files(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        &repo,
        &["src/a.rs".into(), "src/b.rs".into()],
    )
    .await
    .expect("symbols batch");
    assert_eq!(symbols.len(), 2);
    let callers = store::callers_of_many(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        &repo,
        &["entry".to_string()],
    )
    .await
    .expect("callers batch");
    assert_eq!(callers.len(), 1);
    assert_eq!(callers[0].0, "old");

    store::replace_files_index(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        &repo,
        &[FileIndex {
            file_path: "src/a.rs".into(),
            symbols: vec![],
            edges: vec![],
        }],
    )
    .await
    .expect("replace emptied file");
    let callers = store::callers_of_many(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        &repo,
        &["entry".to_string()],
    )
    .await
    .expect("callers after replacement");
    assert!(callers.is_empty());
    let other_callers = store::callers_of_many(&pool, &other_workspace, &repo, &["entry".into()])
        .await
        .expect("other workspace callers");
    assert_eq!(other_callers.len(), 1);
    assert_eq!(other_callers[0].0, "old");

    sqlx::query("DELETE FROM repo_symbols WHERE repo_full_name = $1")
        .bind(&repo)
        .execute(pool.as_pg())
        .await
        .expect("cleanup symbols");
    sqlx::query("DELETE FROM repo_edges WHERE repo_full_name = $1")
        .bind(&repo)
        .execute(pool.as_pg())
        .await
        .expect("cleanup edges");
    sqlx::query("DELETE FROM index_status WHERE repo_full_name = $1")
        .bind(&repo)
        .execute(pool.as_pg())
        .await
        .expect("cleanup status");
}

#[tokio::test]
async fn index_replacement_removes_incoming_edges_to_removed_symbols() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = db::create_pool(&pg_url()).await.expect("pool");
    let repo = format!("acme/index-incoming-{}", uuid::Uuid::new_v4().simple());
    use codasaurus::index::extract::{ExtractedEdge, ExtractedSymbol, FileIndex};
    use codasaurus::index::store;

    let files = vec![
        FileIndex {
            file_path: "src/a.rs".into(),
            symbols: vec![ExtractedSymbol {
                name: "entry".into(),
                kind: "function".into(),
                signature: None,
                line: 1,
            }],
            edges: vec![],
        },
        FileIndex {
            file_path: "src/b.rs".into(),
            symbols: vec![ExtractedSymbol {
                name: "caller".into(),
                kind: "function".into(),
                signature: None,
                line: 1,
            }],
            edges: vec![ExtractedEdge {
                from_symbol: "caller".into(),
                to_symbol: "entry".into(),
                edge_kind: "CALLS".into(),
            }],
        },
    ];
    store::replace_files_index(&pool, db::DEFAULT_ORGANIZATION_ID, &repo, &files)
        .await
        .expect("replace index batch");
    assert_eq!(
        store::callers_of_many(
            &pool,
            db::DEFAULT_ORGANIZATION_ID,
            &repo,
            &["entry".to_string()]
        )
        .await
        .expect("callers before replacement")
        .len(),
        1
    );

    store::replace_files_index(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        &repo,
        &[FileIndex {
            file_path: "src/a.rs".into(),
            symbols: vec![],
            edges: vec![],
        }],
    )
    .await
    .expect("replace removed symbol");
    assert!(store::callers_of_many(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        &repo,
        &["entry".to_string()]
    )
    .await
    .expect("callers after replacement")
    .is_empty());

    sqlx::query("DELETE FROM repo_symbols WHERE repo_full_name = $1")
        .bind(&repo)
        .execute(pool.as_pg())
        .await
        .expect("cleanup symbols");
    sqlx::query("DELETE FROM repo_edges WHERE repo_full_name = $1")
        .bind(&repo)
        .execute(pool.as_pg())
        .await
        .expect("cleanup edges");
    sqlx::query("DELETE FROM index_status WHERE repo_full_name = $1")
        .bind(&repo)
        .execute(pool.as_pg())
        .await
        .expect("cleanup status");
}

#[tokio::test]
async fn semantic_reindex_removes_embeddings_for_removed_symbols() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = db::create_pool(&pg_url()).await.expect("pool");
    let has_embeddings: bool =
        sqlx::query_scalar("SELECT to_regclass('repo_symbol_embeddings') IS NOT NULL")
            .fetch_one(pool.as_pg())
            .await
            .expect("embedding table probe");
    if !has_embeddings {
        tracing::warn!("pgvector unavailable; semantic embedding cleanup test not applicable");
        return;
    }

    let repo = format!("acme/index-embedding-{}", uuid::Uuid::new_v4().simple());
    let file_path = "src/removed.py";
    let other_workspace: String = sqlx::query_scalar(
        "INSERT INTO organizations (slug, name) VALUES ($1, 'Embedding workspace') RETURNING id::text",
    )
    .bind(format!("embedding-{}", uuid::Uuid::new_v4().simple()))
    .fetch_one(pool.as_pg())
    .await
    .expect("other workspace");
    sqlx::query(
        "INSERT INTO repo_symbol_embeddings
            (organization_id, repo_full_name, file_path, symbol_name, line, content_hash, embedding, model)
         SELECT id, $1, $2, 'removed', 1, 'hash', array_fill(0::real, ARRAY[1536])::vector, 'test'
         FROM organizations WHERE id IN ($3::text::uuid, $4::text::uuid)",
    )
    .bind(&repo)
    .bind(file_path)
    .bind(db::DEFAULT_ORGANIZATION_ID)
    .bind(&other_workspace)
    .execute(pool.as_pg())
    .await
    .expect("insert stale embedding");

    let llm_cfg = codasaurus::llm::LlmConfig {
        api_key: String::new(),
        model: String::new(),
        text_model: String::new(),
        max_tokens: 0,
        temperature: 0.0,
        base_url: String::new(),
        embedding_model: String::new(),
    };
    let files = vec![codasaurus::index::extract::FileIndex {
        file_path: file_path.into(),
        symbols: vec![],
        edges: vec![],
    }];
    codasaurus::index::semantic::reindex_repo_embeddings(
        &pool,
        &llm_cfg,
        db::DEFAULT_ORGANIZATION_ID,
        &repo,
        &files,
    )
    .await
    .expect("semantic reindex");

    let remaining: Vec<String> = sqlx::query_scalar(
        "SELECT organization_id::text FROM repo_symbol_embeddings
         WHERE repo_full_name = $1 AND file_path = $2",
    )
    .bind(&repo)
    .bind(file_path)
    .fetch_all(pool.as_pg())
    .await
    .expect("remaining embeddings");
    assert_eq!(remaining, [other_workspace]);

    sqlx::query("DELETE FROM repo_symbol_embeddings WHERE repo_full_name = $1")
        .bind(&repo)
        .execute(pool.as_pg())
        .await
        .expect("cleanup embeddings");
}

#[tokio::test]
async fn recent_maintainer_dismissals_are_ordered_by_recency() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = db::create_pool(&pg_url()).await.expect("pool");
    let suffix = uuid::Uuid::new_v4().simple();
    let repo = format!("acme/learning-recent-{suffix}");
    let old_detector = format!("a-old-{suffix}");
    let new_detector = format!("z-new-{suffix}");
    for (fingerprint, detector, message, age) in [
        ("old", old_detector.as_str(), "old noise", "2 days"),
        ("new", new_detector.as_str(), "new noise", "1 hour"),
    ] {
        sqlx::query(
            "INSERT INTO dismissed_findings
                (fingerprint, repo_full_name, detector, file, line, message, dismissed_at, is_maintainer, organization_id)
             VALUES ($1, $2, $3, '', 0, $4, NOW() - $5::interval, TRUE, $6::text::uuid)",
        )
        .bind(fingerprint)
        .bind(&repo)
        .bind(detector)
        .bind(message)
        .bind(age)
        .bind(db::DEFAULT_ORGANIZATION_ID)
        .execute(pool.as_pg())
        .await
        .expect("insert dismissal");
    }

    let store = codasaurus::learning::store::LearningStore::for_organization(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
    );
    let rows = store
        .recent_maintainer_dismissals(Some(&repo), i64::MAX)
        .await
        .expect("recent dismissals");
    let fixture_detectors: Vec<_> = rows
        .iter()
        .map(|(detector, _)| detector)
        .filter(|detector| **detector == new_detector || **detector == old_detector)
        .collect();
    assert_eq!(fixture_detectors, [&new_detector, &old_detector]);

    sqlx::query("DELETE FROM dismissed_findings WHERE repo_full_name = $1")
        .bind(&repo)
        .execute(pool.as_pg())
        .await
        .expect("cleanup dismissals");
}

#[tokio::test]
async fn latest_completed_findings_ignore_newer_pending_reviews() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = db::create_pool(&pg_url()).await.expect("pool");
    let suffix = uuid::Uuid::new_v4().simple();
    let full_name = format!("acme/prior-{suffix}");
    let repo = db::repos::create_repo(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        &db::models::RepoCreate {
            github_id: Some((uuid::Uuid::new_v4().as_u128() & 0x7fff_ffff_ffff_ffff) as i64),
            full_name: full_name.clone(),
            owner: "acme".into(),
            name: format!("prior-{suffix}"),
            default_branch: Some("main".into()),
            installation_id: 1,
            private: false,
        },
    )
    .await
    .expect("repo");
    let create_review = |sha: String| db::models::ReviewCreate {
        repo_id: repo.id,
        pr_number: 9,
        pr_title: None,
        pr_author: None,
        pr_base_branch: None,
        pr_head_branch: None,
        pr_head_sha: Some(sha),
    };
    let finding = |review_id: i64, message: &str| db::models::FindingCreate {
        review_id,
        fingerprint: Some(format!("{review_id}:{message}")),
        file_path: "src/main.rs".into(),
        line_start: None,
        line_end: None,
        column_start: None,
        column_end: None,
        severity: "warning".into(),
        detector: "test".into(),
        rule_id: None,
        message: message.into(),
        suggested_fix: None,
        code_snippet: None,
        context: None,
        category: None,
        confidence: Some(4),
        judge_rationale: Some("grounded".into()),
    };
    let _ = db::reviews::record_completed_review(
        &pool,
        &create_review(format!("done-{suffix}")),
        &serde_json::json!({}),
        false,
        |id| vec![finding(id, "completed")],
    )
    .await
    .expect("completed review");
    let pending = db::reviews::create_review(&pool, &create_review(format!("pending-{suffix}")))
        .await
        .expect("pending review");
    db::reviews::create_findings_batch(&pool, &[finding(pending.id, "pending")])
        .await
        .expect("findings");

    let prior = db::reviews::get_latest_completed_findings_for_pr(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        repo.id,
        9,
    )
    .await
    .expect("prior findings");
    assert_eq!(prior.len(), 1);
    assert_eq!(prior[0].message, "completed");
    assert_eq!(prior[0].confidence, Some(4));
    assert_eq!(prior[0].judge_rationale.as_deref(), Some("grounded"));
    db::repos::delete_repo(&pool, db::DEFAULT_ORGANIZATION_ID, repo.id)
        .await
        .expect("cleanup");
}

#[tokio::test]
async fn finding_severity_orders_blocking_warning_info() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = db::create_pool(&pg_url()).await.expect("pool");
    let suffix = uuid::Uuid::new_v4().simple();
    let full_name = format!("acme/severity-{suffix}");
    let repo = db::repos::create_repo(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        &db::models::RepoCreate {
            github_id: Some((uuid::Uuid::new_v4().as_u128() & 0x7fff_ffff_ffff_ffff) as i64),
            full_name: full_name.clone(),
            owner: "acme".into(),
            name: format!("severity-{suffix}"),
            default_branch: Some("main".into()),
            installation_id: 1,
            private: false,
        },
    )
    .await
    .expect("repo");
    let review = db::models::ReviewCreate {
        repo_id: repo.id,
        pr_number: 11,
        pr_title: None,
        pr_author: None,
        pr_base_branch: None,
        pr_head_branch: None,
        pr_head_sha: Some(format!("sha-{suffix}")),
    };
    let finding = |severity: &str, file_path: &str| db::models::FindingCreate {
        review_id: 0,
        fingerprint: Some(format!("{severity}:{file_path}")),
        file_path: file_path.into(),
        line_start: None,
        line_end: None,
        column_start: None,
        column_end: None,
        severity: severity.into(),
        detector: "test".into(),
        rule_id: None,
        message: severity.into(),
        suggested_fix: None,
        code_snippet: None,
        context: None,
        category: None,
        confidence: Some(4),
        judge_rationale: None,
    };
    let review_id =
        db::reviews::record_completed_review(&pool, &review, &serde_json::json!({}), true, |id| {
            vec![
                finding("info", "a_info.rs"),
                finding("warning", "m_warning.rs"),
                finding("blocking", "z_blocking.rs"),
            ]
            .into_iter()
            .map(|mut f| {
                f.review_id = id;
                f
            })
            .collect()
        })
        .await
        .expect("completed review");

    let prior = db::reviews::get_latest_completed_findings_for_pr(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        repo.id,
        11,
    )
    .await
    .expect("prior findings");
    let severities: Vec<_> = prior.iter().map(|f| f.severity.as_str()).collect();
    assert_eq!(severities, ["blocking", "warning", "info"]);

    let for_review =
        db::reviews::get_findings_for_review(&pool, db::DEFAULT_ORGANIZATION_ID, review_id)
            .await
            .expect("review findings");
    let severities: Vec<_> = for_review.iter().map(|f| f.severity.as_str()).collect();
    assert_eq!(severities, ["blocking", "warning", "info"]);

    db::repos::delete_repo(&pool, db::DEFAULT_ORGANIZATION_ID, repo.id)
        .await
        .expect("cleanup");
}
