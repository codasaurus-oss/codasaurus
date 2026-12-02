//! End-to-end HTTP harness: every backend route against real Postgres + Redis.
//!
//! Run with `CODASAURUS_TEST_DATABASE_URL` and `REDIS_URL` set. All rows use unique suffixes so
//! the suite can share one database. Tests are serialized because the app sets
//! process-wide OIDC/GitHub configuration.

mod common;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::LazyLock;

use axum::body::Body;
use axum::extract::connect_info::MockConnectInfo;
use axum::http::{header, HeaderMap, Request, StatusCode};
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

const TEST_WEBHOOK_SECRET: &str = "full-backend-harness-webhook-secret";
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
    let url = common::database_url();
    db::create_pool(&url)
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

fn cli_output(args: &[&str]) -> (std::process::ExitStatus, String) {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_codasaurus"))
        .args(args)
        .env("DATABASE_URL", common::database_url())
        .output()
        .expect("run codasaurus cli");
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    (output.status, combined)
}

/// One-shot HTTP endpoint so the health CLI exercises a successful response.
fn health_fixture() -> (u16, std::thread::JoinHandle<()>) {
    use std::io::{Read, Write};
    use std::time::{Duration, Instant};

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind health fixture");
    let port = listener
        .local_addr()
        .expect("health fixture address")
        .port();
    listener
        .set_nonblocking(true)
        .expect("health fixture nonblocking");
    let handle = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let mut request = [0u8; 1024];
                    let _ = stream.read(&mut request);
                    let body = r#"{"status":"ok","db":true}"#;
                    let response = format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    stream
                        .write_all(response.as_bytes())
                        .expect("write health fixture response");
                    return;
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    if Instant::now() > deadline {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) => panic!("health fixture accept failed: {error}"),
            }
        }
    });
    (port, handle)
}

async fn app(pool: db::DbPool) -> Router {
    let redis = StateStore::connect(&redis_url())
        .await
        .expect("connect redis test store");
    codasaurus::serve::build_router(pool, redis, Some(test_bot_config())).layer(MockConnectInfo(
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
        format!("10.0.{}.{}", (n >> 8) & 255, n & 255),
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
    headers: HeaderMap,
    body: String,
}

async fn call(app: &Router, request: Request<Body>) -> Resp {
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .to_vec();
    Resp {
        status,
        headers,
        body: String::from_utf8_lossy(&bytes).to_string(),
    }
}

async fn assert_unauthorized(app: &Router, method: &str, uri: &str) {
    let resp = call(app, req(method, uri, None, None)).await;
    assert_eq!(
        resp.status,
        StatusCode::UNAUTHORIZED,
        "{method} {uri} -> {} {}",
        resp.status,
        resp.body
    );
    assert!(
        resp.body.contains("Authentication required"),
        "{method} {uri} body: {}",
        resp.body
    );
}

fn assert_clean_error(resp: &Resp, context: &str) {
    assert!(
        resp.status.is_client_error(),
        "{context}: unexpected status {} {}",
        resp.status,
        resp.body
    );
    let lower = resp.body.to_ascii_lowercase();
    assert!(
        !lower.contains("panicked") && !lower.contains("stack backtrace"),
        "{context}: stack trace leaked: {}",
        resp.body
    );
    assert!(
        !lower.contains("internal server error"),
        "{context}: internal detail leaked: {}",
        resp.body
    );
}

async fn seed_user(pool: &db::DbPool, role: &str) -> (String, String, i64) {
    let email = unique_email(role);
    let user = db::users::create_user(pool, &email, PASSWORD, role)
        .await
        .unwrap();
    let token = db::sessions::create_session(pool, &email).await.unwrap();
    (email, token, user.id)
}

async fn seed_operator(pool: &db::DbPool) -> String {
    let email = unique_email("operator");
    db::users::create_bootstrap_owner(pool, &email, PASSWORD)
        .await
        .unwrap();
    db::sessions::create_session(pool, &email).await.unwrap()
}

async fn seed_repo(pool: &db::DbPool) -> db::models::Repo {
    let name = unique("repo");
    db::repos::create_repo(
        pool,
        db::DEFAULT_ORGANIZATION_ID,
        &db::models::RepoCreate {
            github_id: Some((uuid::Uuid::new_v4().as_u128() & 0x7fff_ffff_ffff_ffff) as i64),
            full_name: format!("acme/{name}"),
            owner: "acme".into(),
            name,
            default_branch: Some("main".into()),
            installation_id: 42,
            private: false,
        },
    )
    .await
    .unwrap()
}

async fn seed_review(pool: &db::DbPool, repo_id: i64) -> db::models::Review {
    db::reviews::create_review(
        pool,
        &db::models::ReviewCreate {
            repo_id,
            pr_number: REQ_SEQ.fetch_add(1, Ordering::Relaxed) as i64 + 10_000,
            pr_title: Some("Add feature".into()),
            pr_author: Some("dev".into()),
            pr_base_branch: Some("main".into()),
            pr_head_branch: Some("feature".into()),
            pr_head_sha: Some(uuid::Uuid::new_v4().simple().to_string()),
        },
    )
    .await
    .unwrap()
}

async fn seed_rule(pool: &db::DbPool, status: &str) -> String {
    let id = unique("rule");
    let rule = LearnedRule {
        id: id.clone(),
        detector: "secrets".into(),
        file_pattern: None,
        message_pattern: None,
        action: RuleAction::Ignore,
        reason: "harness fixture".into(),
        created_at: chrono::Utc::now(),
        repo_full_name: None,
        status: status.into(),
        source_count: 3,
        match_count: 0,
        last_matched_at: None,
    };
    LearningStore::for_organization(pool, db::DEFAULT_ORGANIZATION_ID)
        .add_rule_async(&rule)
        .await
        .unwrap();
    id
}

async fn scalar_int(pool: &db::DbPool, sql: &str, value: &str) -> i64 {
    let prepared = pool.prepare_sql(sql);
    sqlx::query_scalar::<_, i64>(&prepared)
        .bind(value)
        .fetch_one(pool.as_pg())
        .await
        .unwrap()
}

async fn scalar_text(pool: &db::DbPool, sql: &str, value: &str) -> String {
    let prepared = pool.prepare_sql(sql);
    sqlx::query_scalar::<_, String>(&prepared)
        .bind(value)
        .fetch_one(pool.as_pg())
        .await
        .unwrap()
}

#[tokio::test]
async fn qa_pagination_and_filter_edges() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let (_email, token, _id) = seed_user(&pool, "maintainer").await;
    let app = app(pool).await;

    for (uri, expected) in [
        ("/api/reviews?limit=-5&offset=-1", "\"limit\":1"),
        ("/api/reviews?limit=0", "\"limit\":1"),
        ("/api/reviews?limit=100000", "\"limit\":200"),
        ("/api/reviews?status=definitely-not-a-status", "\"total\":0"),
        ("/api/audit?page=0&per_page=0", "\"limit\":1"),
        ("/api/audit?page=-3&limit=-9", "\"limit\":1"),
    ] {
        let resp = call(&app, req("GET", uri, Some(&token), None)).await;
        assert!(
            resp.status.is_success(),
            "{uri} -> {} {}",
            resp.status,
            resp.body
        );
        assert!(
            resp.body.contains(expected),
            "{uri}: expected {expected} in {}",
            resp.body
        );
    }
}

#[tokio::test]
async fn qa_malformed_inputs_are_rejected_without_leaks() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let app = app(pool).await;

    let request = axum::http::Request::builder()
        .method("POST")
        .uri("/api/auth/login")
        .header("content-type", "application/json")
        .body(axum::body::Body::from("{not json"))
        .unwrap();
    let resp = call(&app, request).await;
    assert!(
        resp.status.is_client_error(),
        "malformed JSON -> {} {}",
        resp.status,
        resp.body
    );
    assert_clean_error(&resp, "malformed login JSON");

    let missing = call(&app, req("GET", "/api/reviews/not-a-number", None, None)).await;
    assert!(
        missing.status.is_client_error(),
        "bad id -> {} {}",
        missing.status,
        missing.body
    );
    assert_clean_error(&missing, "non numeric review id");
}

#[tokio::test]
async fn qa_nonexistent_resources_return_not_found() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let (_email, token, _id) = seed_user(&pool, "owner").await;
    let app = app(pool).await;

    for uri in ["/api/reviews/999999999", "/api/repos/999999999"] {
        let resp = call(&app, req("GET", uri, Some(&token), None)).await;
        assert_eq!(resp.status, StatusCode::NOT_FOUND, "{uri} -> {}", resp.body);
        assert_clean_error(&resp, uri);
    }
    let resp = call(
        &app,
        req("DELETE", "/api/users/999999999", Some(&token), None),
    )
    .await;
    assert_eq!(resp.status, StatusCode::NOT_FOUND, "{}", resp.body);
    assert_clean_error(&resp, "missing user");
}

#[tokio::test]
async fn qa_webhook_edge_cases() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let app = app(pool).await;
    let body = serde_json::json!({"action": "opened"}).to_string();

    let signed = |delivery: &str, secret: &str| {
        let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).unwrap();
        mac.update(body.as_bytes());
        let sig = format!("sha256={}", hex::encode(mac.finalize().into_bytes()));
        axum::http::Request::builder()
            .method("POST")
            .uri("/webhook")
            .header("content-type", "application/json")
            .header("x-github-event", "pull_request")
            .header("x-github-delivery", delivery)
            .header("x-hub-signature-256", sig)
            .body(axum::body::Body::from(body.clone()))
            .unwrap()
    };

    let bad = signed("qa-bad-signature", "wrong-secret");
    let resp = call(&app, bad).await;
    assert_eq!(resp.status, StatusCode::UNAUTHORIZED, "{}", resp.body);

    let mut no_delivery = signed("qa-no-delivery", TEST_WEBHOOK_SECRET);
    no_delivery.headers_mut().remove("x-github-delivery");
    let resp = call(&app, no_delivery).await;
    assert_eq!(resp.status, StatusCode::BAD_REQUEST, "{}", resp.body);

    let ping_body = serde_json::json!({"zen": "ok"}).to_string();
    let mut mac = Hmac::<Sha256>::new_from_slice(TEST_WEBHOOK_SECRET.as_bytes()).unwrap();
    mac.update(ping_body.as_bytes());
    let ping = axum::http::Request::builder()
        .method("POST")
        .uri("/webhook")
        .header("content-type", "application/json")
        .header("x-github-event", "ping")
        .header(
            "x-github-delivery",
            format!("qa-ping-{}", uuid::Uuid::new_v4().simple()),
        )
        .header(
            "x-hub-signature-256",
            format!("sha256={}", hex::encode(mac.finalize().into_bytes())),
        )
        .body(axum::body::Body::from(ping_body))
        .unwrap();
    let resp = call(&app, ping).await;
    assert_eq!(resp.status, StatusCode::OK, "{}", resp.body);
    assert!(resp.body.contains("ping"), "{}", resp.body);
}

#[tokio::test]
async fn public_endpoints_health_docs_branding() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let app = app(pool).await;

    let health = call(&app, req("GET", "/health", None, None)).await;
    assert_eq!(health.status, StatusCode::OK, "{}", health.body);
    assert!(health.body.contains("\"status\":\"ok\""), "{}", health.body);
    assert!(health.body.contains("\"db\":true"), "{}", health.body);

    let ready = call(&app, req("GET", "/health/ready", None, None)).await;
    assert_eq!(ready.status, StatusCode::OK, "{}", ready.body);
    assert!(ready.body.contains("\"ready\":true"), "{}", ready.body);

    let mut docs = call(&app, req("GET", "/api/docs", None, None)).await;
    if docs.status.is_redirection() {
        let location = docs
            .headers
            .get(header::LOCATION)
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        docs = call(&app, req("GET", location, None, None)).await;
    }
    assert_eq!(docs.status, StatusCode::OK, "{}", docs.body);
    assert!(
        docs.body.to_ascii_lowercase().contains("swagger"),
        "{}",
        docs.body
    );

    let openapi = call(&app, req("GET", "/api/openapi.json", None, None)).await;
    assert_eq!(openapi.status, StatusCode::OK, "{}", openapi.body);
    assert!(openapi.body.contains("Codasaurus API"), "{}", openapi.body);
    assert!(openapi.body.contains("/api/repos"), "{}", openapi.body);

    let logo = call(&app, req("GET", "/branding/logo.png", None, None)).await;
    assert_eq!(logo.status, StatusCode::OK, "{}", logo.body);
    assert!(
        logo.headers
            .get(header::CONTENT_TYPE)
            .unwrap()
            .to_str()
            .unwrap()
            .contains("image"),
        "{:?}",
        logo.headers
    );

    let banner = call(&app, req("GET", "/branding/review-banner.svg", None, None)).await;
    assert_eq!(banner.status, StatusCode::OK, "{}", banner.body);
    assert!(banner.body.contains("<svg"), "{}", banner.body);
}

#[tokio::test]
async fn public_endpoints_spa_fallback_and_api_404() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let app = app(pool.clone()).await;

    let spa = call(&app, req("GET", "/some/unknown/path", None, None)).await;
    assert_eq!(spa.status, StatusCode::NOT_FOUND, "{}", spa.body);

    let unauthenticated = call(&app, req("GET", "/api/some/unknown/path", None, None)).await;
    assert_eq!(
        unauthenticated.status,
        StatusCode::UNAUTHORIZED,
        "{}",
        unauthenticated.body
    );
    assert!(
        unauthenticated.body.contains("Authentication required"),
        "{}",
        unauthenticated.body
    );

    let (_email, token, _id) = seed_user(&pool, "viewer").await;
    let authenticated = call(
        &app,
        req("GET", "/api/some/unknown/path", Some(&token), None),
    )
    .await;
    assert_eq!(
        authenticated.status,
        StatusCode::NOT_FOUND,
        "{}",
        authenticated.body
    );
    assert!(
        authenticated.body.contains("\"error\":\"not_found\""),
        "{}",
        authenticated.body
    );
}

#[tokio::test]
async fn public_endpoints_metrics_token_gate() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let app = app(pool.clone()).await;

    let previous = db::config::get_config(&pool, "metrics_token")
        .await
        .unwrap();
    db::config::delete_config(&pool, "metrics_token")
        .await
        .unwrap();
    let disabled = call(&app, req("GET", "/metrics", None, None)).await;
    assert_eq!(disabled.status, StatusCode::NOT_FOUND, "{}", disabled.body);

    let token = unique("metrics-token");
    db::config::set_config(&pool, "metrics_token", &token)
        .await
        .unwrap();
    let no_auth = call(&app, req("GET", "/metrics", None, None)).await;
    assert_eq!(no_auth.status, StatusCode::UNAUTHORIZED, "{}", no_auth.body);

    let mut authorized = req("GET", "/metrics", None, None);
    authorized.headers_mut().insert(
        header::AUTHORIZATION,
        format!("Bearer {token}").parse().unwrap(),
    );
    let ok = call(&app, authorized).await;
    assert_eq!(ok.status, StatusCode::OK, "{}", ok.body);
    assert!(ok.body.contains("codasaurus_up 1"), "{}", ok.body);

    match previous {
        Some(value) => db::config::set_config(&pool, "metrics_token", &value)
            .await
            .unwrap(),
        None => db::config::delete_config(&pool, "metrics_token")
            .await
            .unwrap(),
    }
}

#[tokio::test]
async fn public_endpoints_setup_status_and_github_manifest() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    // Other serialized tests seed owners; this case needs the pre-owner wizard path.
    sqlx::query("DELETE FROM users WHERE role IN ('owner', 'admin')")
        .execute(pool.as_pg())
        .await
        .unwrap();
    let app = app(pool.clone()).await;

    let status = call(&app, req("GET", "/api/setup/status", None, None)).await;
    assert_eq!(status.status, StatusCode::OK, "{}", status.body);
    for key in ["database", "llm", "github", "admin", "complete"] {
        assert!(
            status.body.contains(&format!("\"{key}\"")),
            "{}",
            status.body
        );
    }

    let github_env = [
        "GITHUB_APP_ID",
        "GITHUB_APP_PRIVATE_KEY",
        "GITHUB_APP_PRIVATE_KEY_B64",
        "GITHUB_WEBHOOK_SECRET",
        "GITHUB_APP_SLUG",
    ];
    let saved_env: Vec<(&str, Option<std::ffi::OsString>)> = github_env
        .iter()
        .map(|key| (*key, std::env::var_os(key)))
        .collect();
    for key in github_env {
        std::env::remove_var(key);
    }

    let keys = [
        "github_app_id",
        "github_private_key",
        "github_webhook_secret",
    ];
    let saved = db::config::get_configs(&pool, &keys).await.unwrap();
    db::config::set_configs(
        &pool,
        &[
            ("github_app_id", "123"),
            ("github_private_key", "configured-key-fixture"),
            ("github_webhook_secret", "configured-secret-fixture"),
        ],
    )
    .await
    .unwrap();
    let from_db_only = call(&app, req("GET", "/api/setup/status", None, None)).await;
    assert_eq!(from_db_only.status, StatusCode::OK, "{}", from_db_only.body);
    let doc: serde_json::Value = serde_json::from_str(&from_db_only.body).unwrap();
    assert_eq!(doc["github"], false, "{}", from_db_only.body);
    assert!(!from_db_only.body.contains("configured-secret-fixture"));

    std::env::set_var("GITHUB_APP_ID", "123");
    std::env::set_var("GITHUB_APP_PRIVATE_KEY", "configured-key-fixture");
    std::env::set_var("GITHUB_WEBHOOK_SECRET", "configured-secret-fixture");
    std::env::set_var("GITHUB_APP_SLUG", "codasaurus-test");
    let from_env = call(&app, req("GET", "/api/setup/status", None, None)).await;
    assert_eq!(from_env.status, StatusCode::OK, "{}", from_env.body);
    let doc: serde_json::Value = serde_json::from_str(&from_env.body).unwrap();
    assert_eq!(doc["github"], true, "{}", from_env.body);
    assert!(!from_env.body.contains("configured-secret-fixture"));
    assert!(!from_env.body.contains("configured-key-fixture"));

    for (key, value) in saved_env {
        match value {
            Some(value) => std::env::set_var(key, value),
            None => std::env::remove_var(key),
        }
    }
    for key in keys {
        if let Some(value) = saved.get(key) {
            db::config::set_config(&pool, key, value).await.unwrap();
        } else {
            db::config::delete_config(&pool, key).await.unwrap();
        }
    }

    let page = call(
        &app,
        req("GET", "/api/setup/github/manifest-page", None, None),
    )
    .await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(
        page.body.contains("github.com/settings/apps/new"),
        "{}",
        page.body
    );

    let org_page = call(
        &app,
        req(
            "GET",
            "/api/setup/github/manifest-page?org=valid-org",
            None,
            None,
        ),
    )
    .await;
    assert_eq!(org_page.status, StatusCode::OK, "{}", org_page.body);
    assert!(
        org_page
            .body
            .contains("github.com/organizations/valid-org/settings/apps/new"),
        "{}",
        org_page.body
    );

    let manifest = call(
        &app,
        req("GET", "/api/setup/github/manifest-url", None, None),
    )
    .await;
    assert_eq!(manifest.status, StatusCode::OK, "{}", manifest.body);
    assert!(
        manifest.body.contains("hook_attributes"),
        "{}",
        manifest.body
    );
    assert!(manifest.body.contains("/webhook/"), "{}", manifest.body);

    let missing_code = call(&app, req("GET", "/api/setup/github/callback", None, None)).await;
    assert_eq!(
        missing_code.status,
        StatusCode::BAD_REQUEST,
        "{}",
        missing_code.body
    );
    assert!(
        missing_code.body.contains("Missing authorization code"),
        "{}",
        missing_code.body
    );

    let missing_state = call(
        &app,
        req("GET", "/api/setup/github/callback?code=abc123", None, None),
    )
    .await;
    assert_eq!(missing_state.status, StatusCode::BAD_REQUEST);
    let nonce = page
        .body
        .split("apps/new?state=")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    let manifest_cookie = page
        .headers
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(manifest_cookie.contains("HttpOnly"));
    assert!(manifest_cookie.contains("SameSite=Lax"));
    let with_code = call(
        &app,
        req(
            "GET",
            format!("/api/setup/github/callback?code=abc123&state={nonce}"),
            None,
            None,
        ),
    )
    .await;
    assert_eq!(with_code.status, StatusCode::OK, "{}", with_code.body);
    assert!(
        with_code.body.contains("Exchanging code with GitHub"),
        "{}",
        with_code.body
    );
    assert!(with_code.body.contains(nonce));

    // Once an owner exists, manifest generation is bootstrap-operator only.
    let viewer_token = seed_user(&pool, "viewer").await.1;
    let operator_token = seed_operator(&pool).await;
    for uri in [
        "/api/setup/github/manifest-page",
        "/api/setup/github/manifest-url",
    ] {
        let anon = call(&app, req("GET", uri, None, None)).await;
        assert_eq!(
            anon.status,
            StatusCode::UNAUTHORIZED,
            "{uri}: {}",
            anon.body
        );
        let viewer = call(&app, req("GET", uri, Some(&viewer_token), None)).await;
        assert_eq!(
            viewer.status,
            StatusCode::FORBIDDEN,
            "{uri}: {}",
            viewer.body
        );
        let operator = call(&app, req("GET", uri, Some(&operator_token), None)).await;
        assert_eq!(operator.status, StatusCode::OK, "{uri}: {}", operator.body);
    }
}

#[tokio::test]
async fn setup_endpoints_database_llm_and_deployment_public_url() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let (_email, token, _id) = seed_user(&pool, "owner").await;
    let app = app(pool.clone()).await;

    assert_unauthorized(&app, "GET", "/api/setup/database").await;
    assert_unauthorized(&app, "GET", "/api/setup/llm").await;
    assert_unauthorized(&app, "GET", "/api/setup/public-url").await;

    let db_status = call(&app, req("GET", "/api/setup/database", Some(&token), None)).await;
    assert_eq!(db_status.status, StatusCode::OK, "{}", db_status.body);
    assert!(
        db_status.body.contains("\"connected\":true"),
        "{}",
        db_status.body
    );

    let db_post = call(
        &app,
        req(
            "POST",
            "/api/setup/database",
            Some(&token),
            Some(serde_json::json!({"provider": "postgres", "url": ""})),
        ),
    )
    .await;
    assert_eq!(db_post.status, StatusCode::OK, "{}", db_post.body);
    assert!(
        db_post.body.contains("Connected to PostgreSQL"),
        "{}",
        db_post.body
    );

    let old_llm = db::config::get_config(&pool, "llm_provider").await.unwrap();
    let old_model = db::config::get_config(&pool, "llm_model").await.unwrap();
    let old_cheap = db::config::get_config(&pool, "llm_model_cheap")
        .await
        .unwrap();
    let old_embedding = db::config::get_config(&pool, "llm_embedding_model")
        .await
        .unwrap();
    let llm_get = call(&app, req("GET", "/api/setup/llm", Some(&token), None)).await;
    assert_eq!(llm_get.status, StatusCode::OK, "{}", llm_get.body);
    assert!(llm_get.body.contains("\"provider\""), "{}", llm_get.body);

    let llm_post = call(
        &app,
        req(
            "POST",
            "/api/setup/llm",
            Some(&token),
            Some(serde_json::json!({
                "provider": "litellm",
                "model": "review-alias",
                "model_cheap": "cheap-alias",
                "embedding_model": "embedding-alias"
            })),
        ),
    )
    .await;
    assert_eq!(llm_post.status, StatusCode::OK, "{}", llm_post.body);
    assert!(
        llm_post.body.contains("\"status\":\"ok\""),
        "{}",
        llm_post.body
    );
    assert_eq!(
        db::config::get_config(&pool, "llm_model")
            .await
            .unwrap()
            .as_deref(),
        Some("review-alias")
    );
    assert_eq!(
        db::config::get_config(&pool, "llm_model_cheap")
            .await
            .unwrap()
            .as_deref(),
        Some("cheap-alias")
    );
    assert_eq!(
        db::config::get_config(&pool, "llm_embedding_model")
            .await
            .unwrap()
            .as_deref(),
        Some("embedding-alias")
    );

    let llm_get = call(&app, req("GET", "/api/setup/llm", Some(&token), None)).await;
    assert_eq!(llm_get.status, StatusCode::OK, "{}", llm_get.body);
    let llm_config: serde_json::Value = serde_json::from_str(&llm_get.body).unwrap();
    assert_eq!(llm_config["model"], "review-alias");
    assert_eq!(llm_config["model_cheap"], "cheap-alias");
    assert_eq!(llm_config["embedding_model"], "embedding-alias");
    assert!(llm_config["providers"].is_array());
    assert!(llm_config["catalog"].is_array());

    let blank_post = call(
        &app,
        req(
            "POST",
            "/api/setup/llm",
            Some(&token),
            Some(serde_json::json!({
                "provider": "litellm",
                "model_cheap": "   ",
                "embedding_model": ""
            })),
        ),
    )
    .await;
    assert_eq!(blank_post.status, StatusCode::OK, "{}", blank_post.body);
    assert_eq!(
        db::config::get_config(&pool, "llm_model_cheap")
            .await
            .unwrap()
            .as_deref(),
        Some("")
    );
    assert_eq!(
        db::config::get_config(&pool, "llm_embedding_model")
            .await
            .unwrap()
            .as_deref(),
        Some("")
    );

    let old_url = db::config::get_config(&pool, "public_url").await.unwrap();
    let url_get = call(
        &app,
        req("GET", "/api/setup/public-url", Some(&token), None),
    )
    .await;
    assert_eq!(url_get.status, StatusCode::OK, "{}", url_get.body);
    let public_url: serde_json::Value = serde_json::from_str(&url_get.body).unwrap();
    let configured = std::env::var("PUBLIC_URL")
        .ok()
        .filter(|url| !url.trim().is_empty());
    let expected_url = configured
        .as_deref()
        .map(|url| url.trim_end_matches('/'))
        .unwrap_or("http://localhost:3000");
    assert_eq!(
        public_url["url"].as_str(),
        Some(expected_url),
        "{}",
        url_get.body
    );
    assert_eq!(
        public_url["source"].as_str(),
        Some(if configured.is_some() {
            "environment"
        } else {
            "default"
        }),
        "{}",
        url_get.body
    );

    let url_post = call(
        &app,
        req(
            "POST",
            "/api/setup/public-url",
            Some(&token),
            Some(serde_json::json!({"url": "http://localhost:3000"})),
        ),
    )
    .await;
    assert_eq!(
        url_post.status,
        StatusCode::BAD_REQUEST,
        "PUBLIC_URL is deployment-owned: {}",
        url_post.body
    );
    assert_eq!(
        db::config::get_config(&pool, "public_url").await.unwrap(),
        old_url,
        "the endpoint must not write the dashboard DB"
    );

    match old_embedding {
        Some(v) => db::config::set_config(&pool, "llm_embedding_model", &v)
            .await
            .unwrap(),
        None => db::config::delete_config(&pool, "llm_embedding_model")
            .await
            .unwrap(),
    }
    match old_cheap {
        Some(v) => db::config::set_config(&pool, "llm_model_cheap", &v)
            .await
            .unwrap(),
        None => db::config::delete_config(&pool, "llm_model_cheap")
            .await
            .unwrap(),
    }
    match old_model {
        Some(v) => db::config::set_config(&pool, "llm_model", &v)
            .await
            .unwrap(),
        None => db::config::delete_config(&pool, "llm_model").await.unwrap(),
    }
    match old_llm {
        Some(v) => db::config::set_config(&pool, "llm_provider", &v)
            .await
            .unwrap(),
        None => db::config::delete_config(&pool, "llm_provider")
            .await
            .unwrap(),
    }
    match old_url {
        Some(v) => db::config::set_config(&pool, "public_url", &v)
            .await
            .unwrap(),
        None => db::config::delete_config(&pool, "public_url")
            .await
            .unwrap(),
    }
}

#[tokio::test]
async fn setup_endpoints_github_and_admin_freeze() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let token = seed_operator(&pool).await;
    let (_, tenant_owner, _) = seed_user(&pool, "owner").await;
    let app = app(pool.clone()).await;

    let setup_no_auth = call(
        &app,
        req(
            "POST",
            "/api/setup/github",
            None,
            Some(serde_json::json!({
                "app_id": "123456",
                "private_key": "not-a-pem",
                "webhook_secret": "secret"
            })),
        ),
    )
    .await;
    assert_eq!(
        setup_no_auth.status,
        StatusCode::UNAUTHORIZED,
        "{}",
        setup_no_auth.body
    );
    assert!(
        setup_no_auth.body.contains("Authentication required"),
        "{}",
        setup_no_auth.body
    );

    let bad_key = call(
        &app,
        req(
            "POST",
            "/api/setup/github",
            Some(&token),
            Some(serde_json::json!({
                "app_id": "123456",
                "private_key": "not-a-pem",
                "webhook_secret": "secret"
            })),
        ),
    )
    .await;
    assert_clean_error(&bad_key, "POST /api/setup/github");
    assert!(
        bad_key.body.contains("Invalid GitHub App credentials"),
        "{}",
        bad_key.body
    );

    let new_admin = unique_email("wizard-admin");
    let no_auth = call(
        &app,
        req(
            "POST",
            "/api/setup/admin",
            None,
            Some(serde_json::json!({"email": new_admin, "password": PASSWORD})),
        ),
    )
    .await;
    assert_eq!(no_auth.status, StatusCode::UNAUTHORIZED, "{}", no_auth.body);

    let denied = call(
        &app,
        req(
            "POST",
            "/api/setup/admin",
            Some(&tenant_owner),
            Some(serde_json::json!({"email": new_admin, "password": PASSWORD})),
        ),
    )
    .await;
    assert_eq!(denied.status, StatusCode::FORBIDDEN, "{}", denied.body);

    let with_owner = call(
        &app,
        req(
            "POST",
            "/api/setup/admin",
            Some(&token),
            Some(serde_json::json!({"email": new_admin, "password": PASSWORD})),
        ),
    )
    .await;
    assert_eq!(with_owner.status, StatusCode::OK, "{}", with_owner.body);
    assert!(
        with_owner.body.contains("\"status\":\"ok\""),
        "{}",
        with_owner.body
    );
    assert!(
        db::users::get_user_by_email(&pool, &new_admin)
            .await
            .unwrap()
            .is_some(),
        "wizard-created owner was not persisted"
    );
}

#[tokio::test]
async fn auth_endpoints_login_me_logout() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let (email, _token, _id) = seed_user(&pool, "viewer").await;
    let app = app(pool).await;

    let wrong = call(
        &app,
        req(
            "POST",
            "/api/auth/login",
            None,
            Some(serde_json::json!({"email": email, "password": "wrongpassword"})),
        ),
    )
    .await;
    assert_eq!(wrong.status, StatusCode::UNAUTHORIZED, "{}", wrong.body);
    assert!(
        wrong.body.contains("Invalid email or password"),
        "{}",
        wrong.body
    );

    let login = call(
        &app,
        req(
            "POST",
            "/api/auth/login",
            None,
            Some(serde_json::json!({"email": email, "password": PASSWORD})),
        ),
    )
    .await;
    assert_eq!(login.status, StatusCode::OK, "{}", login.body);
    assert!(login.body.contains(&email), "{}", login.body);
    assert!(login.body.contains("\"role\":\"viewer\""), "{}", login.body);
    let set_cookie = login
        .headers
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(set_cookie.contains("codasaurus_session="), "{set_cookie}");
    let session = set_cookie
        .split(';')
        .next()
        .unwrap()
        .trim_start_matches("codasaurus_session=");

    let anonymous = call(&app, req("GET", "/api/auth/me", None, None)).await;
    assert_eq!(anonymous.status, StatusCode::OK, "{}", anonymous.body);
    assert!(
        anonymous.body.contains("\"authenticated\":false"),
        "{}",
        anonymous.body
    );

    let me = call(&app, req("GET", "/api/auth/me", Some(session), None)).await;
    assert_eq!(me.status, StatusCode::OK, "{}", me.body);
    assert!(me.body.contains("\"authenticated\":true"), "{}", me.body);
    assert!(me.body.contains(&email), "{}", me.body);

    let logout = call(&app, req("POST", "/api/auth/logout", Some(session), None)).await;
    assert_eq!(logout.status, StatusCode::OK, "{}", logout.body);
    assert!(logout.body.contains("\"status\":\"ok\""), "{}", logout.body);

    let after = call(&app, req("GET", "/api/auth/me", Some(session), None)).await;
    assert!(
        after.body.contains("\"authenticated\":false"),
        "{}",
        after.body
    );
}

#[tokio::test]
async fn auth_endpoints_oidc_login_callback_and_status() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let redis = StateStore::connect(&redis_url()).await.unwrap();
    let app = app(pool).await;

    let status = call(&app, req("GET", "/api/auth/oidc/status", None, None)).await;
    assert_eq!(status.status, StatusCode::OK, "{}", status.body);
    assert!(status.body.contains("\"enabled\""), "{}", status.body);

    let invalid_state = call(
        &app,
        req(
            "GET",
            "/api/auth/oidc/callback?code=abc&state=not-a-real-state",
            None,
            None,
        ),
    )
    .await;
    assert_eq!(
        invalid_state.status,
        StatusCode::BAD_REQUEST,
        "{}",
        invalid_state.body
    );
    assert!(
        invalid_state.body.contains("invalid or expired OIDC state"),
        "{}",
        invalid_state.body
    );

    let discovery = Router::new().route(
        "/.well-known/openid-configuration",
        axum::routing::get(|| async {
            axum::Json(serde_json::json!({
                "authorization_endpoint": "https://idp.example.com/authorize",
                "token_endpoint": "https://idp.example.com/token",
                "jwks_uri": "https://idp.example.com/jwks"
            }))
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, discovery).await.unwrap();
    });

    std::env::set_var("OIDC_ISSUER", format!("http://{addr}"));
    std::env::set_var("OIDC_CLIENT_ID", unique("oidc-client"));
    std::env::set_var("OIDC_CLIENT_SECRET", "harness-secret");

    let login = call(&app, req("GET", "/api/auth/oidc/login", None, None)).await;
    assert_eq!(
        login.status,
        StatusCode::TEMPORARY_REDIRECT,
        "{}",
        login.body
    );
    let location = login
        .headers
        .get(header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(location.contains("state="), "{location}");
    let state = location
        .split("state=")
        .nth(1)
        .unwrap()
        .split('&')
        .next()
        .unwrap();
    assert!(
        !state.is_empty() && state != "not-a-real-state",
        "unexpected state: {state}"
    );
    let pending = redis
        .getdel(&format!("oidc:state:{state}"))
        .await
        .unwrap()
        .expect("OIDC state must be stored in Redis");
    assert!(!pending.is_empty(), "empty PKCE verifier in Redis");

    std::env::remove_var("OIDC_ISSUER");
    std::env::remove_var("OIDC_CLIENT_ID");
    std::env::remove_var("OIDC_CLIENT_SECRET");
    server.abort();
}

#[tokio::test]
async fn oidc_login_resolves_github_to_the_stored_numeric_id() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let app = app(pool.clone()).await;
    let keys = [
        "OIDC_ISSUER",
        "OIDC_CLIENT_ID",
        "OIDC_CLIENT_SECRET",
        "OIDC_REDIRECT_URI",
        "OIDC_SCOPES",
        "ZITADEL_ISSUER",
        "ZITADEL_CLIENT_ID",
        "ZITADEL_CLIENT_SECRET",
    ];
    let previous: Vec<(&str, Option<String>)> = keys
        .iter()
        .map(|key| (*key, std::env::var(key).ok()))
        .collect();
    for key in keys {
        std::env::remove_var(key);
    }
    db::config::delete_configs(
        &pool,
        &[
            "oidc_bootstrap_issuer",
            "oidc_bootstrap_client_id",
            "oidc_bootstrap_redirect_uri",
            "oidc_bootstrap_scopes",
        ],
    )
    .await
    .unwrap();
    db::organization_secrets::delete_secret(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        "oidc_github_idp_id",
    )
    .await
    .unwrap();

    let unconfigured = call(
        &app,
        req("GET", "/api/auth/oidc/login?idp=github", None, None),
    )
    .await;
    assert_eq!(
        unconfigured.status,
        StatusCode::BAD_REQUEST,
        "{}",
        unconfigured.body
    );
    assert!(unconfigured.headers.get(header::LOCATION).is_none());

    let discovery = Router::new().route(
        "/.well-known/openid-configuration",
        axum::routing::get(|| async {
            axum::Json(serde_json::json!({
                "authorization_endpoint": "https://idp.example.com/authorize",
                "token_endpoint": "https://idp.example.com/token",
                "jwks_uri": "https://idp.example.com/jwks"
            }))
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, discovery).await.unwrap();
    });
    std::env::set_var("OIDC_ISSUER", format!("http://{addr}"));
    std::env::set_var("OIDC_CLIENT_ID", unique("numeric-idp-client"));
    std::env::set_var("OIDC_CLIENT_SECRET", "harness-secret");
    std::env::set_var(
        "OIDC_REDIRECT_URI",
        "http://127.0.0.1:3000/api/auth/oidc/callback",
    );
    std::env::set_var("OIDC_SCOPES", "openid email");

    let without_id = call(
        &app,
        req("GET", "/api/auth/oidc/login?idp=github", None, None),
    )
    .await;
    assert_eq!(
        without_id.status,
        StatusCode::TEMPORARY_REDIRECT,
        "{}",
        without_id.body
    );
    let location = without_id.headers[header::LOCATION].to_str().unwrap();
    assert!(!location.contains("idp_id="), "{location}");

    db::config::set_oidc_github_idp_id(&pool, "987654321")
        .await
        .unwrap();
    let with_id = call(
        &app,
        req("GET", "/api/auth/oidc/login?idp=github", None, None),
    )
    .await;
    assert_eq!(
        with_id.status,
        StatusCode::TEMPORARY_REDIRECT,
        "{}",
        with_id.body
    );
    assert!(with_id.headers[header::LOCATION]
        .to_str()
        .unwrap()
        .contains("idp_id=987654321"));

    db::organization_secrets::delete_secret(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        "oidc_github_idp_id",
    )
    .await
    .unwrap();
    for (key, value) in previous {
        match value {
            Some(value) => std::env::set_var(key, value),
            None => std::env::remove_var(key),
        }
    }
    server.abort();
}

#[tokio::test]
async fn zitadel_password_override_matches_status_and_unblocks_login() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let app = app(pool).await;
    let keys = [
        "CODASAURUS_AUTH_MODE",
        "CODASAURUS_ALLOW_PASSWORD_LOGIN",
        "OIDC_ISSUER",
        "OIDC_CLIENT_ID",
        "OIDC_CLIENT_SECRET",
        "OIDC_REDIRECT_URI",
        "OIDC_SCOPES",
    ];
    let previous: Vec<(&str, Option<String>)> = keys
        .iter()
        .map(|key| (*key, std::env::var(key).ok()))
        .collect();
    std::env::set_var("CODASAURUS_AUTH_MODE", "zitadel");
    std::env::set_var("OIDC_ISSUER", "https://zitadel.example.test");
    std::env::set_var("OIDC_CLIENT_ID", unique("zitadel-client"));
    std::env::set_var("OIDC_CLIENT_SECRET", "harness-secret");
    std::env::set_var(
        "OIDC_REDIRECT_URI",
        "http://127.0.0.1:3000/api/auth/oidc/callback",
    );
    std::env::set_var("OIDC_SCOPES", "openid email");
    let credentials =
        || serde_json::json!({"email": unique_email("zitadel-login"), "password": "wrong"});

    std::env::remove_var("CODASAURUS_ALLOW_PASSWORD_LOGIN");
    let status = call(&app, req("GET", "/api/auth/oidc/status", None, None)).await;
    let status: serde_json::Value = serde_json::from_str(&status.body).unwrap();
    assert_eq!(status["local_password_enabled"], false);
    let blocked = call(
        &app,
        req("POST", "/api/auth/login", None, Some(credentials())),
    )
    .await;
    assert_eq!(blocked.status, StatusCode::GONE, "{}", blocked.body);

    std::env::set_var("CODASAURUS_ALLOW_PASSWORD_LOGIN", "1");
    let status = call(&app, req("GET", "/api/auth/oidc/status", None, None)).await;
    let status: serde_json::Value = serde_json::from_str(&status.body).unwrap();
    assert_eq!(status["local_password_enabled"], true);
    let allowed = call(
        &app,
        req("POST", "/api/auth/login", None, Some(credentials())),
    )
    .await;
    assert_ne!(allowed.status, StatusCode::GONE, "{}", allowed.body);
    assert_ne!(allowed.status, StatusCode::FORBIDDEN, "{}", allowed.body);

    for (key, value) in previous {
        match value {
            Some(value) => std::env::set_var(key, value),
            None => std::env::remove_var(key),
        }
    }
}

#[tokio::test]
async fn auth_endpoints_invite_info_and_invalid_token() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let (owner_email, _token, _id) = seed_user(&pool, "owner").await;
    let guest = unique_email("guest");
    let (_invite, raw) = db::invites::create_invite(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        Some(&guest),
        "viewer",
        &owner_email,
        7,
        "[]",
    )
    .await
    .unwrap();
    let app = app(pool.clone()).await;

    let info = call(
        &app,
        req("GET", format!("/api/auth/invite/{raw}"), None, None),
    )
    .await;
    assert_eq!(info.status, StatusCode::OK, "{}", info.body);
    assert!(info.body.contains(&guest), "{}", info.body);
    assert!(info.body.contains("\"role\":\"viewer\""), "{}", info.body);

    let missing = call(&app, req("GET", "/api/auth/invite/not-a-token", None, None)).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND, "{}", missing.body);
    assert!(
        missing.body.contains("Invite not found or expired"),
        "{}",
        missing.body
    );

    let accept = call(
        &app,
        req(
            "POST",
            "/api/auth/invite/not-a-token/accept",
            None,
            Some(serde_json::json!({"password": PASSWORD})),
        ),
    )
    .await;
    assert_eq!(accept.status, StatusCode::NOT_FOUND, "{}", accept.body);
    assert!(
        accept.body.contains("Invite not found or expired"),
        "{}",
        accept.body
    );
    assert!(
        db::invites::get_pending_by_token(&pool, &raw)
            .await
            .unwrap()
            .is_some(),
        "fixture invite vanished after invalid accept"
    );
}

#[tokio::test]
async fn organization_review_profile_round_trips_and_can_be_inherited() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let (_, owner_token, _) = seed_user(&pool, "owner").await;
    let (_, viewer_token, _) = seed_user(&pool, "viewer").await;
    let repo = seed_repo(&pool).await;
    let app = app(pool.clone()).await;

    let get_settings = || req("GET", "/api/settings", Some(&owner_token), None);
    let set_profile = |value: &str, token: &str| {
        req(
            "PUT",
            "/api/settings/review_strictness",
            Some(token),
            Some(serde_json::json!({"value": value})),
        )
    };
    let original = call(&app, get_settings()).await;
    let original: serde_json::Value = serde_json::from_str(&original.body).unwrap();
    let original = original["review_strictness"].as_str().unwrap_or("");
    assert_eq!(
        call(&app, set_profile("lenient", &viewer_token))
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(&app, set_profile("lenient", &owner_token))
            .await
            .status,
        StatusCode::OK
    );
    let stored = call(&app, get_settings()).await;
    assert_eq!(stored.status, StatusCode::OK, "{}", stored.body);
    let stored: serde_json::Value = serde_json::from_str(&stored.body).unwrap();
    assert_eq!(stored["review_strictness"], "lenient");
    assert!(db::config::get_config(&pool, "review_strictness")
        .await
        .unwrap()
        .is_none());

    let preview = || {
        req(
            "GET",
            format!("/api/repos/{}", repo.id),
            Some(&viewer_token),
            None,
        )
    };
    let inherited = call(&app, preview()).await;
    assert_eq!(inherited.status, StatusCode::OK, "{}", inherited.body);
    let inherited: serde_json::Value = serde_json::from_str(&inherited.body).unwrap();
    let policy = &inherited["effective_policy"];
    assert_eq!(policy["policy"]["strictness"], "lenient");
    assert_eq!(policy["sources"]["strictness"], "organization_defaults");
    let revision = policy["organization_revision"].as_i64().unwrap();

    assert_eq!(
        call(&app, set_profile("", &owner_token)).await.status,
        StatusCode::OK
    );
    let reset = call(&app, preview()).await;
    let reset: serde_json::Value = serde_json::from_str(&reset.body).unwrap();
    assert_eq!(
        reset["effective_policy"]["sources"]["strictness"],
        "deployment_defaults"
    );
    assert_eq!(
        reset["effective_policy"]["organization_revision"],
        revision + 1
    );
    assert_eq!(
        call(&app, set_profile(original, &owner_token)).await.status,
        StatusCode::OK
    );
    db::repos::delete_repo(&pool, db::DEFAULT_ORGANIZATION_ID, repo.id)
        .await
        .unwrap();
}

#[tokio::test]
async fn repo_endpoints_list_detail_update_sync_and_delete() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let (_owner, owner_token, _) = seed_user(&pool, "owner").await;
    let (_maint, maint_token, _) = seed_user(&pool, "maintainer").await;
    let (_viewer, viewer_token, _) = seed_user(&pool, "viewer").await;
    let repo = seed_repo(&pool).await;
    let app = app(pool.clone()).await;

    assert_unauthorized(&app, "GET", "/api/repos").await;
    assert_unauthorized(&app, "POST", "/api/repos/sync").await;

    let list = call(&app, req("GET", "/api/repos", Some(&viewer_token), None)).await;
    assert_eq!(list.status, StatusCode::OK, "{}", list.body);
    assert!(list.body.contains(&repo.full_name), "{}", list.body);

    let detail = call(
        &app,
        req(
            "GET",
            format!("/api/repos/{}", repo.id),
            Some(&viewer_token),
            None,
        ),
    )
    .await;
    assert_eq!(detail.status, StatusCode::OK, "{}", detail.body);
    assert!(detail.body.contains(&repo.full_name), "{}", detail.body);

    let missing = call(
        &app,
        req("GET", "/api/repos/999999999", Some(&viewer_token), None),
    )
    .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND, "{}", missing.body);

    let forbidden = call(
        &app,
        req(
            "PUT",
            format!("/api/repos/{}", repo.id),
            Some(&viewer_token),
            Some(serde_json::json!({"config_json": "{}", "active": true})),
        ),
    )
    .await;
    assert_eq!(
        forbidden.status,
        StatusCode::FORBIDDEN,
        "{}",
        forbidden.body
    );

    let update = call(
        &app,
        req(
            "PUT",
            format!("/api/repos/{}", repo.id),
            Some(&maint_token),
            Some(serde_json::json!({"config_json": "{\"review_strictness\":\"strict\"}", "active": true})),
        ),
    )
    .await;
    assert_eq!(update.status, StatusCode::OK, "{}", update.body);
    assert!(update.body.contains("\"status\":\"ok\""), "{}", update.body);
    let updated = db::repos::get_organization_repo(&pool, db::DEFAULT_ORGANIZATION_ID, repo.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        updated.config_json.as_deref(),
        Some("{\"review_strictness\":\"strict\"}")
    );
    let preview = call(
        &app,
        req(
            "GET",
            format!("/api/repos/{}", repo.id),
            Some(&viewer_token),
            None,
        ),
    )
    .await;
    assert_eq!(preview.status, StatusCode::OK, "{}", preview.body);
    let preview: serde_json::Value = serde_json::from_str(&preview.body).unwrap();
    let effective = &preview["effective_policy"];
    assert_eq!(effective["policy"]["version"], 1);
    assert_eq!(effective["policy"]["strictness"], "strict");
    assert_eq!(effective["sources"]["strictness"], "repository");
    assert_eq!(
        effective["sources"]["quality_gate_conditions"],
        "deployment_defaults"
    );
    let pause = call(
        &app,
        req(
            "PUT",
            format!("/api/repos/{}", repo.id),
            Some(&maint_token),
            Some(serde_json::json!({"active": false})),
        ),
    )
    .await;
    assert_eq!(pause.status, StatusCode::OK, "{}", pause.body);
    let paused = db::repos::get_organization_repo(&pool, db::DEFAULT_ORGANIZATION_ID, repo.id)
        .await
        .unwrap()
        .unwrap();
    assert!(!paused.active);
    assert_eq!(paused.config_json, updated.config_json);
    assert_eq!(paused.default_branch, updated.default_branch);

    let github_keys = ["github_app_id", "github_private_key", "github_app_slug"];
    let mut saved = Vec::new();
    for key in github_keys {
        saved.push((key, db::config::get_config(&pool, key).await.unwrap()));
        db::config::delete_config(&pool, key).await.unwrap();
    }
    let sync = call(
        &app,
        req("POST", "/api/repos/sync", Some(&owner_token), None),
    )
    .await;
    for (key, value) in saved {
        match value {
            Some(value) => db::config::set_config(&pool, key, &value).await.unwrap(),
            None => db::config::delete_config(&pool, key).await.unwrap(),
        }
    }
    assert_clean_error(&sync, "POST /api/repos/sync");
    assert!(
        sync.body.contains("No GitHub App configured"),
        "{}",
        sync.body
    );

    let doomed = seed_repo(&pool).await;
    let delete = call(
        &app,
        req(
            "DELETE",
            format!("/api/repos/{}", doomed.id),
            Some(&maint_token),
            None,
        ),
    )
    .await;
    assert_eq!(delete.status, StatusCode::OK, "{}", delete.body);
    assert!(
        db::repos::get_organization_repo(&pool, db::DEFAULT_ORGANIZATION_ID, doomed.id)
            .await
            .unwrap()
            .is_none()
    );
    let gone = call(
        &app,
        req(
            "GET",
            format!("/api/repos/{}", doomed.id),
            Some(&maint_token),
            None,
        ),
    )
    .await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND, "{}", gone.body);
}

#[tokio::test]
async fn triage_selects_latest_review_before_filtering_and_respects_workspace() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let (_, token, _) = seed_user(&pool, "viewer").await;
    let repo = seed_repo(&pool).await;
    let old = seed_review(&pool, repo.id).await;
    let latest = seed_review(&pool, repo.id).await;
    let failed = seed_review(&pool, repo.id).await;
    sqlx::query(
        "UPDATE reviews SET status = CASE WHEN id = $1 THEN 'passed' ELSE 'failed' END,
            pr_number = CASE WHEN id = $1 THEN $2 ELSE pr_number END
         WHERE id = ANY($3)",
    )
    .bind(latest.id)
    .bind(old.pr_number)
    .bind([old.id, latest.id, failed.id])
    .execute(pool.as_pg())
    .await
    .unwrap();

    let app = app(pool.clone()).await;
    assert_unauthorized(&app, "GET", "/api/triage").await;
    let github_status = format!("/api/triage/{}/github", latest.id);
    let reviewers = format!("/api/triage/{}/reviewers", latest.id);
    let request_body = || serde_json::json!({"login": "reviewer", "head_sha": "current"});
    assert_unauthorized(&app, "GET", &github_status).await;
    let anonymous = call(&app, req("POST", &reviewers, None, Some(request_body()))).await;
    assert_eq!(
        anonymous.status,
        StatusCode::UNAUTHORIZED,
        "{}",
        anonymous.body
    );
    let viewer = call(
        &app,
        req("POST", &reviewers, Some(&token), Some(request_body())),
    )
    .await;
    assert_eq!(viewer.status, StatusCode::FORBIDDEN, "{}", viewer.body);
    let page = |query: &str| {
        req(
            "GET",
            format!("/api/triage?repo_id={}&{query}", repo.id),
            Some(&token),
            None,
        )
    };
    let response = call(&app, page("limit=1")).await;
    assert_eq!(response.status, StatusCode::OK, "{}", response.body);
    let data: serde_json::Value = serde_json::from_str(&response.body).unwrap();
    assert_eq!(data["has_more"], true);
    assert_eq!(data["reviews"].as_array().unwrap().len(), 1);
    assert_eq!(data["reviews"][0]["id"], failed.id);

    let response = call(&app, page("state=needs_attention")).await;
    let data: serde_json::Value = serde_json::from_str(&response.body).unwrap();
    assert_eq!(data["reviews"].as_array().unwrap().len(), 1);
    assert_eq!(data["reviews"][0]["id"], failed.id);

    let response = call(&app, page("limit=1&offset=1")).await;
    let data: serde_json::Value = serde_json::from_str(&response.body).unwrap();
    assert_eq!(data["has_more"], false);
    assert_eq!(data["reviews"][0]["id"], latest.id);

    let created = call(
        &app,
        req(
            "POST",
            "/api/organizations",
            Some(&token),
            Some(serde_json::json!({"slug": unique("triage"), "name": "Triage workspace"})),
        ),
    )
    .await;
    assert_eq!(created.status, StatusCode::OK, "{}", created.body);
    let data: serde_json::Value = serde_json::from_str(&created.body).unwrap();
    let switched = call(
        &app,
        req(
            "PUT",
            "/api/organizations/active",
            Some(&token),
            Some(serde_json::json!({"organization_id": data["organization"]["id"]})),
        ),
    )
    .await;
    assert_eq!(switched.status, StatusCode::OK, "{}", switched.body);

    let response = call(&app, page("limit=1")).await;
    assert_eq!(response.status, StatusCode::OK, "{}", response.body);
    let data: serde_json::Value = serde_json::from_str(&response.body).unwrap();
    assert_eq!(data["reviews"], serde_json::json!([]));
    let status = call(&app, req("GET", &github_status, Some(&token), None)).await;
    assert_eq!(status.status, StatusCode::NOT_FOUND, "{}", status.body);
    let request = call(
        &app,
        req("POST", &reviewers, Some(&token), Some(request_body())),
    )
    .await;
    assert_eq!(request.status, StatusCode::NOT_FOUND, "{}", request.body);
}

#[tokio::test]
async fn review_endpoints_list_detail_findings_sarif_and_dismiss() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let (_maint, maint_token, _) = seed_user(&pool, "maintainer").await;
    let (_viewer, viewer_token, _) = seed_user(&pool, "viewer").await;
    let repo = seed_repo(&pool).await;
    let review = seed_review(&pool, repo.id).await;
    let old_rationale = "fixture0123456789abcdefghijklmnopqrstuvwxyz";
    sqlx::query(
        "INSERT INTO findings (organization_id, review_id, file_path, severity, detector, message, judge_rationale)
         VALUES ($1::text::uuid, $2, 'legacy.rs', 'warning', 'secrets', 'Check this finding', $3)",
    )
    .bind(db::DEFAULT_ORGANIZATION_ID)
    .bind(review.id)
    .bind(format!("Matched token {old_rationale}"))
    .execute(pool.as_pg())
    .await
    .unwrap();
    let app = app(pool.clone()).await;

    assert_unauthorized(&app, "GET", "/api/reviews").await;
    assert_unauthorized(&app, "GET", &format!("/api/reviews/{}", review.id)).await;
    assert_unauthorized(&app, "POST", "/api/reviews/dismiss").await;

    let list = call(&app, req("GET", "/api/reviews", Some(&viewer_token), None)).await;
    assert_eq!(list.status, StatusCode::OK, "{}", list.body);
    for key in ["reviews", "total", "total_pages", "limit", "offset"] {
        assert!(list.body.contains(&format!("\"{key}\"")), "{}", list.body);
    }

    let detail = call(
        &app,
        req(
            "GET",
            format!("/api/reviews/{}", review.id),
            Some(&viewer_token),
            None,
        ),
    )
    .await;
    assert_eq!(detail.status, StatusCode::OK, "{}", detail.body);
    assert!(detail.body.contains("Matched token"));
    assert!(!detail.body.contains(old_rationale));
    for key in ["review", "findings", "summary", "finding_count"] {
        assert!(
            detail.body.contains(&format!("\"{key}\"")),
            "{}",
            detail.body
        );
    }

    let findings = call(
        &app,
        req(
            "GET",
            format!("/api/reviews/{}/findings", review.id),
            Some(&viewer_token),
            None,
        ),
    )
    .await;
    assert_eq!(findings.status, StatusCode::OK, "{}", findings.body);
    assert!(findings.body.contains("[redacted]"));
    assert!(!findings.body.contains(old_rationale));
    assert!(
        findings.body.contains("\"findings_by_file\""),
        "{}",
        findings.body
    );
    assert!(
        findings.body.contains("\"total_findings\""),
        "{}",
        findings.body
    );

    let sarif = call(
        &app,
        req(
            "GET",
            format!("/api/reviews/{}/sarif", review.id),
            Some(&viewer_token),
            None,
        ),
    )
    .await;
    assert_eq!(sarif.status, StatusCode::OK, "{}", sarif.body);
    assert_eq!(
        sarif
            .headers
            .get(header::CONTENT_TYPE)
            .unwrap()
            .to_str()
            .unwrap(),
        "application/sarif+json"
    );
    assert!(sarif.body.contains("\"runs\""), "{}", sarif.body);

    let fingerprint = unique("fingerprint");
    let denied = call(
        &app,
        req(
            "POST",
            "/api/reviews/dismiss",
            Some(&viewer_token),
            Some(serde_json::json!({"fingerprint": fingerprint})),
        ),
    )
    .await;
    assert_eq!(denied.status, StatusCode::FORBIDDEN, "{}", denied.body);

    let short = call(
        &app,
        req(
            "POST",
            "/api/reviews/dismiss",
            Some(&maint_token),
            Some(serde_json::json!({"fingerprint": "short"})),
        ),
    )
    .await;
    assert_eq!(short.status, StatusCode::BAD_REQUEST, "{}", short.body);
    assert!(
        short.body.contains("fingerprint too short"),
        "{}",
        short.body
    );

    let dismiss = call(
        &app,
        req(
            "POST",
            "/api/reviews/dismiss",
            Some(&maint_token),
            Some(serde_json::json!({"fingerprint": fingerprint, "detector": "secrets"})),
        ),
    )
    .await;
    assert_eq!(dismiss.status, StatusCode::OK, "{}", dismiss.body);
    assert!(
        dismiss.body.contains("\"status\":\"ok\""),
        "{}",
        dismiss.body
    );
    assert_eq!(
        scalar_int(
            &pool,
            "SELECT COUNT(*) FROM dismissed_findings WHERE fingerprint = ?",
            &fingerprint
        )
        .await,
        1
    );
}

#[tokio::test]
async fn settings_endpoints_read_update_and_connection_tests() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let (_owner, owner_token, _) = seed_user(&pool, "owner").await;
    let (_maint, maint_token, _) = seed_user(&pool, "maintainer").await;
    let (_viewer, viewer_token, _) = seed_user(&pool, "viewer").await;
    let app = app(pool.clone()).await;

    assert_unauthorized(&app, "GET", "/api/settings").await;
    assert_unauthorized(&app, "GET", "/api/settings/github").await;
    assert_unauthorized(&app, "POST", "/api/settings/jira/test").await;

    let viewer = call(&app, req("GET", "/api/settings", Some(&viewer_token), None)).await;
    assert_eq!(viewer.status, StatusCode::FORBIDDEN, "{}", viewer.body);

    let settings = call(&app, req("GET", "/api/settings", Some(&maint_token), None)).await;
    assert_eq!(settings.status, StatusCode::OK, "{}", settings.body);
    assert!(
        settings.body.contains("\"offline_mode_effective\""),
        "{}",
        settings.body
    );
    assert!(
        !settings.body.contains("POSTGRES_PASSWORD"),
        "{}",
        settings.body
    );

    let github_settings = call(
        &app,
        req("GET", "/api/settings/github", Some(&maint_token), None),
    )
    .await;
    assert_eq!(
        github_settings.status,
        StatusCode::OK,
        "{}",
        github_settings.body
    );
    assert!(
        github_settings.body.contains("\"configured\""),
        "{}",
        github_settings.body
    );

    let key = "max_warnings";
    let old_value = db::config::get_config(&pool, key).await.unwrap();
    let viewer_write = call(
        &app,
        req(
            "PUT",
            format!("/api/settings/{key}"),
            Some(&viewer_token),
            Some(serde_json::json!({"value": "9"})),
        ),
    )
    .await;
    assert_eq!(
        viewer_write.status,
        StatusCode::FORBIDDEN,
        "{}",
        viewer_write.body
    );

    let write = call(
        &app,
        req(
            "PUT",
            format!("/api/settings/{key}"),
            Some(&owner_token),
            Some(serde_json::json!({"value": "9"})),
        ),
    )
    .await;
    assert_eq!(write.status, StatusCode::OK, "{}", write.body);
    assert!(write.body.contains("\"status\":\"ok\""), "{}", write.body);
    assert_eq!(
        db::config::get_config(&pool, key).await.unwrap().as_deref(),
        Some("9")
    );

    let unknown = call(
        &app,
        req(
            "PUT",
            format!("/api/settings/{}", unique("bogus_key")),
            Some(&owner_token),
            Some(serde_json::json!({"value": "9"})),
        ),
    )
    .await;
    assert_eq!(unknown.status, StatusCode::BAD_REQUEST, "{}", unknown.body);
    assert!(unknown.body.contains("Unknown setting"), "{}", unknown.body);

    let retired = call(
        &app,
        req(
            "PUT",
            "/api/settings/hsts",
            Some(&owner_token),
            Some(serde_json::json!({"value": "true"})),
        ),
    )
    .await;
    assert_eq!(retired.status, StatusCode::BAD_REQUEST, "{}", retired.body);
    assert!(retired.body.contains("CODASAURUS_HSTS"), "{}", retired.body);

    let github_test = call(
        &app,
        req(
            "POST",
            "/api/settings/github/test",
            Some(&maint_token),
            None,
        ),
    )
    .await;
    assert_clean_error(&github_test, "POST /api/settings/github/test");

    db::config::set_config(&pool, "oidc_issuer", "http://127.0.0.1:1")
        .await
        .unwrap();
    let oidc_test = call(
        &app,
        req("POST", "/api/settings/oidc/test", Some(&maint_token), None),
    )
    .await;
    assert_clean_error(&oidc_test, "POST /api/settings/oidc/test");

    for (key, value) in [
        ("jira_base_url", "http://127.0.0.1:1"),
        ("jira_email", "dev@example.com"),
        ("jira_api_token", "token"),
    ] {
        db::config::set_config(&pool, key, value).await.unwrap();
    }
    let jira_test = call(
        &app,
        req("POST", "/api/settings/jira/test", Some(&maint_token), None),
    )
    .await;
    assert_clean_error(&jira_test, "POST /api/settings/jira/test");

    let old_linear = db::config::get_config(&pool, "linear_api_key")
        .await
        .unwrap();
    if old_linear.is_some() {
        db::config::set_config(&pool, "linear_api_key", "")
            .await
            .unwrap();
    }
    let linear_test = call(
        &app,
        req(
            "POST",
            "/api/settings/linear/test",
            Some(&maint_token),
            None,
        ),
    )
    .await;
    assert_clean_error(&linear_test, "POST /api/settings/linear/test");
    assert!(
        linear_test
            .body
            .contains("Linear API key is not configured"),
        "{}",
        linear_test.body
    );

    match old_value {
        Some(v) => db::config::set_config(&pool, key, &v).await.unwrap(),
        None => db::config::delete_config(&pool, key).await.unwrap(),
    }
    db::config::delete_config(&pool, "oidc_issuer")
        .await
        .unwrap();
    for key in ["jira_base_url", "jira_email", "jira_api_token"] {
        db::config::delete_config(&pool, key).await.unwrap();
    }
    if let Some(v) = old_linear {
        db::config::set_config(&pool, "linear_api_key", &v)
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn settings_endpoints_destructive_connection_clears() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let (_owner, owner_token, _) = seed_user(&pool, "owner").await;
    let operator_token = seed_operator(&pool).await;
    let (_viewer, viewer_token, _) = seed_user(&pool, "viewer").await;
    let app = app(pool.clone()).await;

    for (key, value) in [
        ("github_app_id", unique("app-id")),
        ("github_webhook_secret", unique("secret")),
        ("oidc_client_id", unique("oidc-id")),
        ("oidc_client_secret", unique("oidc-secret")),
        ("jira_api_token", unique("jira-token")),
        ("linear_api_key", unique("linear-key")),
    ] {
        db::config::set_config(&pool, key, &value).await.unwrap();
    }

    assert_unauthorized(&app, "DELETE", "/api/settings/github").await;
    let denied = call(
        &app,
        req("DELETE", "/api/settings/oidc", Some(&viewer_token), None),
    )
    .await;
    assert_eq!(denied.status, StatusCode::FORBIDDEN, "{}", denied.body);
    let tenant_owner_settings =
        call(&app, req("GET", "/api/settings", Some(&owner_token), None)).await;
    assert_eq!(tenant_owner_settings.status, StatusCode::OK);
    assert!(!tenant_owner_settings.body.contains("oidc_client_id"));
    let denied_write = call(
        &app,
        req(
            "PUT",
            "/api/settings/oidc_client_id",
            Some(&owner_token),
            Some(serde_json::json!({"value": "unapproved"})),
        ),
    )
    .await;
    assert_eq!(
        denied_write.status,
        StatusCode::BAD_REQUEST,
        "OIDC keys are deployment-owned and no longer writable: {}",
        denied_write.body
    );
    let denied = call(
        &app,
        req("DELETE", "/api/settings/oidc", Some(&owner_token), None),
    )
    .await;
    assert_eq!(denied.status, StatusCode::FORBIDDEN, "{}", denied.body);

    let github = call(
        &app,
        req("DELETE", "/api/settings/github", Some(&owner_token), None),
    )
    .await;
    assert_eq!(github.status, StatusCode::OK, "{}", github.body);
    assert!(github.body.contains("deployment-owned"), "{}", github.body);
    // Credential rows are deployment-owned and must survive a dashboard disconnect.
    assert!(
        db::config::get_config(&pool, "github_app_id")
            .await
            .unwrap()
            .is_some(),
        "github_app_id must not be deleted by the dashboard"
    );
    assert!(
        db::config::get_config(&pool, "github_webhook_secret")
            .await
            .unwrap()
            .is_some(),
        "github_webhook_secret must not be deleted by the dashboard"
    );

    let oidc = call(
        &app,
        req("DELETE", "/api/settings/oidc", Some(&operator_token), None),
    )
    .await;
    assert_eq!(
        oidc.status,
        StatusCode::BAD_REQUEST,
        "OIDC is deployment-owned and cannot be cleared from the dashboard: {}",
        oidc.body
    );
    assert!(oidc.body.contains("deployment setting"), "{}", oidc.body);
    assert!(
        db::config::get_config(&pool, "oidc_client_id")
            .await
            .unwrap()
            .is_some(),
        "the dashboard must not delete deployment keys"
    );

    let tickets = call(
        &app,
        req("DELETE", "/api/settings/tickets", Some(&owner_token), None),
    )
    .await;
    assert_eq!(tickets.status, StatusCode::OK, "{}", tickets.body);
    assert!(db::config::get_config(&pool, "jira_api_token")
        .await
        .unwrap()
        .is_none());
    assert!(db::config::get_config(&pool, "linear_api_key")
        .await
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn learning_endpoints_rule_lifecycle() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let (_maint, maint_token, _) = seed_user(&pool, "maintainer").await;
    let (_viewer, viewer_token, _) = seed_user(&pool, "viewer").await;
    let rule_id = seed_rule(&pool, "suggested").await;
    let app = app(pool.clone()).await;

    assert_unauthorized(&app, "GET", "/api/learning/rules").await;

    let list = call(
        &app,
        req("GET", "/api/learning/rules", Some(&maint_token), None),
    )
    .await;
    assert_eq!(list.status, StatusCode::OK, "{}", list.body);
    assert!(list.body.contains(&rule_id), "{}", list.body);
    assert!(list.body.contains("\"rules\""), "{}", list.body);

    let denied = call(
        &app,
        req(
            "POST",
            format!("/api/learning/rules/{rule_id}/approve"),
            Some(&viewer_token),
            None,
        ),
    )
    .await;
    assert_eq!(denied.status, StatusCode::FORBIDDEN, "{}", denied.body);

    let approve = call(
        &app,
        req(
            "POST",
            format!("/api/learning/rules/{rule_id}/approve"),
            Some(&maint_token),
            None,
        ),
    )
    .await;
    assert_eq!(approve.status, StatusCode::OK, "{}", approve.body);
    assert_eq!(
        scalar_text(
            &pool,
            "SELECT status FROM learned_rules WHERE id = ?",
            &rule_id
        )
        .await,
        "approved"
    );

    let archive = call(
        &app,
        req(
            "POST",
            format!("/api/learning/rules/{rule_id}/archive"),
            Some(&maint_token),
            None,
        ),
    )
    .await;
    assert_eq!(archive.status, StatusCode::OK, "{}", archive.body);
    assert_eq!(
        scalar_text(
            &pool,
            "SELECT status FROM learned_rules WHERE id = ?",
            &rule_id
        )
        .await,
        "archived"
    );

    let delete = call(
        &app,
        req(
            "DELETE",
            format!("/api/learning/rules/{rule_id}"),
            Some(&maint_token),
            None,
        ),
    )
    .await;
    assert_eq!(delete.status, StatusCode::OK, "{}", delete.body);
    assert_eq!(
        scalar_int(
            &pool,
            "SELECT COUNT(*) FROM learned_rules WHERE id = ?",
            &rule_id
        )
        .await,
        0
    );
    let after = call(
        &app,
        req("GET", "/api/learning/rules", Some(&maint_token), None),
    )
    .await;
    assert!(!after.body.contains(&rule_id), "{}", after.body);
    let missing = call(
        &app,
        req(
            "DELETE",
            format!("/api/learning/rules/{rule_id}"),
            Some(&maint_token),
            None,
        ),
    )
    .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND, "{}", missing.body);
}

#[tokio::test]
async fn mcp_endpoints_server_lifecycle_and_test() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let (_owner, owner_token, _) = seed_user(&pool, "owner").await;
    let (_maint, maint_token, _) = seed_user(&pool, "maintainer").await;
    let (_viewer, viewer_token, _) = seed_user(&pool, "viewer").await;
    let id = unique("custom-mcp");
    let app = app(pool.clone()).await;

    assert_unauthorized(&app, "GET", "/api/mcp/servers").await;

    let list = call(
        &app,
        req("GET", "/api/mcp/servers", Some(&maint_token), None),
    )
    .await;
    assert_eq!(list.status, StatusCode::OK, "{}", list.body);
    assert!(list.body.contains("\"servers\""), "{}", list.body);

    let denied = call(
        &app,
        req(
            "PUT",
            format!("/api/mcp/servers/{id}"),
            Some(&viewer_token),
            Some(serde_json::json!({"enabled": true, "base_url": "http://192.0.2.1:1"})),
        ),
    )
    .await;
    assert_eq!(denied.status, StatusCode::FORBIDDEN, "{}", denied.body);

    let upsert = call(
        &app,
        req(
            "PUT",
            format!("/api/mcp/servers/{id}"),
            Some(&owner_token),
            Some(serde_json::json!({
                "enabled": true,
                "base_url": "http://192.0.2.1:1",
                "name": "Harness MCP",
                "api_key": "test-key"
            })),
        ),
    )
    .await;
    assert_eq!(upsert.status, StatusCode::OK, "{}", upsert.body);
    assert!(upsert.body.contains("\"status\":\"ok\""), "{}", upsert.body);
    assert_eq!(
        db::config::get_config(&pool, &format!("mcp_{id}_base_url"))
            .await
            .unwrap()
            .as_deref(),
        Some("http://192.0.2.1:1")
    );

    let listed = call(
        &app,
        req("GET", "/api/mcp/servers", Some(&maint_token), None),
    )
    .await;
    assert!(listed.body.contains(&id), "{}", listed.body);

    let test = call(
        &app,
        req(
            "POST",
            format!("/api/mcp/{id}/test"),
            Some(&maint_token),
            None,
        ),
    )
    .await;
    assert_clean_error(&test, "POST /api/mcp/{id}/test");

    let delete = call(
        &app,
        req(
            "DELETE",
            format!("/api/mcp/servers/{id}"),
            Some(&owner_token),
            None,
        ),
    )
    .await;
    assert_eq!(delete.status, StatusCode::OK, "{}", delete.body);
    assert!(db::config::get_config(&pool, &format!("mcp_{id}_enabled"))
        .await
        .unwrap()
        .is_none());
    let after = call(
        &app,
        req("GET", "/api/mcp/servers", Some(&maint_token), None),
    )
    .await;
    assert!(!after.body.contains(&id), "{}", after.body);
}

#[tokio::test]
async fn github_endpoints_urls_and_resolve() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let (_maint, maint_token, _) = seed_user(&pool, "maintainer").await;
    let (_viewer, viewer_token, _) = seed_user(&pool, "viewer").await;
    let app = app(pool.clone()).await;

    assert_unauthorized(&app, "GET", "/api/github/install-url").await;
    assert_unauthorized(&app, "GET", "/api/github/manage-url").await;
    assert_unauthorized(&app, "POST", "/api/github/resolve").await;

    let install = call(
        &app,
        req("GET", "/api/github/install-url", Some(&viewer_token), None),
    )
    .await;
    assert_eq!(install.status, StatusCode::OK, "{}", install.body);
    assert!(install.body.contains("\"url\""), "{}", install.body);

    let manage = call(
        &app,
        req("GET", "/api/github/manage-url", Some(&viewer_token), None),
    )
    .await;
    assert_eq!(manage.status, StatusCode::OK, "{}", manage.body);
    assert!(manage.body.contains("\"url\""), "{}", manage.body);

    let denied = call(
        &app,
        req("POST", "/api/github/resolve", Some(&viewer_token), None),
    )
    .await;
    assert_eq!(denied.status, StatusCode::FORBIDDEN, "{}", denied.body);

    let github_keys = ["github_app_id", "github_private_key", "github_app_slug"];
    let mut saved = Vec::new();
    for key in github_keys {
        saved.push((key, db::config::get_config(&pool, key).await.unwrap()));
        db::config::delete_config(&pool, key).await.unwrap();
    }
    let resolve = call(
        &app,
        req("POST", "/api/github/resolve", Some(&maint_token), None),
    )
    .await;
    for (key, value) in saved {
        match value {
            Some(value) => db::config::set_config(&pool, key, &value).await.unwrap(),
            None => db::config::delete_config(&pool, key).await.unwrap(),
        }
    }
    assert_clean_error(&resolve, "POST /api/github/resolve");
    assert!(
        resolve.body.contains("Could not resolve the GitHub App"),
        "{}",
        resolve.body
    );
}

#[tokio::test]
async fn audit_endpoints_list() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let (_maint, maint_token, _) = seed_user(&pool, "maintainer").await;
    let (_viewer, viewer_token, _) = seed_user(&pool, "viewer").await;
    let app = app(pool).await;

    assert_unauthorized(&app, "GET", "/api/audit").await;
    let denied = call(&app, req("GET", "/api/audit", Some(&viewer_token), None)).await;
    assert_eq!(denied.status, StatusCode::FORBIDDEN, "{}", denied.body);

    let list = call(&app, req("GET", "/api/audit", Some(&maint_token), None)).await;
    assert_eq!(list.status, StatusCode::OK, "{}", list.body);
    for key in ["entries", "total", "total_pages", "retention_days"] {
        assert!(list.body.contains(&format!("\"{key}\"")), "{}", list.body);
    }
}

#[tokio::test]
async fn users_endpoints_team_and_invites() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let actor_email = unique_email("bootstrap");
    let _actor = db::users::create_bootstrap_owner(&pool, &actor_email, PASSWORD)
        .await
        .unwrap();
    let actor_token = db::sessions::create_session(&pool, &actor_email)
        .await
        .unwrap();
    let target_email = unique_email("target-owner");
    let target = db::users::create_user(&pool, &target_email, PASSWORD, "owner")
        .await
        .unwrap();
    let removable_email = unique_email("removable");
    let removable = db::users::create_user(&pool, &removable_email, PASSWORD, "viewer")
        .await
        .unwrap();
    let (_viewer, viewer_token, _) = seed_user(&pool, "viewer").await;
    let app = app(pool.clone()).await;

    assert_unauthorized(&app, "GET", "/api/users").await;

    let roster = call(&app, req("GET", "/api/users", Some(&viewer_token), None)).await;
    assert_eq!(roster.status, StatusCode::OK, "{}", roster.body);
    assert!(roster.body.contains(&target_email), "{}", roster.body);

    let bad_password = call(
        &app,
        req(
            "POST",
            "/api/users/me/password",
            Some(&actor_token),
            Some(serde_json::json!({"current_password": "wrongpassword", "new_password": "newpassword123"})),
        ),
    )
    .await;
    assert_eq!(
        bad_password.status,
        StatusCode::UNAUTHORIZED,
        "{}",
        bad_password.body
    );
    assert!(
        bad_password.body.contains("Current password is incorrect"),
        "{}",
        bad_password.body
    );

    let change = call(
        &app,
        req(
            "POST",
            "/api/users/me/password",
            Some(&actor_token),
            Some(
                serde_json::json!({"current_password": PASSWORD, "new_password": "newpassword123"}),
            ),
        ),
    )
    .await;
    assert_eq!(change.status, StatusCode::OK, "{}", change.body);
    assert!(
        db::users::verify_password(&pool, &actor_email, "newpassword123")
            .await
            .unwrap()
            .is_some()
    );

    let invite_email = unique_email("invited");
    let create = call(
        &app,
        req(
            "POST",
            "/api/users/invites",
            Some(&actor_token),
            Some(serde_json::json!({"email": invite_email, "role": "viewer"})),
        ),
    )
    .await;
    assert_eq!(create.status, StatusCode::OK, "{}", create.body);
    assert!(create.body.contains("\"token\""), "{}", create.body);
    let invite_id: i64 = serde_json::from_str::<serde_json::Value>(&create.body).unwrap()["id"]
        .as_i64()
        .unwrap();

    let invites = call(
        &app,
        req("GET", "/api/users/invites", Some(&actor_token), None),
    )
    .await;
    assert_eq!(invites.status, StatusCode::OK, "{}", invites.body);
    assert!(invites.body.contains(&invite_email), "{}", invites.body);

    let revoke = call(
        &app,
        req(
            "DELETE",
            format!("/api/users/invites/{invite_id}"),
            Some(&actor_token),
            None,
        ),
    )
    .await;
    assert_eq!(revoke.status, StatusCode::OK, "{}", revoke.body);
    let after = call(
        &app,
        req("GET", "/api/users/invites", Some(&actor_token), None),
    )
    .await;
    assert!(!after.body.contains(&invite_email), "{}", after.body);

    let patch = call(
        &app,
        req(
            "PATCH",
            format!("/api/users/{}", target.id),
            Some(&actor_token),
            Some(serde_json::json!({"role": "maintainer"})),
        ),
    )
    .await;
    assert_eq!(patch.status, StatusCode::OK, "{}", patch.body);
    assert!(
        patch.body.contains("\"role\":\"maintainer\""),
        "{}",
        patch.body
    );

    let restore = call(
        &app,
        req(
            "PATCH",
            format!("/api/users/{}", target.id),
            Some(&actor_token),
            Some(serde_json::json!({"role": "owner"})),
        ),
    )
    .await;
    assert_eq!(restore.status, StatusCode::OK, "{}", restore.body);

    let transfer = call(
        &app,
        req(
            "POST",
            format!("/api/users/{}/transfer-bootstrap", target.id),
            Some(&actor_token),
            None,
        ),
    )
    .await;
    assert_eq!(transfer.status, StatusCode::OK, "{}", transfer.body);
    assert!(
        transfer.body.contains("\"is_bootstrap\":true"),
        "{}",
        transfer.body
    );
    assert!(
        db::users::get_user_by_id(&pool, target.id)
            .await
            .unwrap()
            .unwrap()
            .is_bootstrap
    );
    let former_operator = call(
        &app,
        req(
            "POST",
            format!("/api/users/{}/transfer-bootstrap", target.id),
            Some(&actor_token),
            None,
        ),
    )
    .await;
    assert_eq!(former_operator.status, StatusCode::FORBIDDEN);

    let remove = call(
        &app,
        req(
            "DELETE",
            format!("/api/users/{}", removable.id),
            Some(&actor_token),
            None,
        ),
    )
    .await;
    assert_eq!(remove.status, StatusCode::OK, "{}", remove.body);
    assert!(db::users::get_user_by_id(&pool, removable.id)
        .await
        .unwrap()
        .is_some());
    let roster_after = call(&app, req("GET", "/api/users", Some(&actor_token), None)).await;
    assert!(
        !roster_after.body.contains(&removable_email),
        "{}",
        roster_after.body
    );
    let invite = call(
        &app,
        req(
            "POST",
            "/api/users/invites",
            Some(&actor_token),
            Some(serde_json::json!({ "email": removable_email, "role": "viewer" })),
        ),
    )
    .await;
    assert_eq!(invite.status, StatusCode::OK, "{}", invite.body);
    let info: serde_json::Value = serde_json::from_str(&invite.body).unwrap();
    let token = info["token"].as_str().unwrap();
    let path = format!("/api/auth/invite/{token}/accept");
    let reject = call(
        &app,
        req(
            "POST",
            &path,
            None,
            Some(serde_json::json!({"password": "unrelated-password"})),
        ),
    )
    .await;
    assert_eq!(reject.status, StatusCode::UNAUTHORIZED);
    let accepted = call(
        &app,
        req(
            "POST",
            &path,
            None,
            Some(serde_json::json!({"password": PASSWORD})),
        ),
    )
    .await;
    assert_eq!(accepted.status, StatusCode::OK, "{}", accepted.body);
    let restored = call(&app, req("GET", "/api/users", Some(&actor_token), None)).await;
    let roster: serde_json::Value = serde_json::from_str(&restored.body).unwrap();
    assert!(roster["users"]
        .as_array()
        .unwrap()
        .iter()
        .any(|member| { member["id"] == removable.id && member["email"] == removable_email }));
}

#[tokio::test]
async fn organization_switch_scopes_roster_and_revokes_only_removed_memberships() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let (_, owner_token, owner_id) = seed_user(&pool, "viewer").await;
    let (member_email, member_token, member_id) = seed_user(&pool, "viewer").await;
    let (unrelated_email, unrelated_token, unrelated_id) = seed_user(&pool, "viewer").await;
    let app = app(pool.clone()).await;
    let slug = format!("workspace-{}", uuid::Uuid::new_v4().simple());
    let created = call(
        &app,
        req(
            "POST",
            "/api/organizations",
            Some(&owner_token),
            Some(serde_json::json!({"slug": slug, "name": "Private workspace"})),
        ),
    )
    .await;
    assert_eq!(created.status, StatusCode::OK, "{}", created.body);
    let data: serde_json::Value = serde_json::from_str(&created.body).unwrap();
    let org = data["organization"]["id"].as_str().unwrap();
    let select = |token: &str| {
        req(
            "PUT",
            "/api/organizations/active",
            Some(token),
            Some(serde_json::json!({"organization_id": org})),
        )
    };
    let unlisted = call(
        &app,
        req("GET", "/api/organizations", Some(&unrelated_token), None),
    )
    .await;
    assert!(!unlisted.body.contains(org));
    assert_eq!(
        call(&app, select(&unrelated_token)).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(&app, select(&owner_token)).await.status,
        StatusCode::OK
    );
    let me = call(&app, req("GET", "/api/auth/me", Some(&owner_token), None)).await;
    assert!(me.body.contains("\"role\":\"owner\""), "{}", me.body);

    let instance_rule = seed_rule(&pool, "suggested").await;
    let rules = call(
        &app,
        req("GET", "/api/learning/rules", Some(&owner_token), None),
    )
    .await;
    assert_eq!(rules.status, StatusCode::OK, "{}", rules.body);
    assert_eq!(rules.body, r#"{"rules":[]}"#);
    let approve = call(
        &app,
        req(
            "POST",
            format!("/api/learning/rules/{instance_rule}/approve"),
            Some(&owner_token),
            None,
        ),
    )
    .await;
    assert_eq!(approve.status, StatusCode::NOT_FOUND);
    let instance = LearningStore::for_organization(&pool, db::DEFAULT_ORGANIZATION_ID);
    let workspace = LearningStore::for_organization(&pool, org);
    let rule = instance
        .list_rules()
        .await
        .unwrap()
        .into_iter()
        .find(|rule| rule.id == instance_rule)
        .unwrap();
    workspace.add_rule_async(&rule).await.unwrap();
    let approve = call(
        &app,
        req(
            "POST",
            format!("/api/learning/rules/{instance_rule}/approve"),
            Some(&owner_token),
            None,
        ),
    )
    .await;
    assert_eq!(approve.status, StatusCode::OK, "{}", approve.body);
    assert_eq!(workspace.list_rules().await.unwrap()[0].status, "approved");
    assert!(instance.approve_rule(&instance_rule).await.unwrap());

    let fingerprint = unique("workspace-fingerprint");
    let dismiss = call(
        &app,
        req(
            "POST",
            "/api/reviews/dismiss",
            Some(&owner_token),
            Some(serde_json::json!({"fingerprint": fingerprint})),
        ),
    )
    .await;
    assert_eq!(dismiss.status, StatusCode::OK, "{}", dismiss.body);
    assert!(!instance
        .un_dismiss_fingerprint(&fingerprint, None)
        .await
        .unwrap());
    instance
        .dismiss_fingerprint_for_repo(
            &fingerprint,
            "manual",
            "",
            "fixture",
            None,
            None,
            None,
            true,
        )
        .await
        .unwrap();
    assert!(workspace
        .un_dismiss_fingerprint(&fingerprint, None)
        .await
        .unwrap());
    assert!(instance
        .un_dismiss_fingerprint(&fingerprint, None)
        .await
        .unwrap());

    for path in [
        "/api/settings",
        "/api/mcp/servers",
        "/api/github/install-url",
    ] {
        let response = call(&app, req("GET", path, Some(&owner_token), None)).await;
        assert_eq!(
            response.status,
            StatusCode::FORBIDDEN,
            "{path}: {}",
            response.body
        );
    }
    assert_eq!(
        call(
            &app,
            req(
                "DELETE",
                format!("/api/users/{unrelated_id}"),
                Some(&owner_token),
                None
            )
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(
            &app,
            req(
                "DELETE",
                format!("/api/users/{owner_id}"),
                Some(&owner_token),
                None
            )
        )
        .await
        .status,
        StatusCode::BAD_REQUEST
    );

    sqlx::query(
        "INSERT INTO organization_memberships (organization_id, user_id, role)
                 VALUES ($1::text::uuid, $2, 'viewer')",
    )
    .bind(org)
    .bind(member_id)
    .execute(pool.as_pg())
    .await
    .unwrap();
    let separate_session = db::sessions::create_session(&pool, &member_email)
        .await
        .unwrap();
    assert_eq!(
        call(&app, select(&member_token)).await.status,
        StatusCode::OK
    );
    let roster = call(&app, req("GET", "/api/users", Some(&owner_token), None)).await;
    assert!(roster.body.contains(&member_email));
    assert!(!roster.body.contains(&unrelated_email));
    let remove = call(
        &app,
        req(
            "DELETE",
            format!("/api/users/{member_id}"),
            Some(&owner_token),
            None,
        ),
    )
    .await;
    assert_eq!(remove.status, StatusCode::OK, "{}", remove.body);
    assert_eq!(
        db::sessions::get_session(&pool, &member_token)
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        db::sessions::get_session(&pool, &separate_session)
            .await
            .unwrap(),
        Some(member_email)
    );
    let invited_email = format!("{slug}@example.test");
    for role in ["viewer", "maintainer"] {
        sqlx::query(
            "INSERT INTO invites (organization_id, token_hash, email, role, created_by, expires_at)
             VALUES ($1::text::uuid, $2, $3, $4, 'fixture', NOW() + INTERVAL '1 day')",
        )
        .bind(org)
        .bind(uuid::Uuid::new_v4().to_string())
        .bind(&invited_email)
        .bind(role)
        .execute(pool.as_pg())
        .await
        .unwrap();
    }
    let default_invites = call(
        &app,
        req("GET", "/api/users/invites", Some(&unrelated_token), None),
    )
    .await;
    assert_eq!(default_invites.status, StatusCode::FORBIDDEN);
    let org_invites = call(
        &app,
        req("GET", "/api/users/invites", Some(&owner_token), None),
    )
    .await;
    assert!(org_invites.body.contains(&invited_email));
    assert_eq!(
        db::identities::resolve_oidc_sign_in(
            &pool,
            "https://identity.example",
            &slug,
            Some(&invited_email),
            false,
            "viewer"
        )
        .await
        .unwrap(),
        Some(invited_email.clone())
    );
    let invited_session = db::sessions::create_session(&pool, &invited_email)
        .await
        .unwrap();
    let who = call(
        &app,
        req("GET", "/api/organizations", Some(&invited_session), None),
    )
    .await;
    let membership: serde_json::Value = serde_json::from_str(&who.body).unwrap();
    assert_eq!(membership["active_organization_id"], org);
    assert_eq!(membership["organizations"].as_array().unwrap().len(), 1);
    assert_eq!(membership["organizations"][0]["role"], "maintainer");
    let invited_user = db::users::get_user_by_email(&pool, &invited_email)
        .await
        .unwrap()
        .unwrap();
    let remove = call(
        &app,
        req(
            "DELETE",
            format!("/api/users/{}", invited_user.id),
            Some(&owner_token),
            None,
        ),
    )
    .await;
    assert_eq!(remove.status, StatusCode::OK, "{}", remove.body);
    assert_eq!(
        db::identities::resolve_oidc_sign_in(
            &pool,
            "https://identity.example",
            &slug,
            Some(&invited_email),
            false,
            "viewer"
        )
        .await
        .unwrap(),
        None
    );
    let audit = call(&app, req("GET", "/api/audit", Some(&owner_token), None)).await;
    assert!(audit.body.contains("user.remove"), "{}", audit.body);
}

#[tokio::test]
async fn stats_endpoint() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let (_viewer, viewer_token, _) = seed_user(&pool, "viewer").await;
    let app = app(pool).await;

    assert_unauthorized(&app, "GET", "/api/stats").await;
    let stats = call(&app, req("GET", "/api/stats", Some(&viewer_token), None)).await;
    assert_eq!(stats.status, StatusCode::OK, "{}", stats.body);
    for key in ["recent_activity", "trust", "llm", "analytics"] {
        assert!(stats.body.contains(&format!("\"{key}\"")), "{}", stats.body);
    }
}

fn webhook_request(body: &str, event: &str, signature: &str) -> Request<Body> {
    let n = REQ_SEQ.fetch_add(1, Ordering::Relaxed);
    Request::builder()
        .method("POST")
        .uri("/webhook")
        .header(header::CONTENT_TYPE, "application/json")
        .header("x-github-event", event)
        .header(
            "x-github-delivery",
            format!("delivery-{n}-{}", uuid::Uuid::new_v4()),
        )
        .header("x-hub-signature-256", signature)
        .header(
            "x-forwarded-for",
            format!("10.1.{}.{}", (n >> 8) & 255, n & 255),
        )
        .body(Body::from(body.to_string()))
        .unwrap()
}

fn sign(body: &str) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(TEST_WEBHOOK_SECRET.as_bytes()).unwrap();
    mac.update(body.as_bytes());
    format!("sha256={}", hex::encode(mac.finalize().into_bytes()))
}

#[tokio::test]
async fn webhook_endpoints_signature_validation() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let app = app(pool).await;
    let body = r#"{"zen":"Keep it logically awesome."}"#;

    let valid = call(&app, webhook_request(body, "ping", &sign(body))).await;
    assert_eq!(valid.status, StatusCode::OK, "{}", valid.body);
    assert!(valid.body.contains("\"event\":\"ping\""), "{}", valid.body);

    let invalid = call(&app, webhook_request(body, "ping", "sha256=deadbeef")).await;
    assert_eq!(invalid.status, StatusCode::UNAUTHORIZED, "{}", invalid.body);

    let pr_body = r#"{"action":"opened","number":1}"#;
    let invalid_pr = call(
        &app,
        webhook_request(pr_body, "pull_request", "sha256=deadbeef"),
    )
    .await;
    assert_eq!(
        invalid_pr.status,
        StatusCode::UNAUTHORIZED,
        "{}",
        invalid_pr.body
    );

    let mut missing_delivery = webhook_request(body, "ping", &sign(body));
    missing_delivery.headers_mut().remove("x-github-delivery");
    let bad_delivery = call(&app, missing_delivery).await;
    assert_eq!(
        bad_delivery.status,
        StatusCode::BAD_REQUEST,
        "{}",
        bad_delivery.body
    );
}

#[tokio::test]
async fn webhook_acknowledges_review_only_after_atomic_enqueue() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let repo = seed_repo(&pool).await;
    assert!(db::installations::claim_for_organization(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        repo.installation_id
    )
    .await
    .unwrap());
    db::repos::update_repo(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        repo.id,
        None,
        Some(true),
        None,
    )
    .await
    .unwrap();
    let app = app(pool.clone()).await;
    let delivery = uuid::Uuid::new_v4().to_string();
    let request = |sha: &str, github_id: i64| {
        let body = serde_json::json!({
            "action": "opened",
            "repository": {"id": github_id, "full_name": repo.full_name},
            "installation": {"id": repo.installation_id},
            "pull_request": {"number": 91, "head": {"sha": sha}},
        })
        .to_string();
        let mut request = webhook_request(&body, "pull_request", &sign(&body));
        request
            .headers_mut()
            .insert("x-github-delivery", delivery.parse().unwrap());
        request
    };
    let github_id = repo.github_id.unwrap();
    let wrong_id = if github_id == 1 { 2 } else { 1 };
    let mismatch = call(&app, request("wrong-repository", wrong_id)).await;
    assert_eq!(mismatch.status, StatusCode::OK, "{}", mismatch.body);
    assert!(
        mismatch.body.contains("repository_identity_unverified"),
        "{}",
        mismatch.body
    );
    let first = call(&app, request("first-head", github_id)).await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.body);
    let job_id = serde_json::from_str::<serde_json::Value>(&first.body).unwrap()["job_id"]
        .as_i64()
        .unwrap();
    let (recorded, head): (bool, String) = sqlx::query_as(
        "SELECT EXISTS (SELECT FROM webhook_deliveries WHERE delivery_id = $1), head_sha
         FROM review_jobs WHERE id = $2",
    )
    .bind(&delivery)
    .bind(job_id)
    .fetch_one(pool.as_pg())
    .await
    .unwrap();
    assert!(recorded);
    assert_eq!(head, "first-head");
    let repeat = call(&app, request("different-head", github_id)).await;
    assert_eq!(repeat.status, StatusCode::OK, "{}", repeat.body);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&repeat.body).unwrap()["duplicate"],
        true
    );
    let jobs: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM review_jobs WHERE repo = $1")
        .bind(&repo.full_name)
        .fetch_one(pool.as_pg())
        .await
        .unwrap();
    assert_eq!(jobs, 1);
    db::repos::delete_repo(&pool, db::DEFAULT_ORGANIZATION_ID, repo.id)
        .await
        .unwrap();
}

#[tokio::test]
async fn signed_pull_request_discovers_only_repositories_from_owned_installations() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let slug = unique("provider-ownership");
    let installation_id = || (uuid::Uuid::new_v4().as_u128() & i64::MAX as u128) as i64;
    let foreign = installation_id();
    let owned = installation_id();
    sqlx::query(
        "WITH workspace AS (
            INSERT INTO organizations (slug, name) VALUES ($1, $1) RETURNING id
         )
         INSERT INTO github_installations (id, organization_id)
         SELECT $2, id FROM workspace",
    )
    .bind(slug)
    .bind(foreign)
    .execute(pool.as_pg())
    .await
    .unwrap();
    assert!(
        db::installations::claim_for_organization(&pool, db::DEFAULT_ORGANIZATION_ID, owned)
            .await
            .unwrap()
    );
    let app = app(pool.clone()).await;
    let name = format!("acme/{}", unique("discovered"));
    let github_id = (uuid::Uuid::new_v4().as_u128() & i64::MAX as u128) as i64;
    let request = |installation, repo_name: &str, repo_github_id: i64| {
        let body = serde_json::json!({
            "action": "opened",
            "repository": {"id": repo_github_id, "full_name": repo_name, "private": true},
            "installation": {"id": installation},
            "pull_request": {"number": 1, "head": {"sha": "first"}},
        })
        .to_string();
        webhook_request(&body, "pull_request", &sign(&body))
    };

    let declined = call(&app, request(foreign, &name, github_id)).await;
    assert_eq!(declined.status, StatusCode::OK, "{}", declined.body);
    assert!(
        declined.body.contains("repository_paused"),
        "{}",
        declined.body
    );
    assert!(db::repos::get_organization_repo_by_full_name(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        &name
    )
    .await
    .unwrap()
    .is_none());
    // The foreign installation is owned by its own organization, so discovery
    // happens there, not in the instance workspace.
    let foreign_org: String =
        sqlx::query_scalar("SELECT organization_id::text FROM github_installations WHERE id = $1")
            .bind(foreign)
            .fetch_one(pool.as_pg())
            .await
            .unwrap();
    assert!(
        db::repos::get_organization_repo_by_full_name(&pool, &foreign_org, &name)
            .await
            .unwrap()
            .is_some()
    );

    // Repo full names are globally unique, so use a distinct name for the
    // instance workspace's discovery of its own installation.
    let owned_name = format!("acme/{}", unique("discovered-owned"));
    let owned_github_id = (uuid::Uuid::new_v4().as_u128() & i64::MAX as u128) as i64;
    let discovered = call(&app, request(owned, &owned_name, owned_github_id)).await;
    assert_eq!(discovered.status, StatusCode::OK, "{}", discovered.body);
    assert!(
        discovered.body.contains("repository_paused"),
        "{}",
        discovered.body
    );
    let repo = db::repos::get_organization_repo_by_full_name(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        &owned_name,
    )
    .await
    .unwrap()
    .unwrap();
    assert!(!repo.active);
    assert!(repo.private);
    assert_eq!(repo.installation_id, owned);
}

#[test]
fn cli_smoke_version_and_health() {
    let binary = env!("CARGO_BIN_EXE_codasaurus");

    let version = std::process::Command::new(binary)
        .arg("version")
        .output()
        .expect("run codasaurus version");
    assert!(
        version.status.success(),
        "version stderr: {}",
        String::from_utf8_lossy(&version.stderr)
    );
    let stdout = String::from_utf8_lossy(&version.stdout);
    assert!(stdout.contains("codasaurus v"), "version stdout: {stdout}");

    let (port, fixture) = health_fixture();
    let port = port.to_string();
    let (status, output) = cli_output(&["health", "--host", "127.0.0.1", "--port", &port]);
    fixture.join().expect("health fixture thread");
    assert!(status.success(), "health exited with {status}: {output}");
    assert!(
        output.contains("Health check passed"),
        "health output: {output}"
    );
    assert!(!output.contains("panicked"), "health panicked: {output}");
}

#[tokio::test]
async fn cli_queue_replay_schedule_and_reset_password() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let repo = seed_repo(&pool).await;

    let dead_sha = uuid::Uuid::new_v4().simple().to_string();
    let dead_id: i64 = sqlx::query_scalar(
        "INSERT INTO review_jobs (repo, pr_number, head_sha, action, status, attempts, priority, run_at, organization_id, repository_id)
         VALUES ($1, $2, $3, 'opened', 'dead', 5, 100, NOW(), $4::text::uuid, $5)
         RETURNING id",
    )
    .bind(&repo.full_name)
    .bind(1_i64)
    .bind(&dead_sha)
    .bind(db::DEFAULT_ORGANIZATION_ID)
    .bind(repo.id)
    .fetch_one(pool.as_pg())
    .await
    .expect("seed dead review job");

    let dead_id_arg = dead_id.to_string();
    let (status, output) = cli_output(&[
        "queue",
        "replay",
        "--organization",
        db::DEFAULT_ORGANIZATION_ID,
        "--id",
        &dead_id_arg,
    ]);
    assert!(
        status.success(),
        "queue replay exited with {status}: {output}"
    );
    assert!(
        output.contains(&format!("Requeued dead job {dead_id}")),
        "queue replay output: {output}"
    );
    let replayed: (String, i32) =
        sqlx::query_as("SELECT status, attempts FROM review_jobs WHERE id = $1")
            .bind(dead_id)
            .fetch_one(pool.as_pg())
            .await
            .expect("read replayed job");
    assert_eq!(replayed, ("pending".to_string(), 0));
    sqlx::query("DELETE FROM review_jobs WHERE id = $1")
        .bind(dead_id)
        .execute(pool.as_pg())
        .await
        .expect("teardown replayed job");

    let schedule_sha = uuid::Uuid::new_v4().simple().to_string();
    let (status, output) = cli_output(&[
        "queue",
        "schedule",
        "--organization",
        db::DEFAULT_ORGANIZATION_ID,
        "--repo",
        &repo.full_name,
        "--pr",
        "2",
        "--sha",
        &schedule_sha,
        "--at",
        "2099-01-01T00:00:00Z",
        "--priority",
        "7",
    ]);
    assert!(
        status.success(),
        "queue schedule exited with {status}: {output}"
    );
    assert!(
        output.contains("Scheduled review job "),
        "queue schedule output: {output}"
    );
    let scheduled: (String, i16, i64) = sqlx::query_as(
        "SELECT status, priority, repository_id FROM review_jobs
         WHERE organization_id = $1::text::uuid AND repo = $2 AND pr_number = 2 AND head_sha = $3",
    )
    .bind(db::DEFAULT_ORGANIZATION_ID)
    .bind(&repo.full_name)
    .bind(&schedule_sha)
    .fetch_one(pool.as_pg())
    .await
    .expect("read scheduled job");
    assert_eq!(scheduled, ("pending".to_string(), 7, repo.id));
    sqlx::query(
        "DELETE FROM review_jobs
         WHERE organization_id = $1::text::uuid AND repo = $2 AND pr_number = 2 AND head_sha = $3",
    )
    .bind(db::DEFAULT_ORGANIZATION_ID)
    .bind(&repo.full_name)
    .bind(&schedule_sha)
    .execute(pool.as_pg())
    .await
    .expect("teardown scheduled job");

    let email = unique_email("cli-reset");
    db::users::create_user(&pool, &email, PASSWORD, "owner")
        .await
        .expect("seed local user");
    let new_password = "cli-reset-password-123";
    let (status, output) = cli_output(&[
        "reset-password",
        "--email",
        &email,
        "--password",
        new_password,
    ]);
    assert!(
        status.success(),
        "reset-password exited with {status}: {output}"
    );
    assert!(
        output.contains(&format!("Password reset for {email}")),
        "reset-password output: {output}"
    );
    assert!(db::users::verify_password(&pool, &email, new_password)
        .await
        .expect("verify reset password")
        .is_some());
    sqlx::query("DELETE FROM users WHERE email = $1")
        .bind(&email)
        .execute(pool.as_pg())
        .await
        .expect("teardown local user");
    db::repos::delete_repo(&pool, db::DEFAULT_ORGANIZATION_ID, repo.id)
        .await
        .expect("teardown repo");
}

#[tokio::test]
async fn manual_default_branch_survives_sync() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let repo = seed_repo(&pool).await;
    db::repos::update_repo(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        repo.id,
        None,
        Some(true),
        Some("develop"),
    )
    .await
    .unwrap();
    let synced = db::repos::create_repo(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        &db::models::RepoCreate {
            github_id: repo.github_id,
            full_name: repo.full_name.clone(),
            owner: repo.owner.clone(),
            name: repo.name.clone(),
            default_branch: Some("main".into()),
            installation_id: repo.installation_id,
            private: repo.private,
        },
    )
    .await
    .unwrap();
    assert_eq!(synced.default_branch.as_deref(), Some("develop"));
    let stored = db::repos::get_organization_repo(&pool, db::DEFAULT_ORGANIZATION_ID, repo.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.default_branch.as_deref(), Some("develop"));
    db::repos::delete_repo(&pool, db::DEFAULT_ORGANIZATION_ID, repo.id)
        .await
        .unwrap();
}

/// Release-gate journey for a clean instance: the bootstrap owner can sign in,
/// persist wizard configuration, retain a synced repository, enqueue and
/// complete a review, and leave no fixture rows behind.
#[tokio::test]
async fn full_user_journey_bootstrap_auth_config_sync_review_teardown() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let email = unique_email("e2e-owner");
    let repo_name = unique("e2e-repo");
    let owner = db::users::create_user(&pool, &email, PASSWORD, "owner")
        .await
        .expect("bootstrap owner");
    sqlx::query("UPDATE users SET is_bootstrap = TRUE WHERE id = $1")
        .bind(owner.id)
        .execute(pool.as_pg())
        .await
        .expect("persist bootstrap flag");
    let token = db::sessions::create_session(&pool, &email)
        .await
        .expect("create session");
    let app = app(pool.clone()).await;

    let me = call(&app, req("GET", "/api/auth/me", Some(&token), None)).await;
    assert_eq!(me.status, StatusCode::OK, "{}", me.body);
    assert!(me.body.contains(&email), "{}", me.body);
    let bootstrap: bool = sqlx::query_scalar("SELECT is_bootstrap FROM users WHERE id = $1")
        .bind(owner.id)
        .fetch_one(pool.as_pg())
        .await
        .expect("read bootstrap flag");
    assert!(bootstrap);

    let llm = call(
        &app,
        req(
            "POST",
            "/api/setup/llm",
            Some(&token),
            Some(serde_json::json!({"provider":"litellm","model":"e2e-review"})),
        ),
    )
    .await;
    assert_eq!(llm.status, StatusCode::OK, "{}", llm.body);
    assert_eq!(
        db::config::get_config(&pool, "llm_model")
            .await
            .unwrap()
            .as_deref(),
        Some("e2e-review")
    );

    let repo = db::repos::create_repo(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        &db::models::RepoCreate {
            github_id: Some((uuid::Uuid::new_v4().as_u128() & 0x7fff_ffff_ffff_ffff) as i64),
            full_name: format!("e2e/{repo_name}"),
            owner: "e2e".into(),
            name: repo_name.clone(),
            default_branch: Some("main".into()),
            installation_id: 7,
            private: true,
        },
    )
    .await
    .expect("persist synced repository");
    let repos = call(&app, req("GET", "/api/repos", Some(&token), None)).await;
    assert_eq!(repos.status, StatusCode::OK, "{}", repos.body);
    assert!(repos.body.contains(&repo.full_name), "{}", repos.body);

    // A reused test database can still hold claimable jobs, so seed one from an
    // older run to pin the claim below to this test's job.
    let decoy_repo = unique("e2e-decoy-repo");
    let decoy_id = queue::enqueue(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        &decoy_repo,
        1,
        "e2e-decoy-sha",
        Some(7),
        "opened",
    )
    .await
    .expect("enqueue decoy review");

    let job_id = queue::enqueue(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        &repo.full_name,
        1,
        "e2e-sha",
        Some(7),
        "opened",
    )
    .await
    .expect("enqueue review");
    // claim_next orders globally (priority, run_at, id), so defer any earlier job
    // instead of assuming the queue was empty before this test.
    let claimed = 'claim: {
        for _ in 0..64 {
            // Ok(None) can mean a stale exhausted job was just dead-lettered, not that
            // this test's job is gone, so keep claiming.
            let Some(job) = queue::claim_next(&pool, 600).await.expect("claim review") else {
                continue;
            };
            if job.id == job_id {
                break 'claim job;
            }
            assert!(
                queue::defer_for_sha_claim(&pool, job.id, &job.lease_id)
                    .await
                    .expect("defer non-matching review job"),
                "non-matching review job {} lost its lease while deferring",
                job.id
            );
        }
        panic!("gave up claiming review job {job_id} after 64 claims");
    };
    // Only this test's job is expected here; the claim above is not repo-scoped.
    assert_eq!(claimed.id, job_id);
    assert!(queue::mark_done(&pool, job_id, &claimed.lease_id)
        .await
        .expect("complete review"));
    let status: String = sqlx::query_scalar("SELECT status FROM review_jobs WHERE id = $1")
        .bind(job_id)
        .fetch_one(pool.as_pg())
        .await
        .expect("persist review status");
    assert_eq!(status, "done");

    sqlx::query("DELETE FROM review_jobs WHERE id = ANY($1)")
        .bind(vec![job_id, decoy_id])
        .execute(pool.as_pg())
        .await
        .expect("teardown review");
    sqlx::query("DELETE FROM sessions WHERE token = $1")
        .bind(&token)
        .execute(pool.as_pg())
        .await
        .expect("teardown session");
    sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(owner.id)
        .execute(pool.as_pg())
        .await
        .expect("teardown owner");
    sqlx::query("DELETE FROM repos WHERE id = $1")
        .bind(repo.id)
        .execute(pool.as_pg())
        .await
        .expect("teardown repository");
    db::config::delete_config(&pool, "llm_model")
        .await
        .expect("teardown configuration");
}

#[tokio::test]
async fn mcp_oauth_callback_rejects_another_users_pending_state() {
    let _guard = TEST_SERIAL.lock().await;
    let pool = test_pool().await;
    let app = app(pool.clone()).await;

    let (_owner_email, _owner_token, owner_id) = seed_user(&pool, "owner").await;
    let (_other_email, other_token, _) = seed_user(&pool, "owner").await;
    let state_value = unique("oauth-state");
    let server_id = unique("mcp-server");
    db::mcp_oauth::save_state(
        &pool,
        db::DEFAULT_ORGANIZATION_ID,
        &state_value,
        owner_id,
        &server_id,
        "verifier",
    )
    .await
    .unwrap();

    let uri = format!("/api/mcp/oauth/callback?code=c&state={state_value}");
    let resp = call(&app, req("GET", &uri, Some(&other_token), None)).await;
    assert_eq!(resp.status, StatusCode::FORBIDDEN, "{}", resp.body);
    assert!(
        resp.body
            .contains("OAuth state belongs to a different user"),
        "{}",
        resp.body
    );
    assert!(
        db::mcp_oauth::get_token(&pool, &server_id, owner_id)
            .await
            .unwrap()
            .is_none(),
        "no token may be written for the initiator"
    );
    assert!(
        db::mcp_oauth::peek_state(&pool, &state_value)
            .await
            .unwrap()
            .is_some(),
        "a wrong user must not burn another user's pending flow"
    );
    db::mcp_oauth::consume_state(&pool, &state_value)
        .await
        .unwrap();
}
