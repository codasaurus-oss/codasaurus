//! Local-organization onboarding: membership-gated workspace selection,
//! idempotent rebinding, local role preservation, session binding, and the
//! orgless auth boundary.
//!
//! Run with `CODASAURUS_TEST_DATABASE_URL` and, for the boundary test,
//! `REDIS_URL` pointing at disposable services.

mod common;

use std::sync::LazyLock;

use axum::body::Body;
use axum::extract::connect_info::MockConnectInfo;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use tower::ServiceExt;

use codasaurus::api::{self, AppState};
use codasaurus::db;
use codasaurus::redis::StateStore;

static TEST_SERIAL: LazyLock<tokio::sync::Mutex<()>> =
    LazyLock::new(|| tokio::sync::Mutex::new(()));

const SESSION_MAX_AGE_SECS: i64 = 604_800;

fn unique(prefix: &str) -> String {
    format!("{prefix}-{}", uuid::Uuid::new_v4().simple())
}

fn unique_email(prefix: &str) -> String {
    format!("{}@example.com", unique(prefix))
}

fn redis_url() -> String {
    std::env::var("REDIS_URL").unwrap_or_else(|_| "redis://127.0.0.1:6379".into())
}

async fn test_pool() -> db::DbPool {
    db::create_pool(&common::database_url())
        .await
        .expect("create postgres test pool")
}

async fn orgless_user(pool: &db::DbPool, prefix: &str) -> (i64, String) {
    let email = unique_email(prefix);
    let mut tx = pool.as_pg().begin().await.unwrap();
    // Suppress the default-workspace compatibility trigger, as sign-in does.
    sqlx::query("SET LOCAL codasaurus.explicit_membership = 'on'")
        .execute(&mut *tx)
        .await
        .unwrap();
    let user_id: i64 = sqlx::query_scalar(
        "INSERT INTO users (email, role, auth_provider) VALUES ($1, 'viewer', 'local')
         RETURNING id",
    )
    .bind(&email)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    (user_id, email)
}

async fn create_org(pool: &db::DbPool) -> String {
    sqlx::query_scalar("INSERT INTO organizations (slug, name) VALUES ($1, $1) RETURNING id::text")
        .bind(unique("org"))
        .fetch_one(pool.as_pg())
        .await
        .unwrap()
}

async fn add_membership(pool: &db::DbPool, organization_id: &str, user_id: i64, role: &str) {
    sqlx::query(
        "INSERT INTO organization_memberships (organization_id, user_id, role)
         VALUES ($1::text::uuid, $2, $3)",
    )
    .bind(organization_id)
    .bind(user_id)
    .bind(role)
    .execute(pool.as_pg())
    .await
    .unwrap();
}

async fn cleanup_user(pool: &db::DbPool, email: &str) {
    let _ = sqlx::query("DELETE FROM users WHERE email = $1")
        .bind(email)
        .execute(pool.as_pg())
        .await;
}

async fn cleanup_org(pool: &db::DbPool, organization_id: &str) {
    let _ =
        sqlx::query("DELETE FROM organization_memberships WHERE organization_id = $1::text::uuid")
            .bind(organization_id)
            .execute(pool.as_pg())
            .await;
    let _ = sqlx::query("DELETE FROM organizations WHERE id = $1::text::uuid")
        .bind(organization_id)
        .execute(pool.as_pg())
        .await;
}

#[tokio::test]
async fn workspace_selection_requires_membership() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let (user_id, email) = orgless_user(&pool, "membership").await;
    let organization_id = create_org(&pool).await;
    let token = db::identities::create_orgless_session(&pool, &email, SESSION_MAX_AGE_SECS)
        .await
        .unwrap();

    let bound =
        db::identities::bind_session_organization(&pool, &token, user_id, &organization_id)
            .await
            .unwrap();
    assert!(!bound, "a non-member cannot select the organization");

    let session = db::identities::onboarding_session(&pool, &token)
        .await
        .unwrap()
        .expect("orgless session survives a rejected selection");
    assert_eq!(session.organization_id, None, "the session stays orgless");

    cleanup_user(&pool, &email).await;
    cleanup_org(&pool, &organization_id).await;
}

#[tokio::test]
async fn workspace_selection_is_idempotent() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let (user_id, email) = orgless_user(&pool, "idempotent").await;
    let organization_id = create_org(&pool).await;
    add_membership(&pool, &organization_id, user_id, "owner").await;
    let token = db::identities::create_orgless_session(&pool, &email, SESSION_MAX_AGE_SECS)
        .await
        .unwrap();

    for _ in 0..2 {
        let bound =
            db::identities::bind_session_organization(&pool, &token, user_id, &organization_id)
                .await
                .unwrap();
        assert!(bound, "the existing membership allows the selection");
    }

    let memberships: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM organization_memberships
         WHERE organization_id = $1::text::uuid AND user_id = $2",
    )
    .bind(&organization_id)
    .bind(user_id)
    .fetch_one(pool.as_pg())
    .await
    .unwrap();
    assert_eq!(memberships, 1);
    let organizations: i64 = sqlx::query_scalar(
        "SELECT COUNT(DISTINCT organization_id) FROM organization_memberships WHERE user_id = $1",
    )
    .bind(user_id)
    .fetch_one(pool.as_pg())
    .await
    .unwrap();
    assert_eq!(
        organizations, 1,
        "selecting a workspace must not create another organization"
    );
    let session = db::identities::onboarding_session(&pool, &token)
        .await
        .unwrap()
        .expect("session survives binding");
    assert_eq!(
        session.organization_id.as_deref(),
        Some(organization_id.as_str())
    );

    cleanup_user(&pool, &email).await;
    cleanup_org(&pool, &organization_id).await;
}

#[tokio::test]
async fn local_membership_role_is_preserved() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let (user_id, email) = orgless_user(&pool, "roles").await;
    let organization_id = create_org(&pool).await;
    add_membership(&pool, &organization_id, user_id, "owner").await;
    let token = db::identities::create_orgless_session(&pool, &email, SESSION_MAX_AGE_SECS)
        .await
        .unwrap();

    let bound =
        db::identities::bind_session_organization(&pool, &token, user_id, &organization_id)
            .await
            .unwrap();
    assert!(bound);

    let role: String = sqlx::query_scalar(
        "SELECT role FROM organization_memberships
         WHERE organization_id = $1::text::uuid AND user_id = $2",
    )
    .bind(&organization_id)
    .bind(user_id)
    .fetch_one(pool.as_pg())
    .await
    .unwrap();
    assert_eq!(
        role, "owner",
        "binding must not remap the local membership role"
    );

    cleanup_user(&pool, &email).await;
    cleanup_org(&pool, &organization_id).await;
}

#[tokio::test]
async fn workspace_binds_the_session() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let (user_id, email) = orgless_user(&pool, "binding").await;
    let organization_id = create_org(&pool).await;
    add_membership(&pool, &organization_id, user_id, "owner").await;
    let token = db::identities::create_orgless_session(&pool, &email, SESSION_MAX_AGE_SECS)
        .await
        .unwrap();
    let session = db::identities::onboarding_session(&pool, &token)
        .await
        .unwrap()
        .expect("orgless session resolves");
    assert_eq!(session.organization_id, None);

    let bound =
        db::identities::bind_session_organization(&pool, &token, user_id, &organization_id)
            .await
            .unwrap();
    assert!(bound);

    let rebound = db::identities::onboarding_session(&pool, &token)
        .await
        .unwrap()
        .expect("session survives binding");
    assert_eq!(
        rebound.organization_id.as_deref(),
        Some(organization_id.as_str())
    );

    cleanup_user(&pool, &email).await;
    cleanup_org(&pool, &organization_id).await;
}

#[tokio::test]
async fn orgless_session_cannot_reach_tenant_routes() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let (_, email) = orgless_user(&pool, "orgless").await;
    let token = db::identities::create_orgless_session(&pool, &email, SESSION_MAX_AGE_SECS)
        .await
        .unwrap();
    let session = db::identities::onboarding_session(&pool, &token)
        .await
        .unwrap()
        .expect("orgless session resolves");
    assert_eq!(session.organization_id, None);

    let redis = StateStore::connect(&redis_url())
        .await
        .expect("connect redis test store");
    let app = api::build_router(AppState {
        pool: pool.clone(),
        redis,
    })
    .layer(MockConnectInfo(
        "127.0.0.1:0".parse::<std::net::SocketAddr>().unwrap(),
    ));
    let response = app
        .oneshot(
            Request::builder()
                .uri("/api/repos")
                .header("cookie", format!("codasaurus_session={token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let _ = response.into_body().collect().await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    cleanup_user(&pool, &email).await;
}
