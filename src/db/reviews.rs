use crate::db::models::*;
use crate::db::{db_fetch_all, db_fetch_optional, DbPool};
use serde_json::Value;
use sha2::{Digest, Sha256};

#[derive(Debug, sqlx::FromRow)]
pub struct ReviewWithRepo {
    #[sqlx(flatten)]
    pub review: Review,
    pub repo_full_name: String,
}

#[derive(Clone, Copy, serde::Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TriageState {
    NeedsAttention,
    InProgress,
    Reviewed,
    Other,
}

impl TriageState {
    fn rank(self) -> i32 {
        match self {
            Self::NeedsAttention => 1,
            Self::InProgress => 2,
            Self::Reviewed => 3,
            Self::Other => 4,
        }
    }
}

#[derive(sqlx::FromRow, serde::Serialize, utoipa::ToSchema)]
pub(crate) struct TriageReview {
    id: i64,
    repo_full_name: String,
    pr_number: i64,
    pr_title: Option<String>,
    pr_author: Option<String>,
    status: String,
    #[schema(value_type = String, format = DateTime)]
    created_at: chrono::DateTime<chrono::Utc>,
}

pub(crate) async fn list_triage(
    pool: &DbPool,
    organization_id: &str,
    repo_id: Option<i64>,
    state: Option<TriageState>,
    limit: i64,
    offset: i64,
) -> Result<Vec<TriageReview>, sqlx::Error> {
    sqlx::query_as(
        "WITH latest AS (
            SELECT DISTINCT ON (r.repo_id, r.pr_number)
                r.id, r.repo_id, r.pr_number, r.pr_title, r.pr_author, r.status, r.created_at
            FROM reviews r
            WHERE r.organization_id = $1::text::uuid
              AND r.created_at >= NOW() - INTERVAL '30 days'
              AND ($2::bigint IS NULL OR r.repo_id = $2)
            ORDER BY r.repo_id, r.pr_number, r.created_at DESC, r.id DESC
         ), ranked AS (
            SELECT latest.*, CASE
                WHEN status IN ('failed', 'error') THEN 1
                WHEN status IN ('pending', 'running') THEN 2
                WHEN status = 'passed' THEN 3
                ELSE 4
            END AS rank
            FROM latest
         )
         SELECT r.id, p.full_name AS repo_full_name,
                r.pr_number, r.pr_title, r.pr_author, r.status, r.created_at
         FROM ranked r JOIN repos p ON p.id = r.repo_id AND p.organization_id = $1::text::uuid
         WHERE ($3::integer IS NULL OR r.rank = $3)
         ORDER BY r.rank, r.created_at DESC, r.id DESC LIMIT $4 OFFSET $5",
    )
    .bind(organization_id)
    .bind(repo_id)
    .bind(state.map(TriageState::rank))
    .bind(limit)
    .bind(offset)
    .fetch_all(pool.as_pg())
    .await
}

pub async fn list_reviews(
    pool: &DbPool,
    organization_id: &str,
    repo_id: Option<i64>,
    status: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<Vec<ReviewWithRepo>, sqlx::Error> {
    let mut query = organization_reviews_query(
        "SELECT r.*, repo.full_name AS repo_full_name",
        organization_id,
        repo_id,
        status,
    );
    query
        .push(" ORDER BY r.created_at DESC, r.id DESC LIMIT ")
        .push_bind(limit)
        .push(" OFFSET ")
        .push_bind(offset);
    query.build_query_as().fetch_all(pool.as_pg()).await
}

pub async fn count_reviews(
    pool: &DbPool,
    organization_id: &str,
    repo_id: Option<i64>,
    status: Option<&str>,
) -> Result<i64, sqlx::Error> {
    organization_reviews_query("SELECT COUNT(*)", organization_id, repo_id, status)
        .build_query_scalar()
        .fetch_one(pool.as_pg())
        .await
}

fn organization_reviews_query<'a>(
    select: &'static str,
    organization_id: &'a str,
    repo_id: Option<i64>,
    status: Option<&'a str>,
) -> sqlx::QueryBuilder<'a, sqlx::Postgres> {
    let mut query = sqlx::QueryBuilder::new(select);
    query
        .push(
            " FROM reviews r JOIN repos repo
                ON repo.id = r.repo_id AND repo.organization_id = r.organization_id
              WHERE r.organization_id = ",
        )
        .push_bind(organization_id)
        .push("::text::uuid");
    if let Some(repo_id) = repo_id {
        query.push(" AND r.repo_id = ").push_bind(repo_id);
    }
    if let Some(status) = status {
        query.push(" AND r.status = ").push_bind(status);
    }
    query
}

pub async fn get_review_with_repo(
    pool: &DbPool,
    organization_id: &str,
    id: i64,
) -> Result<Option<ReviewWithRepo>, sqlx::Error> {
    db_fetch_optional!(
        pool,
        ReviewWithRepo,
        "SELECT r.*, repo.full_name AS repo_full_name
         FROM reviews r JOIN repos repo
           ON repo.id = r.repo_id AND repo.organization_id = r.organization_id
         WHERE r.organization_id = ?::text::uuid AND r.id = ?",
        organization_id,
        id
    )
}

pub async fn create_review(pool: &DbPool, review: &ReviewCreate) -> Result<Review, sqlx::Error> {
    let mut conn = pool.as_pg().acquire().await?;
    upsert_review(&mut conn, review, None).await
}

async fn upsert_review(
    conn: &mut sqlx::PgConnection,
    review: &ReviewCreate,
    revision: Option<&str>,
) -> Result<Review, sqlx::Error> {
    sqlx::query_as(
        "INSERT INTO reviews (
            organization_id, repo_id, pr_number, pr_title, pr_author,
            pr_base_branch, pr_head_branch, pr_head_sha, policy_revision
         )
         SELECT organization_id, id, $2, $3, $4, $5, $6, $7, $8 FROM repos WHERE id = $1
         ON CONFLICT(repo_id, pr_number, pr_head_sha) DO UPDATE SET
           pr_title = excluded.pr_title,
           pr_author = excluded.pr_author,
           pr_base_branch = excluded.pr_base_branch,
           pr_head_branch = excluded.pr_head_branch,
           policy_revision = excluded.policy_revision,
           status = 'pending',
           started_at = NULL,
           completed_at = NULL,
           summary_json = NULL
         RETURNING *",
    )
    .bind(review.repo_id)
    .bind(review.pr_number)
    .bind(&review.pr_title)
    .bind(&review.pr_author)
    .bind(&review.pr_base_branch)
    .bind(&review.pr_head_branch)
    .bind(review.pr_head_sha.as_deref().unwrap_or(""))
    .bind(revision)
    .fetch_one(conn)
    .await
}

/// Store the policy and results together, including when replacing a review of the same SHA.
pub async fn record_completed_review(
    pool: &DbPool,
    review: &ReviewCreate,
    effective_policy: &Value,
    has_blocking: bool,
    build_findings: impl FnOnce(i64) -> Vec<FindingCreate>,
) -> Result<i64, sqlx::Error> {
    record_completed_review_with_check(
        pool,
        review,
        effective_policy,
        has_blocking,
        None,
        None,
        build_findings,
    )
    .await
    .map(|id| id.expect("unfenced review writes always store a row"))
}

pub(crate) async fn record_completed_review_with_check(
    pool: &DbPool,
    review: &ReviewCreate,
    effective_policy: &Value,
    has_blocking: bool,
    pending_check: Option<&Value>,
    job_lease: Option<&str>,
    build_findings: impl FnOnce(i64) -> Vec<FindingCreate>,
) -> Result<Option<i64>, sqlx::Error> {
    let mut policy = effective_policy.clone();
    policy.sort_all_objects();
    let fingerprint = hex::encode(Sha256::digest(policy.to_string()));
    let mut tx = pool.as_pg().begin().await?;
    // Fence the whole write with the queue lease: a reclaimed worker must not
    // reset or overwrite the result persisted by its successor. FOR SHARE keeps
    // a concurrent claim from stealing the lease between this check and commit.
    if let Some(lease) = job_lease {
        let owned = sqlx::query_scalar::<_, String>(
            "SELECT lease_id::text FROM review_jobs
              WHERE lease_id::text = $1 AND status = 'running' FOR SHARE",
        )
        .bind(lease)
        .fetch_optional(&mut *tx)
        .await?
        .is_some();
        if !owned {
            tracing::warn!(%lease, "review lease lost before persistence; keeping the existing result");
            return Ok(None);
        }
    }
    let organization_id: String =
        sqlx::query_scalar("SELECT organization_id::text FROM repos WHERE id = $1")
            .bind(review.repo_id)
            .fetch_one(&mut *tx)
            .await?;
    sqlx::query(
        "INSERT INTO review_policy_revisions (organization_id, fingerprint, policy)
         SELECT organization_id, $2, $3 FROM repos WHERE id = $1
         ON CONFLICT (organization_id, fingerprint) DO NOTHING",
    )
    .bind(review.repo_id)
    .bind(&fingerprint)
    .bind(policy)
    .execute(&mut *tx)
    .await?;
    let review = upsert_review(&mut tx, review, Some(&fingerprint)).await?;
    let findings = build_findings(review.id);
    delete_findings_on(&mut tx, review.id, &organization_id).await?;
    insert_findings_on(&mut tx, &findings).await?;
    if let Some(payload) = pending_check {
        sqlx::query(
            "INSERT INTO review_github_checks (organization_id, review_id, payload)
             VALUES ($1::text::uuid, $2, $3)
             ON CONFLICT (organization_id, review_id)
             DO UPDATE SET payload = EXCLUDED.payload",
        )
        .bind(&organization_id)
        .bind(review.id)
        .bind(payload)
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query(
        "UPDATE reviews SET status = $2, completed_at = NOW()
         WHERE id = $1 AND organization_id = $3::text::uuid",
    )
    .bind(review.id)
    .bind(if has_blocking { "failed" } else { "passed" })
    .bind(&organization_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Some(review.id))
}

pub(crate) async fn pending_github_check(
    pool: &DbPool,
    organization_id: &str,
    repo_id: i64,
    pr_number: i64,
    head_sha: &str,
) -> Result<Option<(i64, Value)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT r.id, c.payload FROM reviews r
         JOIN review_github_checks c
           ON c.review_id = r.id AND c.organization_id = r.organization_id
         WHERE r.organization_id = $4::text::uuid
           AND r.repo_id = $1 AND r.pr_number = $2 AND r.pr_head_sha = $3",
    )
    .bind(repo_id)
    .bind(pr_number)
    .bind(head_sha)
    .bind(organization_id)
    .fetch_optional(pool.as_pg())
    .await
}

pub(crate) async fn get_policy_revision(
    pool: &DbPool,
    organization_id: &str,
    fingerprint: &str,
) -> Result<Value, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT policy FROM review_policy_revisions
         WHERE organization_id = $1::text::uuid AND fingerprint = $2",
    )
    .bind(organization_id)
    .bind(fingerprint)
    .fetch_one(pool.as_pg())
    .await
}

async fn delete_findings_on(
    conn: &mut sqlx::PgConnection,
    review_id: i64,
    organization_id: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM findings WHERE review_id = $1 AND organization_id = $2::text::uuid")
        .bind(review_id)
        .bind(organization_id)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

pub async fn get_findings_for_review(
    pool: &DbPool,
    organization_id: &str,
    review_id: i64,
) -> Result<Vec<Finding>, sqlx::Error> {
    db_fetch_all!(
        pool,
        Finding,
        "SELECT * FROM findings
         WHERE organization_id = ?::text::uuid AND review_id = ?
         ORDER BY CASE severity WHEN 'blocking' THEN 0 WHEN 'warning' THEN 1 WHEN 'info' THEN 2 ELSE 3 END, file_path",
        organization_id,
        review_id
    )
}

pub(crate) async fn get_organization_findings(
    pool: &DbPool,
    organization_id: &str,
    review_id: i64,
) -> Result<Vec<Finding>, sqlx::Error> {
    db_fetch_all!(
        pool,
        Finding,
        "SELECT * FROM findings WHERE organization_id = ?::text::uuid AND review_id = ?
         ORDER BY CASE severity WHEN 'blocking' THEN 0 WHEN 'warning' THEN 1 WHEN 'info' THEN 2 ELSE 3 END, file_path",
        organization_id,
        review_id
    )
}

/// Findings from the most recent completed review for a PR, in one query.
pub async fn get_latest_completed_findings_for_pr(
    pool: &DbPool,
    organization_id: &str,
    repo_id: i64,
    pr_number: i64,
) -> Result<Vec<Finding>, sqlx::Error> {
    db_fetch_all!(
        pool,
        Finding,
        "SELECT f.* FROM findings f
         WHERE f.organization_id = ?::text::uuid
           AND f.review_id = (
           SELECT r.id FROM reviews r
           WHERE r.organization_id = ?::text::uuid
             AND r.repo_id = ? AND r.pr_number = ?
             AND r.status IN ('passed', 'failed')
           ORDER BY r.completed_at DESC NULLS LAST, r.created_at DESC
           LIMIT 1
         )
         ORDER BY CASE f.severity WHEN 'blocking' THEN 0 WHEN 'warning' THEN 1 WHEN 'info' THEN 2 ELSE 3 END, f.file_path",
        organization_id,
        organization_id,
        repo_id,
        pr_number
    )
}

pub async fn create_findings_batch(
    pool: &DbPool,
    findings: &[FindingCreate],
) -> Result<(), sqlx::Error> {
    let mut conn = pool.as_pg().acquire().await?;
    insert_findings_on(&mut conn, findings).await
}

async fn insert_findings_on(
    conn: &mut sqlx::PgConnection,
    findings: &[FindingCreate],
) -> Result<(), sqlx::Error> {
    if findings.is_empty() {
        return Ok(());
    }

    // Single multi-row INSERT via UNNEST — one round-trip per review.
    let mut review_ids = Vec::with_capacity(findings.len());
    let mut fingerprints: Vec<Option<String>> = Vec::with_capacity(findings.len());
    let mut file_paths = Vec::with_capacity(findings.len());
    let mut line_starts: Vec<Option<i32>> = Vec::with_capacity(findings.len());
    let mut line_ends: Vec<Option<i32>> = Vec::with_capacity(findings.len());
    let mut column_starts: Vec<Option<i32>> = Vec::with_capacity(findings.len());
    let mut column_ends: Vec<Option<i32>> = Vec::with_capacity(findings.len());
    let mut severities = Vec::with_capacity(findings.len());
    let mut detectors = Vec::with_capacity(findings.len());
    let mut rule_ids: Vec<Option<String>> = Vec::with_capacity(findings.len());
    let mut messages = Vec::with_capacity(findings.len());
    let mut suggested_fixes: Vec<Option<String>> = Vec::with_capacity(findings.len());
    let mut code_snippets: Vec<Option<String>> = Vec::with_capacity(findings.len());
    let mut contexts: Vec<Option<String>> = Vec::with_capacity(findings.len());
    let mut categories: Vec<Option<String>> = Vec::with_capacity(findings.len());
    let mut confidences: Vec<Option<i32>> = Vec::with_capacity(findings.len());
    let mut judge_rationales: Vec<Option<String>> = Vec::with_capacity(findings.len());

    for f in findings {
        review_ids.push(f.review_id);
        fingerprints.push(f.fingerprint.clone());
        file_paths.push(f.file_path.clone());
        line_starts.push(f.line_start);
        line_ends.push(f.line_end);
        column_starts.push(f.column_start);
        column_ends.push(f.column_end);
        severities.push(f.severity.clone());
        detectors.push(f.detector.clone());
        rule_ids.push(f.rule_id.clone());
        messages.push(f.message.clone());
        suggested_fixes.push(f.suggested_fix.clone());
        code_snippets.push(f.code_snippet.clone());
        contexts.push(f.context.clone());
        categories.push(f.category.clone());
        confidences.push(f.confidence);
        judge_rationales.push(f.judge_rationale.clone());
    }

    sqlx::query(
        "INSERT INTO findings (
            review_id, fingerprint, file_path, line_start, line_end,
            column_start, column_end, severity, detector, rule_id,
            message, suggested_fix, code_snippet, context, category,
            confidence, judge_rationale, organization_id
         )
         SELECT batch.*, (SELECT organization_id FROM reviews WHERE id = batch.review_id)
         FROM UNNEST(
            $1::bigint[], $2::text[], $3::text[], $4::int4[], $5::int4[],
            $6::int4[], $7::int4[], $8::text[], $9::text[], $10::text[],
            $11::text[], $12::text[], $13::text[], $14::text[], $15::text[],
            $16::int4[], $17::text[]
         ) AS batch(review_id)
         ON CONFLICT DO NOTHING",
    )
    .bind(&review_ids)
    .bind(&fingerprints)
    .bind(&file_paths)
    .bind(&line_starts)
    .bind(&line_ends)
    .bind(&column_starts)
    .bind(&column_ends)
    .bind(&severities)
    .bind(&detectors)
    .bind(&rule_ids)
    .bind(&messages)
    .bind(&suggested_fixes)
    .bind(&code_snippets)
    .bind(&contexts)
    .bind(&categories)
    .bind(&confidences)
    .bind(&judge_rationales)
    .execute(&mut *conn)
    .await?;

    Ok(())
}

pub async fn get_stats(
    pool: &DbPool,
    organization_id: &str,
) -> Result<serde_json::Value, sqlx::Error> {
    #[derive(sqlx::FromRow)]
    struct StatsRow {
        total_repos: i64,
        total_reviews_today: i64,
        pass_rate: Option<f64>,
        total_findings: i64,
        reviews_last_7_days: i64,
        dismissals_last_7_days: i64,
    }

    let stats: StatsRow = sqlx::query_as(
        "SELECT
           (SELECT COUNT(*) FROM repos WHERE organization_id = $1::text::uuid AND active) AS total_repos,
           (SELECT COUNT(*) FROM reviews
            WHERE organization_id = $1::text::uuid AND created_at >= CURRENT_DATE
              AND created_at < CURRENT_DATE + INTERVAL '1 day') AS total_reviews_today,
           (SELECT AVG(CASE WHEN status = 'passed' THEN 100.0 WHEN status = 'failed' THEN 0.0 ELSE NULL END)::float8
            FROM reviews
            WHERE organization_id = $1::text::uuid AND created_at >= NOW() - INTERVAL '30 days') AS pass_rate,
           (SELECT COUNT(*) FROM findings f
            INNER JOIN reviews r ON r.id = f.review_id AND r.organization_id = f.organization_id
            WHERE r.organization_id = $1::text::uuid AND r.created_at >= NOW() - INTERVAL '30 days') AS total_findings,
           (SELECT COUNT(*) FROM reviews
            WHERE organization_id = $1::text::uuid AND created_at >= NOW() - INTERVAL '7 days') AS reviews_last_7_days,
           (SELECT COUNT(*) FROM dismissed_findings
            WHERE organization_id = $1::text::uuid AND dismissed_at >= NOW() - INTERVAL '7 days') AS dismissals_last_7_days",
    )
    .bind(organization_id)
    .fetch_one(pool.as_pg())
    .await?;

    Ok(serde_json::json!({
        "total_repos": stats.total_repos,
        "total_reviews_today": stats.total_reviews_today,
        "pass_rate": stats.pass_rate,
        "total_findings": stats.total_findings,
        "reviews_last_7_days": stats.reviews_last_7_days,
        "dismissals_last_7_days": stats.dismissals_last_7_days,
    }))
}

#[cfg(test)]
mod lease_guard_tests {
    use super::*;
    use crate::db::{create_pool, test_database_url, DEFAULT_ORGANIZATION_ID, TEST_POOL_LOCK};

    #[tokio::test]
    async fn stale_worker_cannot_overwrite_the_current_owners_result() {
        let _guard = TEST_POOL_LOCK.lock().await;
        let pool = create_pool(&test_database_url()).await.unwrap();
        let unique = uuid::Uuid::new_v4().simple().to_string();
        let installation = (uuid::Uuid::new_v4().as_u128() & (i64::MAX as u128 - 1)) as i64;
        assert!(crate::db::installations::claim_for_organization(
            &pool,
            DEFAULT_ORGANIZATION_ID,
            installation,
        )
        .await
        .unwrap());
        let repo = crate::db::repos::create_repo(
            &pool,
            DEFAULT_ORGANIZATION_ID,
            &crate::db::RepoCreate {
                github_id: Some(installation),
                full_name: format!("fixture/lease-review-{unique}"),
                owner: "fixture".into(),
                name: unique.clone(),
                default_branch: None,
                installation_id: installation,
                private: true,
            },
        )
        .await
        .unwrap();
        let job_id = crate::bot::queue::enqueue(
            &pool,
            DEFAULT_ORGANIZATION_ID,
            &repo.full_name,
            7,
            &format!("sha-{unique}"),
            Some(installation),
            "opened",
        )
        .await
        .unwrap();

        // Worker A owns the claim (and starts its review).
        let first = crate::bot::queue::claim_next(&pool, 600)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(first.id, job_id);

        // The lease expires; worker B reclaims the same job.
        sqlx::query(
            "UPDATE review_jobs SET leased_until = NOW() - INTERVAL '1 second' WHERE id = $1",
        )
        .bind(job_id)
        .execute(pool.as_pg())
        .await
        .unwrap();
        let second = crate::bot::queue::claim_next(&pool, 600)
            .await
            .unwrap()
            .unwrap();
        assert_ne!(first.lease_id, second.lease_id);

        let review = ReviewCreate {
            repo_id: repo.id,
            pr_number: 7,
            pr_title: Some("fixture".into()),
            pr_author: None,
            pr_base_branch: None,
            pr_head_branch: None,
            pr_head_sha: Some(format!("sha-{unique}")),
        };
        let policy = serde_json::json!({});
        // B persists its verdict as the current owner.
        let b_id = record_completed_review_with_check(
            &pool,
            &review,
            &policy,
            false,
            None,
            Some(&second.lease_id),
            |_| Vec::new(),
        )
        .await
        .unwrap()
        .expect("the current owner can persist");

        // A finishes late and tries to persist its (blocking) verdict.
        let a_result = record_completed_review_with_check(
            &pool,
            &review,
            &policy,
            true,
            None,
            Some(&first.lease_id),
            |_| Vec::new(),
        )
        .await
        .unwrap();

        let status: String = sqlx::query_scalar("SELECT status FROM reviews WHERE id = $1")
            .bind(b_id)
            .fetch_one(pool.as_pg())
            .await
            .unwrap();
        assert_eq!(
            status, "passed",
            "stale worker overwrote the current owner's result"
        );
        assert!(
            a_result.is_none(),
            "stale worker must be rejected by the lease guard"
        );

        sqlx::query("DELETE FROM reviews WHERE id = $1")
            .bind(b_id)
            .execute(pool.as_pg())
            .await
            .unwrap();
        sqlx::query("DELETE FROM review_jobs WHERE id = $1")
            .bind(job_id)
            .execute(pool.as_pg())
            .await
            .unwrap();
        assert!(
            crate::db::repos::delete_repo(&pool, DEFAULT_ORGANIZATION_ID, repo.id)
                .await
                .unwrap()
        );
        sqlx::query("DELETE FROM github_installations WHERE id = $1")
            .bind(installation)
            .execute(pool.as_pg())
            .await
            .unwrap();
    }
}
