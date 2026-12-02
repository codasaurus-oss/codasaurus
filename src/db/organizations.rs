use super::DbPool;
use chrono::{DateTime, Utc};

#[derive(serde::Serialize, sqlx::FromRow)]
pub(crate) struct OrganizationMembership {
    pub id: String,
    pub slug: String,
    pub name: String,
    pub role: String,
}

#[derive(serde::Serialize, sqlx::FromRow)]
pub(crate) struct Member {
    pub id: i64,
    pub email: String,
    pub role: String,
    pub auth_provider: String,
    pub is_bootstrap: bool,
    pub created_at: DateTime<Utc>,
}

pub(crate) async fn list_members(
    pool: &DbPool,
    organization_id: &str,
) -> Result<Vec<Member>, sqlx::Error> {
    sqlx::query_as(
        "SELECT u.id, u.email, m.role, u.auth_provider,
                u.is_bootstrap AND m.organization_id = '00000000-0000-4000-8000-000000000001' AS is_bootstrap,
                m.created_at
         FROM organization_memberships m JOIN users u ON u.id = m.user_id
         WHERE m.organization_id = $1::text::uuid ORDER BY m.created_at, u.id",
    )
    .bind(organization_id)
    .fetch_all(pool.as_pg())
    .await
}

pub(crate) enum MemberChange {
    Updated(Member),
    Removed,
    Missing,
    LastOwner,
    InstanceOperator,
    Unauthorized,
}

pub(crate) async fn change_member(
    pool: &DbPool,
    organization_id: &str,
    actor: &str,
    member_id: i64,
    role: Option<&str>,
) -> Result<MemberChange, sqlx::Error> {
    let mut tx = pool.as_pg().begin().await?;
    // Serialize changes to the owner set for this organization.
    sqlx::query("SELECT id FROM organizations WHERE id = $1::text::uuid FOR UPDATE")
        .bind(organization_id)
        .fetch_one(&mut *tx)
        .await?;
    let actor_role: Option<String> = sqlx::query_scalar(
        "SELECT m.role FROM organization_memberships m JOIN users u ON u.id = m.user_id
         WHERE m.organization_id = $1::text::uuid AND u.email = $2 FOR SHARE OF m",
    )
    .bind(organization_id)
    .bind(actor)
    .fetch_optional(&mut *tx)
    .await?;
    if actor_role.as_deref() != Some("owner") {
        return Ok(MemberChange::Unauthorized);
    }
    let target: Option<Member> = sqlx::query_as(
        "SELECT u.id, u.email, m.role, u.auth_provider,
                u.is_bootstrap AND m.organization_id = '00000000-0000-4000-8000-000000000001' AS is_bootstrap,
                m.created_at
         FROM organization_memberships m JOIN users u ON u.id = m.user_id
         WHERE m.organization_id = $1::text::uuid AND m.user_id = $2 FOR UPDATE OF m",
    )
    .bind(organization_id)
    .bind(member_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(mut target) = target else {
        return Ok(MemberChange::Missing);
    };
    let is_default = organization_id == super::DEFAULT_ORGANIZATION_ID;
    if is_default && target.is_bootstrap && role != Some("owner") {
        return Ok(MemberChange::InstanceOperator);
    }
    if target.role == "owner" && role != Some("owner") {
        let other_owner: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT FROM organization_memberships
             WHERE organization_id = $1::text::uuid AND role = 'owner' AND user_id <> $2)",
        )
        .bind(organization_id)
        .bind(member_id)
        .fetch_one(&mut *tx)
        .await?;
        if !other_owner {
            return Ok(MemberChange::LastOwner);
        }
    }
    let (event, outcome) = if let Some(role) = role {
        sqlx::query(
            "UPDATE organization_memberships SET role = $3, capabilities = CASE WHEN role = $3 THEN capabilities ELSE '[]' END
             WHERE organization_id = $1::text::uuid AND user_id = $2",
        )
        .bind(organization_id)
        .bind(member_id)
        .bind(role)
        .execute(&mut *tx)
        .await?;
        if is_default {
            sqlx::query("UPDATE users SET role = $2, capabilities = CASE WHEN role = $2 THEN capabilities ELSE '[]' END WHERE id = $1")
                .bind(member_id)
                .bind(role)
                .execute(&mut *tx)
                .await?;
        }
        target.role = role.to_owned();
        ("user.role_change", MemberChange::Updated(target))
    } else {
        sqlx::query(
            "DELETE FROM organization_memberships WHERE organization_id = $1::text::uuid AND user_id = $2",
        )
        .bind(organization_id)
        .bind(member_id)
        .execute(&mut *tx)
        .await?;
        ("user.remove", MemberChange::Removed)
    };
    sqlx::query(
        "INSERT INTO audit_log (organization_id, event_type, actor, target_type, target_id)
         VALUES ($1::text::uuid, $2, $3, 'user', $4)",
    )
    .bind(organization_id)
    .bind(event)
    .bind(actor)
    .bind(member_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(outcome)
}

pub(crate) async fn list_memberships(
    pool: &DbPool,
    email: &str,
) -> Result<Vec<OrganizationMembership>, sqlx::Error> {
    sqlx::query_as(
        "SELECT o.id::text AS id, o.slug, o.name, m.role
         FROM users u JOIN organization_memberships m ON m.user_id = u.id
         JOIN organizations o ON o.id = m.organization_id
         WHERE u.email = $1 ORDER BY o.name, o.id",
    )
    .bind(email)
    .fetch_all(pool.as_pg())
    .await
}

pub(crate) async fn list_settings(
    pool: &DbPool,
    organization_id: &str,
) -> Result<Vec<(String, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT key, value FROM organization_config
         WHERE organization_id = $1::text::uuid ORDER BY key",
    )
    .bind(organization_id)
    .fetch_all(pool.as_pg())
    .await
}

pub(crate) async fn set_setting(
    pool: &DbPool,
    organization_id: &str,
    key: &str,
    value: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO organization_config (organization_id, key, value)
         VALUES ($1::text::uuid, $2, $3)
         ON CONFLICT (organization_id, key) DO UPDATE SET value = EXCLUDED.value",
    )
    .bind(organization_id)
    .bind(key)
    .bind(value)
    .execute(pool.as_pg())
    .await?;
    Ok(())
}

/// Reuse or create the workspace for a GitHub organization, then grant the
/// member access without overwriting a role they already hold.
pub(crate) async fn create_for_github_member(
    pool: &DbPool,
    user_id: i64,
    github_org_id: i64,
    slug: &str,
    name: &str,
    role: &str,
) -> Result<String, sqlx::Error> {
    let mut tx = pool.as_pg().begin().await?;
    let existing: Option<String> =
        sqlx::query_scalar("SELECT id::text FROM organizations WHERE github_org_id = $1")
            .bind(github_org_id)
            .fetch_optional(&mut *tx)
            .await?;
    let id = match existing {
        Some(id) => id,
        None => {
            let inserted: Option<String> = sqlx::query_scalar(
                "INSERT INTO organizations (slug, name, github_org_id) VALUES ($1, $2, $3)
                 ON CONFLICT (slug) DO NOTHING RETURNING id::text",
            )
            .bind(slug)
            .bind(name)
            .bind(github_org_id)
            .fetch_optional(&mut *tx)
            .await?;
            match inserted {
                Some(id) => id,
                None => {
                    sqlx::query_scalar(
                        "INSERT INTO organizations (slug, name, github_org_id)
                         VALUES ($1, $2, $3) RETURNING id::text",
                    )
                    .bind(format!("github-{github_org_id}"))
                    .bind(name)
                    .bind(github_org_id)
                    .fetch_one(&mut *tx)
                    .await?
                }
            }
        }
    };
    sqlx::query(
        "INSERT INTO organization_memberships (organization_id, user_id, role)
         VALUES ($1::text::uuid, $2, $3)
         ON CONFLICT (organization_id, user_id) DO NOTHING",
    )
    .bind(&id)
    .bind(user_id)
    .bind(role)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(id)
}

pub(crate) async fn create_for_member(
    pool: &DbPool,
    actor: &str,
    active_organization: &str,
    slug: &str,
    name: &str,
) -> Result<Option<OrganizationMembership>, sqlx::Error> {
    let mut tx = pool.as_pg().begin().await?;
    let actor_id: i64 = sqlx::query_scalar(
        "SELECT u.id FROM organization_memberships m JOIN users u ON u.id = m.user_id
         WHERE u.email = $1 AND m.organization_id = $2::text::uuid FOR KEY SHARE OF m",
    )
    .bind(actor)
    .bind(active_organization)
    .fetch_one(&mut *tx)
    .await?;
    let id: Option<String> = sqlx::query_scalar(
        "INSERT INTO organizations (slug, name) VALUES ($1, $2)
         ON CONFLICT (slug) DO NOTHING RETURNING id::text",
    )
    .bind(slug)
    .bind(name)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(id) = id else {
        return Ok(None);
    };
    sqlx::query(
        "INSERT INTO organization_memberships (organization_id, user_id, role)
         VALUES ($1::text::uuid, $2, 'owner')",
    )
    .bind(&id)
    .bind(actor_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Some(OrganizationMembership {
        id,
        slug: slug.to_owned(),
        name: name.to_owned(),
        role: "owner".into(),
    }))
}
