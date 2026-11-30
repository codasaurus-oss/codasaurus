//! Cross-tenant negative suite: a second organization must never observe or
//! mutate the bootstrap workspace, and tenant-scoped helpers must derive
//! ownership from stored rows rather than the calling context.
//!
//! Run with `CODASAURUS_TEST_DATABASE_URL` and `REDIS_URL` set. Rows use unique
//! suffixes and every tenant fixture is removed at the end of its test.

mod common;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::LazyLock;

use axum::body::Body;
use axum::extract::connect_info::MockConnectInfo;
use axum::http::{header, Request, StatusCode};
use axum::Router;
use hmac::{Hmac, Mac};
use http_body_util::BodyExt;
use sha2::Sha256;
use tower::ServiceExt;

use codasaurus::bot::queue;
use codasaurus::bot::BotConfig;
use codasaurus::db;
use codasaurus::learning::store::LearningStore;
use codasaurus::learning::{LearnedRule, RuleAction};
use codasaurus::redis::StateStore;
use codasaurus::serve;

const TEST_WEBHOOK_SECRET: &str = "cross-tenant-harness-webhook-secret";
const PASSWORD: &str = "password123";

static TEST_SERIAL: LazyLock<tokio::sync::Mutex<()>> =
    LazyLock::new(|| tokio::sync::Mutex::new(()));
static REQ_SEQ: AtomicU64 = AtomicU64::new(0);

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

fn test_bot_config() -> BotConfig {
    BotConfig {
        app_id: "123456".into(),
        private_key: String::new(),
        webhook_secret: TEST_WEBHOOK_SECRET.into(),
        host: "127.0.0.1".into(),
        port: 1,
    }
}

async fn app(pool: db::DbPool) -> Router {
    let redis = StateStore::connect(&redis_url())
        .await
        .expect("connect redis test store");
    serve::build_router(pool, redis, Some(test_bot_config())).layer(MockConnectInfo(
        "127.0.0.1:0".parse::<std::net::SocketAddr>().unwrap(),
    ))
}

fn req(
    method: &str,
    uri: impl AsRef<str>,
    token: Option<&str>,
    body: Option<serde_json::Value>,
) -> Request<Body> {
    let n = REQ_SEQ.fetch_add(1, Ordering::Relaxed);
    let mut builder = Request::builder().method(method).uri(uri.as_ref()).header(
        "x-forwarded-for",
        format!("10.2.{}.{}", (n >> 8) & 255, n & 255),
    );
    if let Some(token) = token {
        builder = builder.header("cookie", format!("codasaurus_session={token}"));
    }
    let body = match body {
        Some(value) => {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            Body::from(value.to_string())
        }
        None => Body::empty(),
    };
    builder.body(body).unwrap()
}

struct Resp {
    status: StatusCode,
    body: String,
}

async fn call(app: &Router, request: Request<Body>) -> Resp {
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .to_vec();
    Resp {
        status,
        body: String::from_utf8_lossy(&bytes).to_string(),
    }
}

fn webhook_request(body: &str, event: &str, signature: &str, delivery_id: &str) -> Request<Body> {
    let n = REQ_SEQ.fetch_add(1, Ordering::Relaxed);
    Request::builder()
        .method("POST")
        .uri("/webhook")
        .header(header::CONTENT_TYPE, "application/json")
        .header("x-github-event", event)
        .header("x-github-delivery", delivery_id)
        .header("x-hub-signature-256", signature)
        .header(
            "x-forwarded-for",
            format!("10.3.{}.{}", (n >> 8) & 255, n & 255),
        )
        .body(Body::from(body.to_string()))
        .unwrap()
}

fn sign(body: &str) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(TEST_WEBHOOK_SECRET.as_bytes()).unwrap();
    mac.update(body.as_bytes());
    format!("sha256={}", hex::encode(mac.finalize().into_bytes()))
}

struct Tenant {
    organization_id: String,
    email: String,
    token: String,
}
/// Bootstrap workspace actor (the instance workspace).
async fn bootstrap_actor(pool: &db::DbPool) -> Tenant {
    let email = unique_email("bootstrap");
    db::users::create_bootstrap_owner(pool, &email, PASSWORD)
        .await
        .unwrap();
    let token = db::sessions::create_session(pool, &email).await.unwrap();
    Tenant {
        organization_id: db::DEFAULT_ORGANIZATION_ID.into(),
        email,
        token,
    }
}

/// Second organization with an actor who is a member of that organization only.
async fn seed_tenant(pool: &db::DbPool, role: &str) -> Tenant {
    let slug = unique("tenant");
    let organization_id: String = sqlx::query_scalar(
        "INSERT INTO organizations (slug, name) VALUES ($1, $1) RETURNING id::text",
    )
    .bind(&slug)
    .fetch_one(pool.as_pg())
    .await
    .expect("create second organization");
    let email = unique_email("tenant-actor");
    let user = db::users::create_user(pool, &email, PASSWORD, role)
        .await
        .unwrap();
    sqlx::query(
        "DELETE FROM organization_memberships
         WHERE organization_id = $1::text::uuid AND user_id = $2",
    )
    .bind(db::DEFAULT_ORGANIZATION_ID)
    .bind(user.id)
    .execute(pool.as_pg())
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO organization_memberships (organization_id, user_id, role)
         VALUES ($1::text::uuid, $2, $3)",
    )
    .bind(&organization_id)
    .bind(user.id)
    .bind(role)
    .execute(pool.as_pg())
    .await
    .unwrap();
    let token = db::sessions::create_session(pool, &email).await.unwrap();
    Tenant {
        organization_id,
        email,
        token,
    }
}

async fn cleanup_tenant(pool: &db::DbPool, tenant: &Tenant) {
    if tenant.organization_id == db::DEFAULT_ORGANIZATION_ID {
        return;
    }
    let _ = sqlx::query("DELETE FROM sessions WHERE organization_id = $1::text::uuid")
        .bind(&tenant.organization_id)
        .execute(pool.as_pg())
        .await;
    let _ =
        sqlx::query("DELETE FROM organization_memberships WHERE organization_id = $1::text::uuid")
            .bind(&tenant.organization_id)
            .execute(pool.as_pg())
            .await;
    let _ = sqlx::query("DELETE FROM organization_config WHERE organization_id = $1::text::uuid")
        .bind(&tenant.organization_id)
        .execute(pool.as_pg())
        .await;
    let _ = sqlx::query("DELETE FROM organizations WHERE id = $1::text::uuid")
        .bind(&tenant.organization_id)
        .execute(pool.as_pg())
        .await;
}

async fn seed_repo(pool: &db::DbPool, organization_id: &str) -> db::models::Repo {
    let name = unique("repo");
    db::repos::create_repo(
        pool,
        organization_id,
        &db::models::RepoCreate {
            github_id: Some((uuid::Uuid::new_v4().as_u128() & 0x7fff_ffff_ffff_ffff) as i64),
            full_name: format!("acme/{name}"),
            owner: "acme".into(),
            name,
            default_branch: Some("main".into()),
            installation_id: 0,
            private: false,
        },
    )
    .await
    .unwrap()
}

async fn seed_review(pool: &db::DbPool, repo_id: i64, title: &str) -> db::models::Review {
    db::reviews::create_review(
        pool,
        &db::models::ReviewCreate {
            repo_id,
            pr_number: REQ_SEQ.fetch_add(1, Ordering::Relaxed) as i64 + 20_000,
            pr_title: Some(title.into()),
            pr_author: Some("dev".into()),
            pr_base_branch: Some("main".into()),
            pr_head_branch: Some("feature".into()),
            pr_head_sha: Some(uuid::Uuid::new_v4().simple().to_string()),
        },
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn cross_tenant_repo_read_is_denied() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let a = bootstrap_actor(&pool).await;
    let b = seed_tenant(&pool, "viewer").await;
    let repo = seed_repo(&pool, &a.organization_id).await;
    let app = app(pool.clone()).await;

    let read = call(
        &app,
        req(
            "GET",
            format!("/api/repos/{}", repo.id),
            Some(&b.token),
            None,
        ),
    )
    .await;
    assert_eq!(read.status, StatusCode::NOT_FOUND, "{}", read.body);

    let list = call(&app, req("GET", "/api/repos", Some(&b.token), None)).await;
    assert_eq!(list.status, StatusCode::OK, "{}", list.body);
    assert!(
        !list.body.contains(&repo.full_name),
        "second organization saw the bootstrap repository: {}",
        list.body
    );

    db::repos::delete_repo(&pool, &a.organization_id, repo.id)
        .await
        .unwrap();
    cleanup_tenant(&pool, &b).await;
}

#[tokio::test]
async fn cross_tenant_review_read_is_denied() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let a = bootstrap_actor(&pool).await;
    let b = seed_tenant(&pool, "viewer").await;
    let repo = seed_repo(&pool, &a.organization_id).await;
    let title = unique("bootstrap-review-title");
    let review = seed_review(&pool, repo.id, &title).await;
    let marker = unique("bootstrap-finding-marker");
    sqlx::query(
        "INSERT INTO findings (organization_id, review_id, file_path, severity, detector, message)
         VALUES ($1::text::uuid, $2, 'src/secret.rs', 'warning', 'secrets', $3)",
    )
    .bind(&a.organization_id)
    .bind(review.id)
    .bind(&marker)
    .execute(pool.as_pg())
    .await
    .unwrap();
    let app = app(pool.clone()).await;

    for path in [
        format!("/api/reviews/{}", review.id),
        format!("/api/reviews/{}/findings", review.id),
        format!("/api/reviews/{}/sarif", review.id),
    ] {
        let resp = call(&app, req("GET", &path, Some(&b.token), None)).await;
        assert_eq!(resp.status, StatusCode::NOT_FOUND, "{path}: {}", resp.body);
        assert!(!resp.body.contains(&title), "{path}: {}", resp.body);
        assert!(!resp.body.contains(&marker), "{path}: {}", resp.body);
    }

    let list = call(&app, req("GET", "/api/reviews", Some(&b.token), None)).await;
    assert_eq!(list.status, StatusCode::OK, "{}", list.body);
    assert!(!list.body.contains(&title), "{}", list.body);

    db::repos::delete_repo(&pool, &a.organization_id, repo.id)
        .await
        .unwrap();
    cleanup_tenant(&pool, &b).await;
}

#[tokio::test]
async fn cross_tenant_repo_mutation_is_denied() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let a = bootstrap_actor(&pool).await;
    let b = seed_tenant(&pool, "owner").await;
    let repo = seed_repo(&pool, &a.organization_id).await;
    db::repos::update_repo(&pool, &a.organization_id, repo.id, None, Some(true), None)
        .await
        .unwrap();
    let app = app(pool.clone()).await;

    let update = call(
        &app,
        req(
            "PUT",
            format!("/api/repos/{}", repo.id),
            Some(&b.token),
            Some(serde_json::json!({"active": false})),
        ),
    )
    .await;
    assert_eq!(update.status, StatusCode::NOT_FOUND, "{}", update.body);

    let delete = call(
        &app,
        req(
            "DELETE",
            format!("/api/repos/{}", repo.id),
            Some(&b.token),
            None,
        ),
    )
    .await;
    assert_eq!(delete.status, StatusCode::NOT_FOUND, "{}", delete.body);

    let unchanged = db::repos::get_organization_repo(&pool, &a.organization_id, repo.id)
        .await
        .unwrap()
        .expect("bootstrap repository still exists");
    assert!(unchanged.active, "second organization changed the repo");

    db::repos::delete_repo(&pool, &a.organization_id, repo.id)
        .await
        .unwrap();
    cleanup_tenant(&pool, &b).await;
}

#[tokio::test]
async fn cross_tenant_active_organization_switch_is_denied() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let a = bootstrap_actor(&pool).await;
    let b = seed_tenant(&pool, "owner").await;
    let app = app(pool.clone()).await;

    let switch = call(
        &app,
        req(
            "PUT",
            "/api/organizations/active",
            Some(&a.token),
            Some(serde_json::json!({"organization_id": b.organization_id})),
        ),
    )
    .await;
    assert_eq!(switch.status, StatusCode::NOT_FOUND, "{}", switch.body);

    let me = call(&app, req("GET", "/api/auth/me", Some(&a.token), None)).await;
    assert_eq!(me.status, StatusCode::OK, "{}", me.body);
    assert!(me.body.contains(&a.email), "{}", me.body);

    let organizations = call(&app, req("GET", "/api/organizations", Some(&a.token), None)).await;
    assert_eq!(
        organizations.status,
        StatusCode::OK,
        "{}",
        organizations.body
    );
    assert!(
        organizations.body.contains(&format!(
            "\"active_organization_id\":\"{}\"",
            a.organization_id
        )),
        "{}",
        organizations.body
    );

    let missing = call(
        &app,
        req(
            "PUT",
            "/api/organizations/active",
            Some(&b.token),
            Some(serde_json::json!({"organization_id": uuid::Uuid::new_v4()})),
        ),
    )
    .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND, "{}", missing.body);

    cleanup_tenant(&pool, &b).await;
}

#[tokio::test]
async fn cross_tenant_learning_state_is_denied() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let a = bootstrap_actor(&pool).await;
    let b = seed_tenant(&pool, "owner").await;
    let rule_id = unique("tenant-rule");
    LearningStore::for_organization(&pool, &a.organization_id)
        .add_rule_async(&LearnedRule {
            id: rule_id.clone(),
            detector: "secrets".into(),
            file_pattern: None,
            message_pattern: None,
            action: RuleAction::Ignore,
            reason: "cross-tenant fixture".into(),
            created_at: chrono::Utc::now(),
            repo_full_name: None,
            status: "suggested".into(),
            source_count: 2,
            match_count: 0,
            last_matched_at: None,
        })
        .await
        .unwrap();
    let app = app(pool.clone()).await;

    let list = call(
        &app,
        req("GET", "/api/learning/rules", Some(&b.token), None),
    )
    .await;
    assert_eq!(list.status, StatusCode::OK, "{}", list.body);
    assert!(!list.body.contains(&rule_id), "{}", list.body);

    for (method, path) in [
        ("POST", format!("/api/learning/rules/{rule_id}/approve")),
        ("POST", format!("/api/learning/rules/{rule_id}/archive")),
        ("DELETE", format!("/api/learning/rules/{rule_id}")),
    ] {
        let resp = call(&app, req(method, &path, Some(&b.token), None)).await;
        assert_eq!(resp.status, StatusCode::NOT_FOUND, "{path}: {}", resp.body);
    }

    let status: String = sqlx::query_scalar(
        "SELECT status FROM learned_rules WHERE organization_id = $1::text::uuid AND id = $2",
    )
    .bind(&a.organization_id)
    .bind(&rule_id)
    .fetch_one(pool.as_pg())
    .await
    .unwrap();
    assert_eq!(status, "suggested");

    sqlx::query("DELETE FROM learned_rules WHERE organization_id = $1::text::uuid AND id = $2")
        .bind(&a.organization_id)
        .bind(&rule_id)
        .execute(pool.as_pg())
        .await
        .unwrap();
    cleanup_tenant(&pool, &b).await;
}

#[tokio::test]
async fn cross_tenant_audit_and_stats_are_isolated() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let a = bootstrap_actor(&pool).await;
    let b = seed_tenant(&pool, "owner").await;
    let repo = seed_repo(&pool, &a.organization_id).await;
    let title = unique("bootstrap-stats-title");
    let _review = seed_review(&pool, repo.id, &title).await;
    let event = unique("tenant.audit.probe");
    db::audit::log_event(
        &pool,
        &a.organization_id,
        &event,
        Some("fixture"),
        None,
        None,
    )
    .await;
    let app = app(pool.clone()).await;

    let bootstrap_stats = call(&app, req("GET", "/api/stats", Some(&a.token), None)).await;
    assert_eq!(
        bootstrap_stats.status,
        StatusCode::OK,
        "{}",
        bootstrap_stats.body
    );
    assert!(
        bootstrap_stats.body.contains(&repo.full_name),
        "bootstrap stats missed its own review: {}",
        bootstrap_stats.body
    );

    let tenant_stats = call(&app, req("GET", "/api/stats", Some(&b.token), None)).await;
    assert_eq!(tenant_stats.status, StatusCode::OK, "{}", tenant_stats.body);
    assert!(
        !tenant_stats.body.contains(&repo.full_name),
        "{}",
        tenant_stats.body
    );
    assert!(!tenant_stats.body.contains(&title), "{}", tenant_stats.body);

    let bootstrap_audit = call(&app, req("GET", "/api/audit", Some(&a.token), None)).await;
    assert_eq!(
        bootstrap_audit.status,
        StatusCode::OK,
        "{}",
        bootstrap_audit.body
    );
    assert!(
        bootstrap_audit.body.contains(&event),
        "{}",
        bootstrap_audit.body
    );

    let tenant_audit = call(&app, req("GET", "/api/audit", Some(&b.token), None)).await;
    assert_eq!(tenant_audit.status, StatusCode::OK, "{}", tenant_audit.body);
    assert!(!tenant_audit.body.contains(&event), "{}", tenant_audit.body);

    db::repos::delete_repo(&pool, &a.organization_id, repo.id)
        .await
        .unwrap();
    cleanup_tenant(&pool, &b).await;
}

#[tokio::test]
async fn cross_tenant_job_replay_and_claim_are_denied() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let b = seed_tenant(&pool, "owner").await;
    let dead_repo = unique("fixture/dead-job");
    let dead_id: i64 = sqlx::query_scalar(
        "INSERT INTO review_jobs (repo, pr_number, head_sha, organization_id, status, attempts)
         VALUES ($1, 1, 'dead-head', $2::text::uuid, 'dead', 3) RETURNING id",
    )
    .bind(&dead_repo)
    .bind(db::DEFAULT_ORGANIZATION_ID)
    .fetch_one(pool.as_pg())
    .await
    .unwrap();

    assert!(
        !queue::replay_dead_job(&pool, &b.organization_id, dead_id)
            .await
            .unwrap(),
        "second organization replayed the bootstrap job"
    );
    let (status, attempts): (String, i32) =
        sqlx::query_as("SELECT status, attempts FROM review_jobs WHERE id = $1")
            .bind(dead_id)
            .fetch_one(pool.as_pg())
            .await
            .unwrap();
    assert_eq!(status, "dead");
    assert_eq!(attempts, 3);

    let live_repo = unique("fixture/live-job");
    let live_id: i64 = sqlx::query_scalar(
        "INSERT INTO review_jobs (repo, pr_number, head_sha, organization_id, status, attempts, priority)
         VALUES ($1, 1, 'live-head', $2::text::uuid, 'pending', 0, -100) RETURNING id",
    )
    .bind(&live_repo)
    .bind(db::DEFAULT_ORGANIZATION_ID)
    .fetch_one(pool.as_pg())
    .await
    .unwrap();

    let mut claimed = None;
    for _ in 0..200 {
        if let Some(job) = queue::claim_next(&pool, 600).await.unwrap() {
            if job.id == live_id {
                claimed = Some(job);
                break;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    match claimed {
        Some(job) => assert_eq!(job.organization_id, db::DEFAULT_ORGANIZATION_ID),
        None => {
            // A background worker may have won the claim; its job still carries
            // the organization stored on the row, which is the invariant here.
            let (organization_id, status): (String, String) = sqlx::query_as(
                "SELECT organization_id::text, status FROM review_jobs WHERE id = $1",
            )
            .bind(live_id)
            .fetch_one(pool.as_pg())
            .await
            .unwrap();
            assert_eq!(organization_id, db::DEFAULT_ORGANIZATION_ID);
            assert!(
                matches!(status.as_str(), "running" | "done" | "failed"),
                "job was neither claimable nor claimed: {status}"
            );
        }
    }

    for id in [dead_id, live_id] {
        sqlx::query("DELETE FROM review_jobs WHERE id = $1")
            .bind(id)
            .execute(pool.as_pg())
            .await
            .unwrap();
    }
    cleanup_tenant(&pool, &b).await;
}

#[tokio::test]
async fn cross_tenant_settings_and_credentials_are_isolated() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let a = bootstrap_actor(&pool).await;
    let b = seed_tenant(&pool, "owner").await;
    let app = app(pool.clone()).await;

    let app_config_key = unique("tenant_app_config_probe");
    let denied = call(
        &app,
        req(
            "PUT",
            format!("/api/settings/{app_config_key}"),
            Some(&b.token),
            Some(serde_json::json!({"value": "forbidden"})),
        ),
    )
    .await;
    assert_eq!(denied.status, StatusCode::FORBIDDEN, "{}", denied.body);
    let app_config_written: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM app_config WHERE key = $1)")
            .bind(&app_config_key)
            .fetch_one(pool.as_pg())
            .await
            .unwrap();
    assert!(!app_config_written, "second organization wrote app_config");

    let app_config_get = call(&app, req("GET", "/api/settings", Some(&b.token), None)).await;
    assert_eq!(
        app_config_get.status,
        StatusCode::FORBIDDEN,
        "{}",
        app_config_get.body
    );

    let probe_key = unique("tenant_probe");
    let saved = call(
        &app,
        req(
            "PUT",
            format!("/api/organizations/settings/{probe_key}"),
            Some(&b.token),
            Some(serde_json::json!({"value": "tenant-only"})),
        ),
    )
    .await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.body);

    let secret = call(
        &app,
        req(
            "PUT",
            "/api/organizations/settings/llm_api_key",
            Some(&b.token),
            Some(serde_json::json!({"value": "sk-tenant-only-secret"})),
        ),
    )
    .await;
    assert_eq!(secret.status, StatusCode::OK, "{}", secret.body);

    let tenant_settings = call(
        &app,
        req("GET", "/api/organizations/settings", Some(&b.token), None),
    )
    .await;
    assert_eq!(
        tenant_settings.status,
        StatusCode::OK,
        "{}",
        tenant_settings.body
    );
    assert!(
        tenant_settings.body.contains(&probe_key),
        "{}",
        tenant_settings.body
    );
    assert!(
        tenant_settings.body.contains("tenant-only"),
        "{}",
        tenant_settings.body
    );
    assert!(
        tenant_settings.body.contains("••••••••"),
        "{}",
        tenant_settings.body
    );
    assert!(
        !tenant_settings.body.contains("sk-tenant-only-secret"),
        "{}",
        tenant_settings.body
    );

    let bootstrap_settings = call(
        &app,
        req("GET", "/api/organizations/settings", Some(&a.token), None),
    )
    .await;
    assert_eq!(
        bootstrap_settings.status,
        StatusCode::OK,
        "{}",
        bootstrap_settings.body
    );
    assert!(
        !bootstrap_settings.body.contains(&probe_key),
        "{}",
        bootstrap_settings.body
    );
    assert!(
        !bootstrap_settings.body.contains("tenant-only"),
        "{}",
        bootstrap_settings.body
    );
    assert!(
        !bootstrap_settings.body.contains("sk-tenant-only-secret"),
        "{}",
        bootstrap_settings.body
    );

    cleanup_tenant(&pool, &b).await;
}

#[tokio::test]
async fn unsigned_installation_webhook_is_rejected() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let installation_id = (uuid::Uuid::new_v4().as_u128() & i64::MAX as u128) as i64;
    let body = serde_json::json!({
        "action": "created",
        "installation": {"id": installation_id, "account": {"login": "foreign"}},
        "repositories": [],
    })
    .to_string();
    let app = app(pool.clone()).await;

    let forged = call(
        &app,
        webhook_request(
            &body,
            "installation.created",
            "sha256=deadbeef",
            &unique("delivery"),
        ),
    )
    .await;
    assert_eq!(forged.status, StatusCode::UNAUTHORIZED, "{}", forged.body);

    let recorded: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM github_installations WHERE id = $1)")
            .bind(installation_id)
            .fetch_one(pool.as_pg())
            .await
            .unwrap();
    assert!(!recorded, "unsigned installation event was recorded");
}

#[tokio::test]
async fn second_org_webhook_enqueues_tenant_scoped_job_and_delivery() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let b = seed_tenant(&pool, "owner").await;
    let installation_id = (uuid::Uuid::new_v4().as_u128() & i64::MAX as u128) as i64;
    sqlx::query(
        "INSERT INTO github_installations (id, organization_id, status)
         VALUES ($1, $2::text::uuid, 'active')",
    )
    .bind(installation_id)
    .bind(&b.organization_id)
    .execute(pool.as_pg())
    .await
    .unwrap();
    let github_id = (uuid::Uuid::new_v4().as_u128() & 0x7fff_ffff_ffff_ffff) as i64;
    let full_name = format!("acme/{}", unique("webhook-repo"));
    sqlx::query(
        "INSERT INTO repos
            (organization_id, github_id, full_name, owner, name, default_branch,
             installation_id, private, active)
         VALUES ($1::text::uuid, $2, $3, 'acme', $4, 'main', $5, false, true)",
    )
    .bind(&b.organization_id)
    .bind(github_id)
    .bind(&full_name)
    .bind(full_name.split_once('/').unwrap().1)
    .bind(installation_id)
    .execute(pool.as_pg())
    .await
    .unwrap();

    let body = serde_json::json!({
        "action": "opened",
        "repository": {
            "id": github_id,
            "full_name": full_name,
            "default_branch": "main",
            "private": false,
        },
        "installation": {"id": installation_id},
        "pull_request": {"number": 1, "head": {"sha": "second-org-head"}},
    })
    .to_string();
    let app = app(pool.clone()).await;
    let delivery_id = unique("delivery");
    let response = call(
        &app,
        webhook_request(&body, "pull_request", &sign(&body), &delivery_id),
    )
    .await;
    assert_eq!(response.status, StatusCode::OK, "{}", response.body);
    let parsed: serde_json::Value = serde_json::from_str(&response.body).unwrap();
    let job_id = parsed["job_id"]
        .as_i64()
        .unwrap_or_else(|| panic!("webhook did not enqueue: {}", response.body));

    let job_owner: String =
        sqlx::query_scalar("SELECT organization_id::text FROM review_jobs WHERE id = $1")
            .bind(job_id)
            .fetch_one(pool.as_pg())
            .await
            .unwrap();
    assert_eq!(job_owner, b.organization_id);
    let delivery_owners: Vec<String> = sqlx::query_scalar(
        "SELECT organization_id::text FROM webhook_deliveries WHERE delivery_id = $1",
    )
    .bind(&delivery_id)
    .fetch_all(pool.as_pg())
    .await
    .unwrap();
    assert_eq!(delivery_owners, std::slice::from_ref(&b.organization_id));

    let scheduled = queue::schedule_review(
        &pool,
        &b.organization_id,
        &full_name,
        2,
        "second-org-scheduled",
        chrono::Utc::now(),
        0,
    )
    .await
    .unwrap();
    let scheduled_owner: String =
        sqlx::query_scalar("SELECT organization_id::text FROM review_jobs WHERE id = $1")
            .bind(scheduled)
            .fetch_one(pool.as_pg())
            .await
            .unwrap();
    assert_eq!(scheduled_owner, b.organization_id);

    let dead_id: i64 = sqlx::query_scalar(
        "INSERT INTO review_jobs (repo, pr_number, head_sha, organization_id, status, attempts)
         VALUES ($1, 3, 'second-org-dead', $2::text::uuid, 'dead', 3) RETURNING id",
    )
    .bind(&full_name)
    .bind(&b.organization_id)
    .fetch_one(pool.as_pg())
    .await
    .unwrap();
    assert!(
        queue::replay_dead_job(&pool, &b.organization_id, dead_id)
            .await
            .unwrap(),
        "second organization could not replay its own dead job"
    );
    let replayed_owner: String =
        sqlx::query_scalar("SELECT organization_id::text FROM review_jobs WHERE id = $1")
            .bind(dead_id)
            .fetch_one(pool.as_pg())
            .await
            .unwrap();
    assert_eq!(replayed_owner, b.organization_id);

    for statement in [
        "DELETE FROM review_jobs WHERE organization_id = $1::text::uuid",
        "DELETE FROM webhook_deliveries WHERE organization_id = $1::text::uuid",
        "DELETE FROM repos WHERE organization_id = $1::text::uuid",
        "DELETE FROM github_installations WHERE organization_id = $1::text::uuid",
    ] {
        sqlx::query(statement)
            .bind(&b.organization_id)
            .execute(pool.as_pg())
            .await
            .unwrap();
    }
    cleanup_tenant(&pool, &b).await;
}
