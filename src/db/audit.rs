use crate::db::models::*;
use crate::db::{db_execute, DbPool};

/// Default audit log retention (days). Override with `CODASAURUS_AUDIT_RETENTION_DAYS`.
pub const DEFAULT_RETENTION_DAYS: i64 = 90;

pub fn retention_days() -> i64 {
    std::env::var("CODASAURUS_AUDIT_RETENTION_DAYS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(DEFAULT_RETENTION_DAYS)
        .clamp(7, 730)
}

pub async fn list_audit_entries(
    pool: &DbPool,
    organization_id: &str,
    event_type: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<Vec<AuditEntry>, sqlx::Error> {
    scoped_audit_query("SELECT *", organization_id, event_type)
        .push(" ORDER BY created_at DESC, id DESC LIMIT ")
        .push_bind(limit)
        .push(" OFFSET ")
        .push_bind(offset)
        .build_query_as()
        .fetch_all(pool.as_pg())
        .await
}

pub async fn count_audit_entries(
    pool: &DbPool,
    organization_id: &str,
    event_type: Option<&str>,
) -> Result<i64, sqlx::Error> {
    scoped_audit_query("SELECT COUNT(*)", organization_id, event_type)
        .build_query_scalar()
        .fetch_one(pool.as_pg())
        .await
}

fn scoped_audit_query<'a>(
    select: &'static str,
    organization_id: &'a str,
    event_type: Option<&'a str>,
) -> sqlx::QueryBuilder<'a, sqlx::Postgres> {
    let mut query = sqlx::QueryBuilder::new(select);
    query
        .push(" FROM audit_log WHERE organization_id = ")
        .push_bind(organization_id)
        .push("::text::uuid");
    if let Some(event_type) = event_type {
        query.push(" AND event_type = ").push_bind(event_type);
    }
    query
}

pub async fn log_event(
    pool: &DbPool,
    organization_id: &str,
    event_type: &str,
    actor: Option<&str>,
    target_type: Option<&str>,
    target_id: Option<i64>,
) {
    if let Err(error) = db_execute!(
        pool,
        "INSERT INTO audit_log (organization_id, event_type, actor, target_type, target_id)
         VALUES (?::text::uuid, ?, ?, ?, ?)",
        organization_id,
        event_type,
        actor,
        target_type,
        target_id
    ) {
        tracing::warn!(error = %error, event_type, "failed to write audit log");
    }
}

pub(crate) async fn log_review_result(pool: &DbPool, review_id: i64, event_type: &str) {
    if let Err(error) = sqlx::query(
        "INSERT INTO audit_log (organization_id, event_type, actor, target_type, target_id)
         SELECT organization_id, $2, pr_author, 'review', id FROM reviews WHERE id = $1",
    )
    .bind(review_id)
    .bind(event_type)
    .execute(pool.as_pg())
    .await
    {
        tracing::warn!(error = %error, event_type, "failed to write audit log");
    }
}

pub(crate) async fn log_organization_event(
    pool: &DbPool,
    organization_id: &str,
    event: &str,
    actor: &str,
    target_type: &str,
    target_id: Option<i64>,
) {
    if let Err(error) = sqlx::query(
        "INSERT INTO audit_log (organization_id, event_type, actor, target_type, target_id)
         VALUES ($1::text::uuid, $2, $3, $4, $5)",
    )
    .bind(organization_id)
    .bind(event)
    .bind(actor)
    .bind(target_type)
    .bind(target_id)
    .execute(pool.as_pg())
    .await
    {
        tracing::warn!(%error, event, "failed to write organization audit event");
    }
}

pub(crate) async fn log_organization_setting(
    pool: &DbPool,
    organization_id: &str,
    actor: &str,
    key: &str,
) {
    if let Err(error) = sqlx::query(
        "INSERT INTO audit_log (organization_id, event_type, actor, target_type)
         VALUES ($1::text::uuid, 'settings.updated', $2, $3)",
    )
    .bind(organization_id)
    .bind(actor)
    .bind(key)
    .execute(pool.as_pg())
    .await
    {
        tracing::warn!(%error, "failed to write organization settings audit entry");
    }
}

/// Drop audit rows older than the configured retention window.
pub async fn prune_older_than_days(pool: &DbPool, days: i64) {
    let days = days.clamp(7, 730);
    if let Err(e) = sqlx::query(
        "DELETE FROM audit_log WHERE created_at < NOW() - ($1::bigint * INTERVAL '1 day')",
    )
    .bind(days)
    .execute(pool.as_pg())
    .await
    {
        tracing::debug!(error = %e, "audit_log prune skipped");
    }
}
