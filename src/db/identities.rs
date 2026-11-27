//! Account resolution and first sign-in for a verified OIDC identity.

use super::{DbPool, DEFAULT_ORGANIZATION_ID};

pub async fn resolve_oidc_sign_in(
    pool: &DbPool,
    issuer: &str,
    subject: &str,
    verified_email: Option<&str>,
    open_join: bool,
) -> Result<Option<String>, sqlx::Error> {
    let mut tx = pool.as_pg().begin().await?;

    // Serialize concurrent enrolments for one identity through the commit. The
    // email and provider identity constraints still protect independent keys.
    sqlx::query(
        "SELECT pg_advisory_xact_lock(hashtextextended(
            jsonb_build_array('oidc', $1::text, $2::text)::text, 0
         ))",
    )
    .bind(issuer)
    .bind(subject)
    .execute(&mut *tx)
    .await?;

    let existing: Option<(String, bool)> = sqlx::query_as(
        "SELECT u.email, EXISTS (
             SELECT FROM organization_memberships m
             WHERE m.user_id = u.id AND m.organization_id = $3::text::uuid
         )
         FROM oidc_identities i JOIN users u ON u.id = i.user_id
         WHERE i.issuer = $1 AND i.subject = $2",
    )
    .bind(issuer)
    .bind(subject)
    .bind(DEFAULT_ORGANIZATION_ID)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some((email, member)) = existing {
        tx.commit().await?;
        return Ok(member.then_some(email));
    }

    let Some(email) = verified_email else {
        return Ok(None);
    };
    let invite: Option<(i64, String, String)> = sqlx::query_as(
        "SELECT id, role, capabilities FROM invites
         WHERE organization_id = $1::text::uuid AND lower(email) = $2
           AND accepted_at IS NULL AND expires_at > NOW()
         ORDER BY created_at DESC, id DESC LIMIT 1 FOR UPDATE",
    )
    .bind(DEFAULT_ORGANIZATION_ID)
    .bind(email)
    .fetch_optional(&mut *tx)
    .await?;
    let (role, capabilities) = match &invite {
        Some((_, role, capabilities)) => (role.as_str(), capabilities.as_str()),
        None if open_join => ("viewer", "[]"),
        None => return Ok(None),
    };

    let user: Option<i64> = sqlx::query_scalar(
        "INSERT INTO users (email, role, auth_provider, capabilities)
         SELECT $1, $2, 'oidc', $3
         WHERE NOT EXISTS (SELECT FROM users WHERE lower(email) = $1)
         ON CONFLICT (email) DO NOTHING
         RETURNING id",
    )
    .bind(email)
    .bind(role)
    .bind(capabilities)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(user_id) = user else {
        // Account ownership cannot be inferred from a matching email address.
        return Ok(None);
    };

    sqlx::query("INSERT INTO oidc_identities (issuer, subject, user_id) VALUES ($1, $2, $3)")
        .bind(issuer)
        .bind(subject)
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
    if let Some((id, _, _)) = invite {
        sqlx::query("UPDATE invites SET accepted_at = NOW() WHERE id = $1")
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(Some(email.to_owned()))
}
