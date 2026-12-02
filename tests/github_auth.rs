//! Direct GitHub OAuth: single-use state, verified-email linking, and the
//! GitHub organization to workspace/role mapping. Run with
//! `CODASAURUS_TEST_DATABASE_URL` and `REDIS_URL` pointing at disposable services.

mod common;

use std::{sync::LazyLock, time::Duration};

use axum::{
    http::{header, StatusCode},
    response::IntoResponse,
    routing::{get, post},
    Json, Router,
};
use serde_json::{json, Value};

use codasaurus::api::github_auth::{callback_inner, success_response, GithubClient, GithubConfig};
use codasaurus::db;
use codasaurus::redis::StateStore;

static TEST_SERIAL: LazyLock<tokio::sync::Mutex<()>> =
    LazyLock::new(|| tokio::sync::Mutex::new(()));

fn emails(email: &str, verified: bool) -> Value {
    json!([{"email": email, "primary": true, "verified": verified}])
}

fn membership(role: &str, login: &str, id: i64) -> Value {
    json!({
        "state": "active",
        "role": role,
        "organization": {"login": login, "id": id}
    })
}

async fn test_pool() -> db::DbPool {
    db::create_pool(&common::database_url())
        .await
        .expect("create postgres test pool")
}

async fn test_redis() -> StateStore {
    let url = std::env::var("REDIS_URL").unwrap_or_else(|_| "redis://127.0.0.1:6379".into());
    StateStore::connect(&url)
        .await
        .expect("connect redis test store")
}

fn config() -> GithubConfig {
    GithubConfig {
        client_id: "test-client".into(),
        client_secret: "test-secret".into(),
        redirect_uri: "http://localhost:3000/api/auth/github/callback".into(),
    }
}

/// Local mock GitHub. No test needs network access or real credentials.
async fn mock_github(
    email: &str,
    verified: bool,
    orgs: Value,
) -> (String, tokio::task::JoinHandle<()>) {
    let emails = emails(email, verified);
    let token_route = post(|| async { Json(json!({"access_token": "mock-token"})) });
    let user_route = get(|| async { Json(json!({"id": 424242, "login": "octocat"})) });
    let emails_route = get({
        let emails = emails.clone();
        move || {
            let emails = emails.clone();
            async move { Json(emails) }
        }
    });
    let orgs_route = get({
        let orgs = orgs.clone();
        move || {
            let orgs = orgs.clone();
            async move { Json(orgs) }
        }
    });
    let app = Router::new()
        .route("/login/oauth/access_token", token_route)
        .route("/user", user_route)
        .route("/user/emails", emails_route)
        .route("/user/memberships/orgs", orgs_route);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock GitHub");
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (format!("http://{addr}"), handle)
}

fn client(base: &str) -> GithubClient {
    GithubClient {
        http: reqwest::Client::new(),
        api_base: base.to_owned(),
        token_url: format!("{base}/login/oauth/access_token"),
    }
}

async fn seed_state(redis: &StateStore, org: Option<&str>) -> String {
    let state = uuid::Uuid::new_v4().to_string();
    redis
        .set_ex(
            &format!("github:oauth:state:{state}"),
            org.unwrap_or(""),
            Duration::from_secs(600),
        )
        .await
        .unwrap();
    state
}

fn unique_email() -> String {
    format!("gh-oauth-{}@example.com", uuid::Uuid::new_v4().simple())
}

async fn cleanup(pool: &db::DbPool, email: &str, org_ids: &[i64]) {
    let _ = sqlx::query("DELETE FROM audit_log WHERE actor = $1")
        .bind(email)
        .execute(pool.as_pg())
        .await;
    let _ = sqlx::query("DELETE FROM users WHERE email = $1")
        .bind(email)
        .execute(pool.as_pg())
        .await;
    for id in org_ids {
        let _ = sqlx::query("DELETE FROM organizations WHERE github_org_id = $1")
            .bind(id)
            .execute(pool.as_pg())
            .await;
    }
}

#[tokio::test]
async fn state_replay_is_rejected() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let redis = test_redis().await;
    let email = unique_email();
    let org_id = 91_001_i64;
    let (base, server) =
        mock_github(&email, true, json!([membership("admin", "acme", org_id)])).await;
    let state = seed_state(&redis, None).await;

    let first = callback_inner(
        &client(&base),
        &pool,
        &redis,
        &config(),
        "code",
        &state,
        Some(&state),
    )
    .await
    .expect("first callback succeeds");
    assert!(success_response(&first).1[0]
        .1
        .contains("codasaurus_session="));

    let replay = callback_inner(
        &client(&base),
        &pool,
        &redis,
        &config(),
        "code",
        &state,
        Some(&state),
    )
    .await
    .expect_err("state must be single-use");
    let response = replay.into_response();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert!(response.headers().get(header::LOCATION).is_none());

    cleanup(&pool, &email, &[org_id]).await;
    server.abort();
}

#[tokio::test]
async fn browser_state_mismatch_is_rejected_without_consuming_state() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let redis = test_redis().await;
    let email = unique_email();
    let (base, server) =
        mock_github(&email, true, json!([membership("admin", "acme", 91_002)])).await;
    let state = seed_state(&redis, None).await;

    let err = callback_inner(
        &client(&base),
        &pool,
        &redis,
        &config(),
        "code",
        &state,
        Some("other-state"),
    )
    .await
    .expect_err("cookie must match the state parameter");
    let response = err.into_response();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert!(response.headers().get(header::LOCATION).is_none());
    let body = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    assert!(String::from_utf8_lossy(&body).contains("state mismatch"));
    assert!(
        redis
            .getdel(&format!("github:oauth:state:{state}"))
            .await
            .unwrap()
            .is_some(),
        "a mismatched browser must not burn the state"
    );

    server.abort();
}

#[tokio::test]
async fn verified_email_linking_preserves_existing_owner_and_sets_session_cookie() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let redis = test_redis().await;
    let email = unique_email();
    let org_id = 91_003_i64;
    let user_id: i64 = sqlx::query_scalar(
        "INSERT INTO users (email, role, auth_provider) VALUES ($1, 'owner', 'local') RETURNING id",
    )
    .bind(&email)
    .fetch_one(pool.as_pg())
    .await
    .unwrap();
    let (base, server) =
        mock_github(&email, true, json!([membership("member", "acme", org_id)])).await;
    let state = seed_state(&redis, None).await;

    let token = callback_inner(
        &client(&base),
        &pool,
        &redis,
        &config(),
        "code",
        &state,
        Some(&state),
    )
    .await
    .expect("existing owner can link a GitHub identity");
    let (status, headers) = success_response(&token);
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert!(headers[0]
        .1
        .contains(&format!("codasaurus_session={token}")));
    assert_eq!(headers[1].1, "/#/app/dashboard");
    let role: String = sqlx::query_scalar("SELECT role FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_one(pool.as_pg())
        .await
        .unwrap();
    assert_eq!(role, "owner", "linking must not downgrade an existing user");

    cleanup(&pool, &email, &[org_id]).await;
    server.abort();
}

#[tokio::test]
async fn no_verified_email_creates_nothing() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let redis = test_redis().await;
    let email = unique_email();
    let (base, server) =
        mock_github(&email, false, json!([membership("admin", "acme", 91_004)])).await;
    let state = seed_state(&redis, None).await;
    let before: i64 = sqlx::query_scalar("SELECT count(*) FROM users WHERE email = $1")
        .bind(&email)
        .fetch_one(pool.as_pg())
        .await
        .unwrap();

    let err = callback_inner(
        &client(&base),
        &pool,
        &redis,
        &config(),
        "code",
        &state,
        Some(&state),
    )
    .await
    .expect_err("unverified email must fail");
    assert_eq!(err.into_response().status(), StatusCode::BAD_REQUEST);

    let after: i64 = sqlx::query_scalar("SELECT count(*) FROM users WHERE email = $1")
        .bind(&email)
        .fetch_one(pool.as_pg())
        .await
        .unwrap();
    assert_eq!(
        after, before,
        "no user may be created without a verified email"
    );
    server.abort();
}

#[tokio::test]
async fn admin_maps_to_owner_and_member_to_maintainer() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let redis = test_redis().await;
    for (role, expected, github_id) in [
        ("admin", "owner", 91_005_i64),
        ("member", "maintainer", 91_006_i64),
    ] {
        let email = unique_email();
        let org_login = format!("acme-{github_id}");
        let (base, server) = mock_github(
            &email,
            true,
            json!([membership(role, &org_login, github_id)]),
        )
        .await;
        let state = seed_state(&redis, None).await;
        callback_inner(
            &client(&base),
            &pool,
            &redis,
            &config(),
            "code",
            &state,
            Some(&state),
        )
        .await
        .expect("callback succeeds");
        let mapped: String = sqlx::query_scalar(
            "SELECT m.role FROM organization_memberships m
             JOIN users u ON u.id = m.user_id
             JOIN organizations o ON o.id = m.organization_id
             WHERE u.email = $1 AND o.github_org_id = $2",
        )
        .bind(&email)
        .bind(github_id)
        .fetch_one(pool.as_pg())
        .await
        .unwrap();
        assert_eq!(mapped, expected);
        cleanup(&pool, &email, &[github_id]).await;
        server.abort();
    }
}

#[tokio::test]
async fn selected_org_login_chooses_that_membership() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let redis = test_redis().await;
    let email = unique_email();
    let admin_id = 91_007_i64;
    let member_id = 91_008_i64;
    let (base, server) = mock_github(
        &email,
        true,
        json!([
            membership("admin", "first-org", admin_id),
            membership("member", "second-org", member_id),
        ]),
    )
    .await;
    let state = seed_state(&redis, Some("second-org")).await;
    callback_inner(
        &client(&base),
        &pool,
        &redis,
        &config(),
        "code",
        &state,
        Some(&state),
    )
    .await
    .expect("selected membership is active");
    let mapped: String = sqlx::query_scalar(
        "SELECT m.role FROM organization_memberships m
         JOIN users u ON u.id = m.user_id
         JOIN organizations o ON o.id = m.organization_id
         WHERE u.email = $1 AND o.github_org_id = $2",
    )
    .bind(&email)
    .bind(member_id)
    .fetch_one(pool.as_pg())
    .await
    .unwrap();
    assert_eq!(mapped, "maintainer");
    let admin_org: Option<i64> =
        sqlx::query_scalar("SELECT github_org_id FROM organizations WHERE github_org_id = $1")
            .bind(admin_id)
            .fetch_optional(pool.as_pg())
            .await
            .unwrap();
    assert_eq!(admin_org, None, "the unselected org must not be created");
    cleanup(&pool, &email, &[admin_id, member_id]).await;
    server.abort();
}
