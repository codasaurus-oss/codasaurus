use super::DbPool;

#[derive(sqlx::FromRow)]
pub(crate) struct ReviewDefaults {
    pub(crate) strictness: Option<String>,
    pub(crate) revision: i64,
}

pub(crate) async fn for_repository(
    pool: &DbPool,
    organization_id: &str,
    repo_id: i64,
) -> Result<Option<ReviewDefaults>, sqlx::Error> {
    sqlx::query_as(
        "SELECT d.strictness, d.revision
         FROM repos r JOIN organization_review_defaults d USING (organization_id)
         WHERE r.organization_id = $2::text::uuid AND r.id = $1",
    )
    .bind(repo_id)
    .bind(organization_id)
    .fetch_optional(pool.as_pg())
    .await
}

pub(crate) async fn strictness_for_organization(
    pool: &DbPool,
    organization_id: &str,
) -> Result<Option<String>, sqlx::Error> {
    Ok(sqlx::query_scalar::<_, Option<String>>(
        "SELECT strictness FROM organization_review_defaults
         WHERE organization_id = $1::text::uuid",
    )
    .bind(organization_id)
    .fetch_optional(pool.as_pg())
    .await?
    .flatten())
}

pub(crate) async fn set_strictness(
    pool: &DbPool,
    organization_id: &str,
    strictness: Option<&str>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO organization_review_defaults (organization_id, strictness)
         VALUES ($1::text::uuid, $2)
         ON CONFLICT (organization_id) DO UPDATE SET
            strictness = excluded.strictness,
            revision = organization_review_defaults.revision + 1
         WHERE organization_review_defaults.strictness IS DISTINCT FROM excluded.strictness",
    )
    .bind(organization_id)
    .bind(strictness)
    .execute(pool.as_pg())
    .await?;
    Ok(())
}
