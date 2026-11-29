use argon2::password_hash::rand_core::OsRng;
use argon2::password_hash::{PasswordHasher, SaltString};
use argon2::{Algorithm, Argon2, Params, PasswordHash, PasswordVerifier, Version};
use std::sync::LazyLock;

use crate::db::models::*;
use crate::db::{db_execute, db_fetch_all, db_fetch_one, db_fetch_optional, db_scalar, DbPool};

/// OWASP Password Storage Cheat Sheet minimum for Argon2id:
/// m=19456 KiB (19 MiB), t=2, p=1.
fn argon2id() -> Argon2<'static> {
    let params = Params::new(19_456, 2, 1, None).expect("OWASP Argon2id params");
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
}

static DUMMY_PASSWORD_HASH: LazyLock<String> = LazyLock::new(|| {
    let salt = SaltString::generate(&mut OsRng);
    argon2id()
        .hash_password(b"codasaurus-timing-dummy-v1", &salt)
        .map(|h| h.to_string())
        .unwrap_or_else(|_| {
            "$argon2id$v=19$m=19456,t=2,p=1$c29tZXNhbHRzb21lc2FsdA$AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"
                .into()
        })
});

pub(crate) fn hash_password(password: &str) -> Result<String, sqlx::Error> {
    let salt = SaltString::generate(&mut OsRng);
    argon2id()
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| sqlx::Error::Protocol(e.to_string()))
}

/// Shared password policy for local account creation and password changes.
pub fn validate_password_policy(password: &str, email: &str) -> Result<(), &'static str> {
    if password.len() < 10 {
        return Err("Password must be at least 10 characters");
    }
    if password.eq_ignore_ascii_case(email) {
        return Err("Password must not be the same as your email");
    }
    Ok(())
}

pub async fn create_user(
    pool: &DbPool,
    email: &str,
    password: &str,
    role: &str,
) -> Result<User, sqlx::Error> {
    create_user_with_bootstrap(pool, email, password, role, false).await
}

/// Create the onboarding account (instance bootstrap / superuser).
pub async fn create_bootstrap_owner(
    pool: &DbPool,
    email: &str,
    password: &str,
) -> Result<User, sqlx::Error> {
    create_user_with_bootstrap(pool, email, password, "owner", true).await
}

async fn create_user_with_bootstrap(
    pool: &DbPool,
    email: &str,
    password: &str,
    role: &str,
    is_bootstrap: bool,
) -> Result<User, sqlx::Error> {
    let password_hash = hash_password(password)?;
    db_fetch_one!(
        pool,
        User,
        "INSERT INTO users (email, password_hash, role, auth_provider, is_bootstrap)
         VALUES (?, ?, ?, 'local', ?) RETURNING *",
        email,
        &password_hash,
        role,
        is_bootstrap
    )
}

/// Serialize first-owner creation across processes; the advisory lock plus the
/// in-transaction recheck keep concurrent requests from creating two owners.
const FIRST_OWNER_LOCK: i64 = 0x636f6461_73617572;

/// Create the first owner atomically, failing if an owner appeared after the
/// caller's earlier check.
pub async fn create_first_owner(
    pool: &DbPool,
    email: &str,
    password: &str,
) -> Result<User, sqlx::Error> {
    let password_hash = hash_password(password)?;
    let mut tx = pool.as_pg().begin().await?;
    let user = create_first_owner_tx(&mut tx, email, &password_hash).await?;
    tx.commit().await?;
    Ok(user)
}

/// Insert the first owner inside an existing transaction. The advisory lock
/// and recheck make a second call in any transaction fail while an owner is
/// visible.
pub async fn create_first_owner_tx(
    conn: &mut sqlx::PgConnection,
    email: &str,
    password_hash: &str,
) -> Result<User, sqlx::Error> {
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(FIRST_OWNER_LOCK)
        .execute(&mut *conn)
        .await?;

    let count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE role IN ('owner', 'admin')")
            .fetch_one(&mut *conn)
            .await?;
    if count > 0 {
        return Err(sqlx::Error::Protocol("an owner already exists".into()));
    }

    sqlx::query_as(
        "INSERT INTO users (email, password_hash, role, auth_provider, is_bootstrap)
         VALUES ($1, $2, 'owner', 'local', TRUE) RETURNING *",
    )
    .bind(email)
    .bind(password_hash)
    .fetch_one(&mut *conn)
    .await
}

pub async fn verify_password(
    pool: &DbPool,
    email: &str,
    password: &str,
) -> Result<Option<UserView>, sqlx::Error> {
    Ok(verify_local_account(pool, email, password)
        .await?
        .map(|u| UserView {
            email: u.email,
            role: u.role,
            is_bootstrap: u.is_bootstrap,
        }))
}

/// Return the exact credential record checked by Argon2, for callers that must
/// compare the verified hash again when making a transactional change.
pub(crate) async fn verify_local_account(
    pool: &DbPool,
    email: &str,
    password: &str,
) -> Result<Option<User>, sqlx::Error> {
    let user = get_user_by_email(pool, email)
        .await?
        .filter(|u| u.auth_provider == "local" && !u.password_hash.is_empty());
    let expected_hash = user
        .as_ref()
        .map_or(DUMMY_PASSWORD_HASH.as_str(), |u| &u.password_hash);
    let parsed_hash =
        PasswordHash::new(expected_hash).map_err(|e| sqlx::Error::Protocol(e.to_string()))?;
    if argon2id()
        .verify_password(password.as_bytes(), &parsed_hash)
        .is_ok()
    {
        Ok(user)
    } else {
        Ok(None)
    }
}

pub async fn owner_exists(pool: &DbPool) -> Result<bool, sqlx::Error> {
    db_scalar!(
        pool,
        bool,
        "SELECT EXISTS(SELECT 1 FROM users WHERE role IN ('owner', 'admin'))"
    )
}

pub async fn owner_count(pool: &DbPool) -> Result<i64, sqlx::Error> {
    db_scalar!(
        pool,
        i64,
        "SELECT COUNT(*) FROM users WHERE role IN ('owner', 'admin')"
    )
}

pub async fn get_user_by_email(pool: &DbPool, email: &str) -> Result<Option<User>, sqlx::Error> {
    db_fetch_optional!(pool, User, "SELECT * FROM users WHERE email = ?", email)
}

pub async fn get_user_by_id(pool: &DbPool, id: i64) -> Result<Option<User>, sqlx::Error> {
    db_fetch_optional!(pool, User, "SELECT * FROM users WHERE id = ?", id)
}

pub async fn list_users(pool: &DbPool) -> Result<Vec<User>, sqlx::Error> {
    db_fetch_all!(
        pool,
        User,
        "SELECT * FROM users ORDER BY is_bootstrap DESC, created_at ASC"
    )
}

pub async fn update_user_role(pool: &DbPool, id: i64, role: &str) -> Result<User, sqlx::Error> {
    db_fetch_one!(
        pool,
        User,
        "UPDATE users SET role = ?, capabilities = CASE WHEN role = ? THEN capabilities ELSE '[]' END
         WHERE id = ? AND (NOT is_bootstrap OR ? = 'owner') RETURNING *",
        role,
        role,
        id,
        role
    )
}

/// Move the bootstrap flag to another user (must already be an owner).
pub async fn transfer_bootstrap(
    pool: &DbPool,
    from_email: &str,
    to_user_id: i64,
) -> Result<Option<User>, sqlx::Error> {
    let mut tx = pool.as_pg().begin().await?;
    // Share the organization lock used by member administration so the
    // recipient cannot lose ownership while the operator grant transfers.
    sqlx::query("SELECT id FROM organizations WHERE id = $1::text::uuid FOR UPDATE")
        .bind(super::DEFAULT_ORGANIZATION_ID)
        .fetch_one(&mut *tx)
        .await?;
    let cleared =
        sqlx::query("UPDATE users SET is_bootstrap = FALSE WHERE email = $1 AND is_bootstrap")
            .bind(from_email)
            .execute(&mut *tx)
            .await?;
    if cleared.rows_affected() == 0 {
        return Ok(None);
    }
    let target = sqlx::query_as(
        "UPDATE users u SET is_bootstrap = TRUE
         WHERE u.id = $1 AND u.email <> $2 AND EXISTS (
             SELECT FROM organization_memberships m WHERE m.user_id = u.id
               AND m.organization_id = $3::text::uuid AND m.role = 'owner'
         ) RETURNING u.*",
    )
    .bind(to_user_id)
    .bind(from_email)
    .bind(super::DEFAULT_ORGANIZATION_ID)
    .fetch_optional(&mut *tx)
    .await?;
    if target.is_some() {
        tx.commit().await?;
    } else {
        tx.rollback().await?;
    }
    Ok(target)
}

pub async fn delete_user(pool: &DbPool, id: i64) -> Result<bool, sqlx::Error> {
    let n = db_execute!(
        pool,
        "DELETE FROM users WHERE id = ? AND NOT is_bootstrap",
        id
    )?;
    Ok(n > 0)
}

/// Set password for `email`. Returns `true` if a row was updated.
pub async fn set_password(pool: &DbPool, email: &str, password: &str) -> Result<bool, sqlx::Error> {
    let password_hash = hash_password(password)?;
    let n = db_execute!(
        pool,
        "UPDATE users SET password_hash = ?, auth_provider = 'local' WHERE email = ?",
        &password_hash,
        email
    )?;
    Ok(n > 0)
}

pub async fn delete_sessions_for_email(pool: &DbPool, email: &str) -> Result<(), sqlx::Error> {
    db_execute!(pool, "DELETE FROM sessions WHERE email = ?", email)?;
    Ok(())
}
