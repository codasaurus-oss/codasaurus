//! Integration tests for auth, webhook security, config wiring, and retry helpers.
//!
//! Requires `CODASAURUS_TEST_DATABASE_URL` pointing to a dedicated disposable database.

mod common;

use axum::body::Body;
use axum::extract::connect_info::MockConnectInfo;
use axum::http::{Request, StatusCode};
use axum::response::IntoResponse;
use codasaurus::api::rbac::{require_repo_read, require_review_read};
use codasaurus::api::{self, AppState};
use codasaurus::db;
use codasaurus::retry::{github_request, RetryConfig};
use http_body_util::BodyExt;
use tower::ServiceExt;

async fn test_pool() -> db::DbPool {
    let url = common::database_url();
    db::create_pool(&url)
        .await
        .expect("create postgres test pool")
}

fn unique_email(prefix: &str) -> String {
    format!("{prefix}-{}@example.com", uuid::Uuid::new_v4().simple())
}

#[tokio::test]
async fn verified_email_links_identities_without_duplicate_accounts() {
    let pool = test_pool().await;
    let email = unique_email("oidc");
    let issuer = "https://id.example.test";
    let subject = uuid::Uuid::new_v4().to_string();
    let resolve = db::identities::resolve_oidc_sign_in;

    assert_eq!(
        resolve(&pool, issuer, &subject, None, true, "viewer")
            .await
            .unwrap(),
        None
    );
    let (invite, _) = db::invites::create_invite(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        Some(&email),
        "maintainer",
        "admin@example.test",
        7,
        r#"["repos:read"]"#,
    )
    .await
    .unwrap();
    assert_eq!(
        resolve(&pool, issuer, &subject, Some(&email), false, "viewer")
            .await
            .unwrap()
            .as_deref(),
        Some(email.as_str())
    );
    let (role, capabilities): (String, String) = sqlx::query_as(
        "SELECT m.role, m.capabilities FROM organization_memberships m
         JOIN users u ON u.id = m.user_id WHERE u.email = $1",
    )
    .bind(&email)
    .fetch_one(pool.as_pg())
    .await
    .unwrap();
    assert_eq!(role, "maintainer");
    assert_eq!(capabilities, r#"["repos:read"]"#);
    let accepted: bool =
        sqlx::query_scalar("SELECT accepted_at IS NOT NULL FROM invites WHERE id = $1")
            .bind(invite.id)
            .fetch_one(pool.as_pg())
            .await
            .unwrap();
    assert!(accepted);
    assert_eq!(
        resolve(
            &pool,
            issuer,
            &subject,
            Some("changed@example.test"),
            false,
            "viewer"
        )
        .await
        .unwrap()
        .as_deref(),
        Some(email.as_str())
    );
    assert_eq!(
        resolve(
            &pool,
            "https://other.example.test",
            &subject,
            Some(&email),
            true,
            "viewer"
        )
        .await
        .unwrap()
        .as_deref(),
        Some(email.as_str())
    );
    assert_eq!(
        resolve(
            &pool,
            issuer,
            "different-subject",
            Some(&email),
            true,
            "viewer"
        )
        .await
        .unwrap()
        .as_deref(),
        Some(email.as_str())
    );
    let users: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE lower(email) = lower($1)")
            .bind(&email)
            .fetch_one(pool.as_pg())
            .await
            .unwrap();
    assert_eq!(users, 1);
}

fn redis_url() -> String {
    std::env::var("REDIS_URL").unwrap_or_else(|_| "redis://127.0.0.1:6379".into())
}

async fn app(pool: db::DbPool) -> axum::Router {
    let redis = codasaurus::redis::StateStore::connect(&redis_url())
        .await
        .expect("connect redis test pool");
    api::build_router(AppState { pool, redis }).layer(MockConnectInfo(
        "127.0.0.1:0".parse::<std::net::SocketAddr>().unwrap(),
    ))
}

#[tokio::test]
async fn unauthenticated_settings_returns_401() {
    let pool = test_pool().await;
    let app = app(pool).await;

    let resp = app
        .oneshot(
            Request::builder()
                .uri("/api/settings")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn unauthenticated_reviews_returns_401() {
    let pool = test_pool().await;
    let app = app(pool).await;

    let resp = app
        .oneshot(
            Request::builder()
                .uri("/api/reviews")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn unauthenticated_repos_returns_401() {
    let pool = test_pool().await;
    let app = app(pool).await;

    let resp = app
        .oneshot(
            Request::builder()
                .uri("/api/repos")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn setup_status_is_public() {
    let pool = test_pool().await;
    let app = app(pool).await;

    let resp = app
        .oneshot(
            Request::builder()
                .uri("/api/setup/status")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(resp.status(), StatusCode::OK);
}

#[tokio::test]
async fn setup_admin_freeze_after_first_admin() {
    let pool = test_pool().await;
    let email = unique_email("owner");
    db::users::create_user(&pool, &email, "password123", "owner")
        .await
        .unwrap();

    let app = app(pool).await;

    let resp = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/setup/admin")
                .header("content-type", "application/json")
                .body(Body::from(
                    r#"{"email":"other@example.com","password":"password123"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn session_tokens_are_random() {
    let pool = test_pool().await;
    let email = unique_email("sess");
    db::users::create_user(&pool, &email, "password123", "owner")
        .await
        .unwrap();

    let t1 = db::sessions::create_session(&pool, &email).await.unwrap();
    let t2 = db::sessions::create_session(&pool, &email).await.unwrap();

    assert_ne!(t1, t2);
    assert_eq!(t1.len(), 64);
    assert!(t1.chars().all(|c| c.is_ascii_hexdigit()));
}

#[tokio::test]
async fn settings_requires_default_organization_membership() {
    let pool = test_pool().await;
    let email = unique_email("settings");
    db::users::create_user(&pool, &email, "password123", "owner")
        .await
        .unwrap();
    let token = db::sessions::create_session(&pool, &email).await.unwrap();

    let app = app(pool.clone()).await;
    let request = || {
        Request::builder()
            .uri("/api/settings")
            .header("cookie", format!("codasaurus_session={token}"))
            .body(Body::empty())
            .unwrap()
    };
    let resp = app.clone().oneshot(request()).await.unwrap();

    assert_eq!(resp.status(), StatusCode::OK);

    sqlx::query(
        "DELETE FROM organization_memberships
         WHERE user_id = (SELECT id FROM users WHERE email = $1)",
    )
    .bind(&email)
    .execute(pool.as_pg())
    .await
    .unwrap();

    let resp = app.clone().oneshot(request()).await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    let sessions: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sessions WHERE email = $1")
        .bind(&email)
        .fetch_one(pool.as_pg())
        .await
        .unwrap();
    assert_eq!(sessions, 0);
    assert!(matches!(
        db::sessions::create_session(&pool, &email).await,
        Err(sqlx::Error::RowNotFound)
    ));
    sqlx::query(
        "INSERT INTO organization_memberships (organization_id, user_id, role)
         SELECT $1::text::uuid, id, role FROM users WHERE email = $2",
    )
    .bind(db::DEFAULT_ORGANIZATION_ID)
    .bind(&email)
    .execute(pool.as_pg())
    .await
    .unwrap();
    let resp = app.oneshot(request()).await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn config_db_overlay_disables_secrets() {
    let pool = test_pool().await;
    db::config::set_config(&pool, "secrets_enabled", "false")
        .await
        .unwrap();

    let cfg = codasaurus::config::Config::load_for_bot(Some(&pool)).await;
    assert!(!cfg.checks.secrets);
    assert!(cfg.checks.hallucinated_imports); // default still on
}

#[tokio::test]
async fn github_jwt_rejects_bad_pem() {
    let err = codasaurus::github_jwt::create_app_jwt("123", "not-a-pem").unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("private key") || msg.contains("PEM") || msg.contains("key"),
        "unexpected error: {msg}"
    );
}

#[tokio::test]
async fn ssrf_blocks_metadata() {
    assert!(codasaurus::ssrf::validate_llm_base_url("http://169.254.169.254/", false).is_err());
    assert!(codasaurus::ssrf::validate_llm_base_url("https://api.example.com/v1", false).is_ok());
}

#[tokio::test]
async fn webhook_delivery_dedup_persists() {
    let pool = test_pool().await;
    let id = format!("delivery-{}", uuid::Uuid::new_v4());

    let sql = "INSERT INTO webhook_deliveries (delivery_id, organization_id)
         VALUES (?, ?::text::uuid) ON CONFLICT(delivery_id) DO NOTHING";
    let prepared = pool.prepare_sql(sql);
    let first = sqlx::query(&prepared)
        .bind(&id)
        .bind(codasaurus::db::DEFAULT_ORGANIZATION_ID)
        .execute(pool.as_pg())
        .await
        .unwrap()
        .rows_affected();
    assert_eq!(first, 1);

    let second = sqlx::query(&prepared)
        .bind(&id)
        .bind(codasaurus::db::DEFAULT_ORGANIZATION_ID)
        .execute(pool.as_pg())
        .await
        .unwrap()
        .rows_affected();
    assert_eq!(second, 0);
}

#[tokio::test]
async fn review_state_sha_claim_is_exclusive() {
    use codasaurus::state::ShaClaim;

    let pool = test_pool().await;
    let state =
        codasaurus::state::ReviewState::for_organization(&pool, db::DEFAULT_ORGANIZATION_ID);
    let repo = format!("owner/repo-{}", uuid::Uuid::new_v4().simple());

    let (first, second) = tokio::join!(
        state.claim_sha(&repo, 1, "abc123", false),
        state.claim_sha(&repo, 1, "abc123", false)
    );
    let outcomes = [first.unwrap(), second.unwrap()];
    assert!(outcomes.contains(&ShaClaim::Acquired));
    assert!(outcomes.contains(&ShaClaim::InProgress));
    assert!(!state.force_claim_sha(&repo, 1, "abc123").await.unwrap());
    assert!(state.try_claim_sha(&repo, 1, "def456").await.unwrap());
    assert!(state
        .set_reviewed_sha_async(&repo, 1, "abc123")
        .await
        .is_err());

    state
        .set_reviewed_sha_async(&repo, 1, "def456")
        .await
        .unwrap();
    assert_eq!(
        state.claim_sha(&repo, 1, "def456", false).await.unwrap(),
        ShaClaim::Completed
    );
    assert!(state.force_claim_sha(&repo, 1, "def456").await.unwrap());
    assert!(!state.try_claim_sha(&repo, 1, "def456").await.unwrap());
    state.release_sha_claim(&repo, 1, "def456").await.unwrap();
    assert!(state.try_claim_sha(&repo, 1, "def456").await.unwrap());
}

#[tokio::test]
async fn github_request_fails_cleanly_on_unreachable() {
    let client = reqwest::Client::new();
    let result = github_request(&RetryConfig::quick(), "test", || {
        client.get("http://127.0.0.1:1/nope")
    })
    .await;
    assert!(result.is_err());
}

#[tokio::test]
async fn viewer_cannot_write_settings() {
    let pool = test_pool().await;
    let email = unique_email("viewer");
    db::users::create_user(&pool, &email, "password123", "viewer")
        .await
        .unwrap();
    let token = db::sessions::create_session(&pool, &email).await.unwrap();
    let app = app(pool).await;

    let resp = app
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri("/api/settings/llm_api_key")
                .header("content-type", "application/json")
                .header("cookie", format!("codasaurus_session={token}"))
                .body(Body::from(r#"{"value":"disabled"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn maintainer_cannot_invite_but_can_list_repos() {
    let pool = test_pool().await;
    let email = unique_email("maint");
    db::users::create_user(&pool, &email, "password123", "maintainer")
        .await
        .unwrap();
    let token = db::sessions::create_session(&pool, &email).await.unwrap();
    let app = app(pool.clone()).await;

    let invite = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/users/invites")
                .header("content-type", "application/json")
                .header("cookie", format!("codasaurus_session={token}"))
                .body(Body::from(r#"{"role":"viewer"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(invite.status(), StatusCode::FORBIDDEN);

    let repos = app
        .oneshot(
            Request::builder()
                .uri("/api/repos")
                .header("cookie", format!("codasaurus_session={token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(repos.status(), StatusCode::OK);
}

#[tokio::test]
async fn invite_accept_creates_session_with_only_the_granted_capability() {
    let pool = test_pool().await;
    let owner_email = unique_email("owner");
    db::users::create_user(&pool, &owner_email, "password123", "owner")
        .await
        .unwrap();
    let (_invite, raw) = db::invites::create_invite(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        Some(&unique_email("guest")),
        "viewer",
        &owner_email,
        7,
        r#"{"version":1,"additional":["repos:write"]}"#,
    )
    .await
    .unwrap();
    // Re-fetch invite email from pending
    let pending = db::invites::get_pending_by_token(&pool, &raw)
        .await
        .unwrap()
        .unwrap();
    let guest_email = pending.email.clone().unwrap();

    let app = app(pool.clone()).await;
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/auth/invite/{raw}/accept"))
                .header("content-type", "application/json")
                .body(Body::from(r#"{"password":"password123"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let set_cookie = resp
        .headers()
        .get("set-cookie")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(
        set_cookie.contains("codasaurus_session="),
        "missing session cookie for {guest_email}"
    );
    let cookie = set_cookie.split(';').next().unwrap();
    let delete_missing = || {
        Request::builder()
            .method("DELETE")
            .uri("/api/repos/999999999")
            .header("cookie", cookie)
            .body(Body::empty())
            .unwrap()
    };
    let authorized = app.clone().oneshot(delete_missing()).await.unwrap();
    assert_eq!(authorized.status(), StatusCode::NOT_FOUND);
    let unrelated = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/reviews/dismiss")
                .header("cookie", cookie)
                .header("content-type", "application/json")
                .body(Body::from(r#"{"fingerprint":"abcdefgh"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unrelated.status(), StatusCode::FORBIDDEN);

    let user = db::users::get_user_by_email(&pool, &guest_email)
        .await
        .unwrap()
        .unwrap();
    db::users::update_user_role(&pool, user.id, "maintainer")
        .await
        .unwrap();
    db::users::update_user_role(&pool, user.id, "viewer")
        .await
        .unwrap();
    let revoked = app.oneshot(delete_missing()).await.unwrap();
    assert_eq!(revoked.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn cannot_remove_last_owner() {
    let pool = test_pool().await;
    let email = unique_email("solo");
    let user = db::users::create_bootstrap_owner(&pool, &email, "password123")
        .await
        .unwrap();
    let token = db::sessions::create_session(&pool, &email).await.unwrap();
    let app = app(pool).await;

    let resp = app
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri(format!("/api/users/{}", user.id))
                .header("cookie", format!("codasaurus_session={token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn admin_role_migrates_to_owner_rank() {
    assert_eq!(codasaurus::api::rbac::role_rank("admin"), 3);
    assert_eq!(codasaurus::api::rbac::normalize_role("admin"), "owner");
}

#[tokio::test]
async fn first_owner_insert_fails_when_owner_already_exists_in_transaction() {
    let pool = test_pool().await;
    let mut tx = pool.as_pg().begin().await.unwrap();
    // Other integration tests commit owners into the shared DB; neutralize them
    // in this transaction (rolled back below) to isolate the first-owner path.
    sqlx::query("UPDATE users SET role = 'viewer' WHERE role IN ('owner', 'admin')")
        .execute(&mut *tx)
        .await
        .unwrap();

    let first = db::users::create_first_owner_tx(&mut tx, "seed@example.com", "hash-1").await;
    assert!(first.is_ok());

    let second = db::users::create_first_owner_tx(&mut tx, "second@example.com", "hash-2").await;
    assert!(second.is_err());

    let count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE email = 'second@example.com'")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    assert_eq!(count, 0);
    drop(tx);
}

#[tokio::test]
async fn review_policy_and_findings_survive_a_failed_rerun() {
    let pool = test_pool().await;
    let full_name = format!("owner/repo-{}", uuid::Uuid::new_v4().simple());
    let repo = db::repos::create_repo(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        &db::models::RepoCreate {
            github_id: None,
            full_name,
            owner: "owner".into(),
            name: "repo".into(),
            default_branch: None,
            installation_id: 1,
            private: false,
        },
    )
    .await
    .unwrap();
    let review = db::models::ReviewCreate {
        repo_id: repo.id,
        pr_number: 1,
        pr_title: None,
        pr_author: None,
        pr_base_branch: None,
        pr_head_branch: None,
        pr_head_sha: Some("abc123".into()),
    };
    let original = serde_json::json!({"version": 1, "max_blocking": 0});
    let changed = serde_json::json!({"version": 1, "max_blocking": 2});

    let finding = |review_id: i64, severity: &str| db::models::FindingCreate {
        review_id,
        fingerprint: Some(format!("{review_id}:test-finding")),
        file_path: "src/main.rs".into(),
        line_start: None,
        line_end: None,
        column_start: None,
        column_end: None,
        severity: severity.into(),
        detector: "test".into(),
        rule_id: None,
        message: "msg".into(),
        suggested_fix: None,
        code_snippet: None,
        context: None,
        category: None,
        confidence: None,
        judge_rationale: None,
    };

    let review_id = db::reviews::record_completed_review(&pool, &review, &original, false, |id| {
        vec![finding(id, "info")]
    })
    .await
    .unwrap();

    let next_review = db::models::ReviewCreate {
        pr_head_sha: Some("abc124".into()),
        ..review.clone()
    };
    let next_id =
        db::reviews::record_completed_review(&pool, &next_review, &changed, true, |_| Vec::new())
            .await
            .unwrap();

    // The deliberate CHECK violation must leave the entire earlier result intact.
    let result = db::reviews::record_completed_review(&pool, &review, &changed, true, |id| {
        vec![finding(id, "bogus")]
    })
    .await;
    assert!(result.is_err());

    let stored_policy = |id| {
        sqlx::query_as::<_, (String, serde_json::Value)>(
            "SELECT r.status, p.policy FROM reviews r JOIN review_policy_revisions p
               ON (r.organization_id, r.policy_revision) = (p.organization_id, p.fingerprint)
             WHERE r.id = $1",
        )
        .bind(id)
        .fetch_one(pool.as_pg())
    };
    assert_eq!(
        stored_policy(review_id).await.unwrap(),
        ("passed".into(), original.clone())
    );
    assert_eq!(
        stored_policy(next_id).await.unwrap(),
        ("failed".into(), changed)
    );
    let remaining =
        db::reviews::get_findings_for_review(&pool, db::DEFAULT_ORGANIZATION_ID, review_id)
            .await
            .unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].severity, "info");

    let mut tx = pool.as_pg().begin().await.unwrap();
    let foreign_revision = hex::encode(uuid::Uuid::new_v4().as_bytes().repeat(2));
    sqlx::query(
        "WITH other_org AS (
            INSERT INTO organizations (slug, name) VALUES ($1, 'Other') RETURNING id
         )
         INSERT INTO review_policy_revisions (organization_id, fingerprint, policy)
         SELECT id, $2, '{}'::jsonb FROM other_org",
    )
    .bind(format!("policy-{foreign_revision}"))
    .bind(&foreign_revision)
    .execute(&mut *tx)
    .await
    .unwrap();
    let rejected = sqlx::query("UPDATE reviews SET policy_revision = $2 WHERE id = $1")
        .bind(review_id)
        .bind(&foreign_revision)
        .execute(&mut *tx)
        .await
        .unwrap_err();
    assert!(rejected
        .as_database_error()
        .unwrap()
        .is_foreign_key_violation());
    tx.rollback().await.unwrap();

    let email = unique_email("policy-history");
    db::users::create_user(&pool, &email, "password123", "viewer")
        .await
        .unwrap();
    let token = db::sessions::create_session(&pool, &email).await.unwrap();
    let response = app(pool)
        .await
        .oneshot(
            Request::builder()
                .uri(format!("/api/reviews/{review_id}"))
                .header("cookie", format!("codasaurus_session={token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let payload: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(payload["effective_policy"], original);
    assert_eq!(
        payload["review"]["policy_revision"].as_str().unwrap().len(),
        64
    );
}

#[tokio::test]
async fn viewer_repo_and_review_reads_go_through_policy() {
    let pool = test_pool().await;
    let email = unique_email("viewerread");
    db::users::create_user(&pool, &email, "password123", "viewer")
        .await
        .unwrap();
    let token = db::sessions::create_session(&pool, &email).await.unwrap();

    let full_name = format!("owner/repo-{}", uuid::Uuid::new_v4().simple());
    let repo = db::repos::create_repo(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        &db::models::RepoCreate {
            github_id: None,
            full_name,
            owner: "owner".into(),
            name: "repo".into(),
            default_branch: None,
            installation_id: 1,
            private: false,
        },
    )
    .await
    .unwrap();
    let review = db::reviews::create_review(
        &pool,
        &db::models::ReviewCreate {
            repo_id: repo.id,
            pr_number: 1,
            pr_title: None,
            pr_author: None,
            pr_base_branch: None,
            pr_head_branch: None,
            pr_head_sha: Some("abc123".into()),
        },
    )
    .await
    .unwrap();

    let redis = codasaurus::redis::StateStore::connect(&redis_url())
        .await
        .expect("connect redis test pool");
    let state = AppState {
        pool: pool.clone(),
        redis,
    };

    let mut headers = axum::http::HeaderMap::new();
    headers.insert(
        axum::http::header::COOKIE,
        axum::http::HeaderValue::from_str(&format!("codasaurus_session={token}")).unwrap(),
    );

    assert!(require_repo_read(&state, &headers, repo.id).await.is_ok());
    let read = require_review_read(&state, &headers, review.id).await;
    assert!(read.is_ok());
    assert_eq!(read.unwrap().1.review.repo_id, repo.id);

    let owner = db::DEFAULT_ORGANIZATION_ID;
    let other = uuid::Uuid::new_v4().to_string();
    for (organization_id, expected) in [(owner, true), (&other, false)] {
        let repos = db::repos::list_repos(&pool, organization_id).await.unwrap();
        assert_eq!(repos.iter().any(|row| row.id == repo.id), expected);
        let reviews = db::reviews::list_reviews(
            &pool,
            organization_id,
            Some(repo.id),
            Some("pending"),
            20,
            0,
        )
        .await
        .unwrap();
        assert_eq!(
            reviews.iter().any(|row| row.review.id == review.id),
            expected
        );
        assert_eq!(
            db::reviews::count_reviews(&pool, organization_id, Some(repo.id), Some("pending"))
                .await
                .unwrap(),
            i64::from(expected),
        );
        assert_eq!(
            db::reviews::get_review_with_repo(&pool, organization_id, review.id)
                .await
                .unwrap()
                .is_some(),
            expected,
        );
    }
    assert!(!db::repos::update_repo(
        &pool,
        &other,
        repo.id,
        Some(""),
        Some(true),
        Some("wrong-branch")
    )
    .await
    .unwrap());
    assert!(!db::repos::delete_repo(&pool, &other, repo.id)
        .await
        .unwrap());
    assert!(require_repo_read(&state, &headers, repo.id).await.is_ok());

    let empty = axum::http::HeaderMap::new();
    let err = require_repo_read(&state, &empty, repo.id)
        .await
        .unwrap_err();
    assert!(matches!(err, api::errors::ApiError::Unauthorized(_)));
    let err = require_review_read(&state, &empty, review.id)
        .await
        .unwrap_err();
    assert!(matches!(err, api::errors::ApiError::Unauthorized(_)));

    let app = app(pool.clone()).await;
    let repo_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/repos/{}", repo.id))
                .header("cookie", format!("codasaurus_session={token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(repo_resp.status(), StatusCode::OK);

    let review_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/reviews/{}", review.id))
                .header("cookie", format!("codasaurus_session={token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(review_resp.status(), StatusCode::OK);

    sqlx::query("UPDATE users SET capabilities = $1 WHERE email = $2")
        .bind(r#"{"version":1,"additional":["reviews:write"]}"#)
        .bind(&email)
        .execute(pool.as_pg())
        .await
        .unwrap();
    let fingerprint = format!("{}:scope-proof", review.id);
    sqlx::query(
        "INSERT INTO findings (organization_id, review_id, fingerprint, file_path, severity, detector, message)
         VALUES ($1::text::uuid, $2, $3, 'src/lib.rs', 'info', 'scope-fixture', 'fixture')",
    )
    .bind(codasaurus::db::DEFAULT_ORGANIZATION_ID)
    .bind(review.id)
    .bind(&fingerprint)
    .execute(pool.as_pg())
    .await
    .unwrap();
    let request = |repo: &str| {
        Request::builder()
            .method("POST")
            .uri("/api/reviews/dismiss")
            .header("cookie", format!("codasaurus_session={token}"))
            .header("content-type", "application/json")
            .body(Body::from(
                serde_json::json!({"fingerprint": fingerprint, "repo": repo, "file": "forged"})
                    .to_string(),
            ))
            .unwrap()
    };
    let wrong_repo = app.clone().oneshot(request("other/repo")).await.unwrap();
    assert_eq!(wrong_repo.status(), StatusCode::NOT_FOUND);
    let valid = app.oneshot(request(&repo.full_name)).await.unwrap();
    assert_eq!(valid.status(), StatusCode::OK);
    let file: String = sqlx::query_scalar(
        "SELECT file FROM dismissed_findings WHERE repo_full_name = $1 AND fingerprint = 'scope-proof'",
    )
    .bind(&repo.full_name)
    .fetch_one(pool.as_pg())
    .await
    .unwrap();
    assert_eq!(file, "src/lib.rs");
}

#[tokio::test]
async fn sqlx_error_body_omits_database_detail() {
    let err: api::errors::ApiError = sqlx::Error::Protocol("secret_column detail".into()).into();
    let body = String::from_utf8(
        err.into_response()
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    assert!(
        !body.contains("secret_column detail"),
        "response leaked database detail: {body}"
    );
    assert_eq!(body, r#"{"error":"Internal server error"}"#);
}

#[tokio::test]
async fn unauthenticated_review_read_does_not_reveal_existence() {
    let pool = test_pool().await;
    let repo = db::repos::create_repo(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        &db::models::RepoCreate {
            github_id: None,
            full_name: format!("owner/repo-{}", uuid::Uuid::new_v4().simple()),
            owner: "owner".into(),
            name: "repo".into(),
            default_branch: None,
            installation_id: 1,
            private: false,
        },
    )
    .await
    .unwrap();
    let review = db::reviews::create_review(
        &pool,
        &db::models::ReviewCreate {
            repo_id: repo.id,
            pr_number: 1,
            pr_title: None,
            pr_author: None,
            pr_base_branch: None,
            pr_head_branch: None,
            pr_head_sha: Some("abc123".into()),
        },
    )
    .await
    .unwrap();

    let redis = codasaurus::redis::StateStore::connect(&redis_url())
        .await
        .expect("connect redis test pool");
    let state = AppState { pool, redis };
    let empty = axum::http::HeaderMap::new();

    let missing = require_review_read(&state, &empty, i64::MAX)
        .await
        .unwrap_err();
    assert!(
        matches!(missing, api::errors::ApiError::Unauthorized(_)),
        "missing review leaked existence: {missing:?}"
    );

    let existing = require_review_read(&state, &empty, review.id)
        .await
        .unwrap_err();
    assert!(
        matches!(existing, api::errors::ApiError::Unauthorized(_)),
        "existing review leaked existence: {existing:?}"
    );
}
