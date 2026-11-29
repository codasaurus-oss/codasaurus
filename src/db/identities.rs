//! Account resolution and first sign-in for a verified OIDC identity.

use super::{DbPool, DEFAULT_ORGANIZATION_ID};

pub(crate) async fn lock_oidc_identity(
    conn: &mut sqlx::PgConnection,
    issuer: &str,
    subject: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "SELECT pg_advisory_xact_lock(hashtextextended(
            jsonb_build_array('oidc', $1::text, $2::text)::text, 0
         ))",
    )
    .bind(issuer)
    .bind(subject)
    .execute(conn)
    .await?;
    Ok(())
}

pub(crate) async fn oidc_identity_can_sign_in(
    conn: &mut sqlx::PgConnection,
    issuer: &str,
    subject: &str,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT NOT EXISTS (SELECT FROM oidc_account_lifecycle
         WHERE issuer = $1 AND subject = $2 AND status <> 'active')",
    )
    .bind(issuer)
    .bind(subject)
    .fetch_one(conn)
    .await
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProviderAccountStatus {
    Active,
    Inactive,
    Removed,
}

pub(crate) async fn record_provider_account_status(
    pool: &DbPool,
    issuer: &str,
    subject: &str,
    sequence: i64,
    status: ProviderAccountStatus,
) -> Result<(), sqlx::Error> {
    let mut tx = pool.as_pg().begin().await?;
    lock_oidc_identity(&mut tx, issuer, subject).await?;
    let changed = sqlx::query(
        "INSERT INTO oidc_account_lifecycle (issuer, subject, sequence, status)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (issuer, subject) DO UPDATE
         SET sequence = EXCLUDED.sequence, status = EXCLUDED.status
         WHERE oidc_account_lifecycle.sequence < EXCLUDED.sequence
           AND oidc_account_lifecycle.status <> 'removed'",
    )
    .bind(issuer)
    .bind(subject)
    .bind(sequence)
    .bind(match status {
        ProviderAccountStatus::Active => "active",
        ProviderAccountStatus::Inactive => "inactive",
        ProviderAccountStatus::Removed => "removed",
    })
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;
    if changed && status != ProviderAccountStatus::Active {
        sqlx::query(
            "DELETE FROM sessions s USING oidc_identities i, users u
             WHERE i.issuer = $1 AND i.subject = $2 AND u.id = i.user_id
               AND s.email = u.email
               AND ((s.oidc_issuer = i.issuer AND s.oidc_subject = i.subject)
                    OR s.oidc_issuer IS NULL)",
        )
        .bind(issuer)
        .bind(subject)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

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
    lock_oidc_identity(&mut tx, issuer, subject).await?;
    if !oidc_identity_can_sign_in(&mut tx, issuer, subject).await? {
        return Ok(None);
    }

    let existing: Option<(i64, String)> = sqlx::query_as(
        "SELECT u.id, u.email FROM oidc_identities i JOIN users u ON u.id = i.user_id
         WHERE i.issuer = $1 AND i.subject = $2",
    )
    .bind(issuer)
    .bind(subject)
    .fetch_optional(&mut *tx)
    .await?;
    let invites: Vec<(i64, String, String, String)> = if let Some(email) = verified_email {
        sqlx::query_as(
            "SELECT id, organization_id::text, role, capabilities FROM invites
             WHERE id IN (
                 SELECT DISTINCT ON (organization_id) id FROM invites
                 WHERE lower(email) = $1 AND accepted_at IS NULL AND expires_at > NOW()
                 ORDER BY organization_id, created_at DESC, id DESC
             ) AND accepted_at IS NULL AND expires_at > NOW()
             ORDER BY organization_id FOR UPDATE",
        )
        .bind(email)
        .fetch_all(&mut *tx)
        .await?
    } else {
        Vec::new()
    };

    let (user_id, email) = if let Some(account) = existing {
        account
    } else {
        let Some(email) = verified_email else {
            return Ok(None);
        };
        if invites.is_empty() && !open_join {
            return Ok(None);
        }
        let default_role = invites
            .iter()
            .find(|(_, organization, _, _)| organization == DEFAULT_ORGANIZATION_ID)
            .map_or(("viewer", "[]"), |(_, _, role, capabilities)| {
                (role.as_str(), capabilities.as_str())
            });
        // The compatibility trigger must not enroll a user from a secondary
        // organization's invitation into the default workspace.
        sqlx::query("SET LOCAL codasaurus.explicit_oidc_membership = 'on'")
            .execute(&mut *tx)
            .await?;
        let id: Option<i64> = sqlx::query_scalar(
            "INSERT INTO users (email, role, auth_provider, capabilities)
             SELECT $1, $2, 'oidc', $3
             WHERE NOT EXISTS (SELECT FROM users WHERE lower(email) = $1)
             ON CONFLICT (email) DO NOTHING RETURNING id",
        )
        .bind(email)
        .bind(default_role.0)
        .bind(default_role.1)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(id) = id else {
            // A matching email alone is insufficient to link an existing account.
            return Ok(None);
        };
        sqlx::query("INSERT INTO oidc_identities (issuer, subject, user_id) VALUES ($1, $2, $3)")
            .bind(issuer)
            .bind(subject)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        if invites.is_empty() {
            sqlx::query(
                "INSERT INTO organization_memberships (organization_id, user_id, role)
                 VALUES ($1::text::uuid, $2, 'viewer')",
            )
            .bind(DEFAULT_ORGANIZATION_ID)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        }
        (id, email.to_owned())
    };

    for (invite_id, organization_id, role, capabilities) in invites {
        let joined = sqlx::query(
            "INSERT INTO organization_memberships (organization_id, user_id, role, capabilities)
             VALUES ($1::text::uuid, $2, $3, $4) ON CONFLICT DO NOTHING",
        )
        .bind(&organization_id)
        .bind(user_id)
        .bind(role)
        .bind(capabilities)
        .execute(&mut *tx)
        .await?;
        // Consume older outstanding invitations for the same verified email so
        // membership removal cannot be undone by replaying an older invitation.
        sqlx::query(
            "UPDATE invites SET accepted_at = NOW()
             WHERE organization_id = $2::text::uuid AND accepted_at IS NULL
               AND lower(email) = (SELECT lower(email) FROM invites WHERE id = $1)",
        )
        .bind(invite_id)
        .bind(&organization_id)
        .execute(&mut *tx)
        .await?;
        if joined.rows_affected() == 1 {
            sqlx::query(
                "INSERT INTO audit_log (organization_id, event_type, actor, target_type, target_id)
                 VALUES ($1::text::uuid, 'user.accept', $2, 'invite', $3)",
            )
            .bind(organization_id)
            .bind(&email)
            .bind(invite_id)
            .execute(&mut *tx)
            .await?;
        }
    }

    let has_membership: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT FROM organization_memberships WHERE user_id = $1)",
    )
    .bind(user_id)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(has_membership.then_some(email))
}
