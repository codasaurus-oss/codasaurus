use anyhow::Result;
use axum::{
    error_handling::HandleErrorLayer,
    extract::{ConnectInfo, Request},
    http::{header, HeaderValue, StatusCode, Uri},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    BoxError, Router,
};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::Path;
use std::time::Duration;
use subtle::ConstantTimeEq;
use tokio::signal;
use tower::{ServiceBuilder, ServiceExt};
use tower_http::{
    compression::CompressionLayer,
    limit::RequestBodyLimitLayer,
    services::{ServeDir, ServeFile},
};
use tracing::Instrument;

use crate::api::{self, AppState};
use crate::bot;
use crate::db;
use crate::redis::StateStore;

const SYNC_KEYS: &[(&str, &str)] = &[
    ("GITHUB_APP_ID", "github_app_id"),
    // Private key is NOT synced here — env may hold raw PEM (`GITHUB_APP_PRIVATE_KEY`)
    // or base64 (`GITHUB_APP_PRIVATE_KEY_B64`), while the DB stores raw PEM.
    // Syncing base64 into the PEM column would corrupt it; runtime fallback uses
    // `github_jwt::resolve_private_key_from_env()`.
    ("GITHUB_WEBHOOK_SECRET", "github_webhook_secret"),
    ("GITHUB_APP_SLUG", "github_app_slug"),
    ("CODASAURUS_API_KEY", "llm_api_key"),
];

/// Start the unified server serving API + SPA + webhook on a single port.
pub async fn serve(
    host: &str,
    port: u16,
    database_url: &str,
    env_bot_config: Option<bot::BotConfig>,
) -> Result<()> {
    let telemetry = crate::telemetry::init()?;

    let pool = crate::db::create_pool(database_url).await?;

    // Sync env vars → DB config so the setup wizard detects them even
    // after ephemeral storage is wiped (free-tier hosts, Docker restarts).
    sync_env_to_db(&pool).await;
    // Then apply dashboard-stored mirrors into process env when unset,
    // so env-only readers (OIDC, Jira, runtime caps, etc.) pick them up.
    db::config::sync_env_mirrors_to_db(&pool).await;
    db::config::apply_db_to_env(&pool).await;

    tracing::info!("Database connected (PostgreSQL)");
    println!("  Database connected (PostgreSQL)");

    // Mark setup database step complete for Compose / env-based boots.
    // Do not persist DATABASE_URL credentials into app_config.
    let _ = crate::db::config::set_config(&pool, "database_provider", "postgres").await;

    // Try loading bot config from DB (setup wizard may have stored it),
    // with env vars taking precedence.
    let bot_config = resolve_bot_config(&pool, host, port, env_bot_config).await;
    if bot_config.is_some() {
        println!("  GitHub bot configured");
    }

    // Apply offline mode before accepting traffic so slash commands honor the DB flag.
    // Prefer the raw DB row for the log source — `apply_db_to_env` may already have
    // mirrored `offline_mode=true` into process env, which would otherwise look like
    // a host `CODASAURUS_OFFLINE` setting the operator never added.
    {
        let db_off = crate::db::config::get_config(&pool, "offline_mode")
            .await
            .ok()
            .flatten();
        let db_on = db_off
            .as_deref()
            .map(crate::util::flag_truthy)
            .unwrap_or(false);
        let host_env_on = std::env::var_os("CODASAURUS_OFFLINE").is_some_and(|v| {
            matches!(
                v.to_string_lossy().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        });
        // Resolve before we rewrite env from DB for a clearer operator message.
        let offline = db_on || host_env_on;
        let source = if host_env_on && !db_on {
            "env"
        } else if db_on {
            "db"
        } else {
            "off"
        };
        crate::registry::set_offline_mode(offline);
        if offline {
            tracing::info!(
                %source,
                db_value = db_off.as_deref().unwrap_or(""),
                "offline_mode enabled at boot — registry/OSV fail-closed (LLM disabled)"
            );
            println!("  Offline mode: enabled via {source} (fail-closed — LLM off until cleared)");
            if source == "db" {
                println!(
                    "  Tip: Settings → System → turn off Offline / air-gap mode, then Save \
                     (or DELETE FROM app_config WHERE key = 'offline_mode')"
                );
            }
        }
    }

    let redis_url = std::env::var("REDIS_URL").unwrap_or_else(|_| "redis://127.0.0.1:6379".into());
    let redis = StateStore::connect(&redis_url).await?;
    tracing::info!("Redis connected for shared rate limiting");

    if !db::users::owner_exists(&pool).await? {
        let secret = std::env::var("CODASAURUS_BOOTSTRAP_SECRET").unwrap_or_default();
        if secret.len() < 16 {
            anyhow::bail!(
                "CODASAURUS_BOOTSTRAP_SECRET must be set to at least 16 characters \
                 when no owner exists — set it before starting to enable first-owner creation"
            );
        }
        api::bootstrap::arm(
            &redis,
            &secret,
            Duration::from_secs(crate::env::u64("CODASAURUS_BOOTSTRAP_TTL_SECS", 900)),
        )
        .await?;
    }

    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    bot::install_shutdown_receiver(shutdown_rx.clone());
    let app = build_router_with_shutdown(pool.clone(), redis, bot_config, shutdown_rx);

    let addr: SocketAddr = format!("{host}:{port}").parse()?;
    println!("  Codasaurus server listening on http://{addr}");

    let listener = tokio::net::TcpListener::bind(&addr).await?;
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await?;

    // HTTP drained. Stop claiming new jobs, let in-flight work finish, then close pool.
    let _ = shutdown_tx.send(true);
    let drain_secs = crate::env::u64("CODASAURUS_SHUTDOWN_DRAIN_SECS", 120).max(1);
    bot::drain_workers(&pool, Duration::from_secs(drain_secs)).await;
    pool.close().await;
    tracing::info!("database pool closed");
    telemetry.shutdown();
    Ok(())
}

pub fn build_router(
    pool: crate::db::DbPool,
    redis: StateStore,
    bot_config: Option<bot::BotConfig>,
) -> Router {
    build_router_with_shutdown(pool, redis, bot_config, bot::shutdown_receiver())
}

pub fn build_router_with_shutdown(
    pool: crate::db::DbPool,
    redis: StateStore,
    bot_config: Option<bot::BotConfig>,
    shutdown: tokio::sync::watch::Receiver<bool>,
) -> Router {
    let state = AppState {
        pool: pool.clone(),
        redis: redis.clone(),
    };
    let api = api::build_router(state);

    bot::set_config_pool(pool.clone());

    if bot_config
        .as_ref()
        .map(|c| c.webhook_secret.is_empty())
        .unwrap_or(true)
    {
        eprintln!("  ⚠ Webhook secret is empty — all GitHub events will return 401");
        eprintln!("  → Run the setup wizard to configure your GitHub App");
    } else {
        println!("  GitHub bot configured");
    }

    let bot_cfg = bot_config.unwrap_or_else(|| bot::BotConfig {
        app_id: String::new(),
        private_key: String::new(),
        webhook_secret: String::new(),
        host: "0.0.0.0".into(),
        port: 3000,
    });
    bot::set_bot_config(bot_cfg.clone());
    // Always start workers so wizard-first deploys drain the queue after GitHub setup
    // without requiring a process restart. Workers reload credentials per job.
    bot::ensure_review_worker(pool, shutdown);
    println!("  Review queue worker started");

    // Direct POST route — no .nest(), no State/Extension, no state-laden routers.
    // GitHub sends POST to /webhook/ (with trailing slash). Register both variants
    // to avoid any Axum trailing-slash normalization issues.
    let webhook_handler = post(
        move |ConnectInfo(peer): ConnectInfo<SocketAddr>,
              headers: axum::http::HeaderMap,
              body: axum::body::Bytes| {
            let redis = redis.clone();
            async move {
                if let Err(err) =
                    api::rate_limit::check_webhook_rate_limit(&redis, peer.ip(), &headers).await
                {
                    return err.into_response();
                }
                bot::handle_webhook(headers, body).await.into_response()
            }
        },
    );

    let mut app = Router::new()
        .merge(api)
        .route("/health", get(health_handler))
        .route("/health/ready", get(ready_handler))
        // Bundled branding assets for App badge upload and PR walkthrough banner.
        .route("/branding/logo.png", get(branding_logo_png))
        .route(
            "/branding/review-banner.svg",
            get(branding_review_banner_svg),
        )
        .route("/webhook", webhook_handler.clone())
        .route("/webhook/", webhook_handler);

    // Metrics endpoint always registered; handler 404s unless a token is set
    // via env or dashboard (`metrics_token` / CODASAURUS_METRICS_TOKEN).
    app = app.route("/metrics", get(metrics_handler));
    if std::env::var("CODASAURUS_METRICS_TOKEN")
        .map(|t| !t.is_empty())
        .unwrap_or(false)
    {
        println!("  /metrics enabled (metrics token configured)");
    }

    // SPA static file serving — catch-all, but never mask unknown /api routes as HTML.
    let dist_path = Path::new("codasaurus-frontend").join("dist");
    if dist_path.exists() {
        let serve_dir = ServeDir::new(&dist_path)
            .append_index_html_on_directories(true)
            .not_found_service(ServeFile::new(dist_path.join("index.html")));
        app = app.fallback(move |req: Request| {
            let serve_dir = serve_dir.clone();
            async move {
                if req.uri().path().starts_with("/api") {
                    return (
                        StatusCode::NOT_FOUND,
                        axum::Json(serde_json::json!({ "error": "not_found" })),
                    )
                        .into_response();
                }
                match serve_dir.oneshot(req).await {
                    Ok(res) => res.into_response(),
                    Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
                }
            }
        });
    } else {
        app = app.fallback(|uri: Uri| async move {
            if uri.path().starts_with("/api") {
                (
                    StatusCode::NOT_FOUND,
                    axum::Json(serde_json::json!({ "error": "not_found" })),
                )
                    .into_response()
            } else {
                StatusCode::NOT_FOUND.into_response()
            }
        });
    }

    // Layers: last applied = outermost.
    app = app
        .layer(middleware::from_fn(security_headers_middleware))
        .layer(CompressionLayer::new())
        .layer(middleware::from_fn(request_tracing_middleware))
        .layer(
            ServiceBuilder::new()
                .layer(HandleErrorLayer::new(|err: BoxError| async move {
                    if err.is::<tower::timeout::error::Elapsed>() {
                        StatusCode::REQUEST_TIMEOUT
                    } else {
                        tracing::error!(error = %err, "unhandled service error");
                        StatusCode::INTERNAL_SERVER_ERROR
                    }
                }))
                .timeout(Duration::from_secs(crate::env::u64(
                    "CODASAURUS_HTTP_TIMEOUT_SECS",
                    120,
                ))),
        )
        .layer(RequestBodyLimitLayer::new(crate::env::usize(
            "CODASAURUS_MAX_BODY_BYTES",
            25 * 1024 * 1024,
        )));

    app
}

const REQUEST_ID_HEADER: &str = "x-request-id";

async fn request_tracing_middleware(mut req: Request, next: Next) -> Response {
    let request_id = req
        .headers()
        .get(REQUEST_ID_HEADER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| uuid::Uuid::parse_str(value).ok())
        .unwrap_or_else(uuid::Uuid::new_v4);
    req.extensions_mut().insert(request_id);

    let method = req.method().clone();
    let route = req
        .extensions()
        .get::<axum::extract::MatchedPath>()
        .map(axum::extract::MatchedPath::as_str)
        .unwrap_or("unmatched")
        .to_owned();
    let span = tracing::info_span!(
        target: crate::telemetry::OTEL_TARGET,
        "http.server.request",
        request_id = %request_id,
        http.request.method = %method,
        http.route = %route,
        http.response.status_code = tracing::field::Empty,
        otel.kind = "server",
    );
    crate::telemetry::set_remote_parent(req.headers(), &span);

    async move {
        let mut response = next.run(req).await;
        tracing::Span::current().record("http.response.status_code", response.status().as_u16());
        if let Ok(value) = HeaderValue::from_str(&request_id.to_string()) {
            response.headers_mut().insert(REQUEST_ID_HEADER, value);
        }
        response
    }
    .instrument(span)
    .await
}

async fn security_headers_middleware(req: Request, next: Next) -> Response {
    // Swagger UI ships inline bootstrap code; give it its own policy elsewhere.
    let is_docs = req.uri().path().starts_with("/api/docs");
    let mut res = next.run(req).await;
    let headers = res.headers_mut();
    // Handlers may set a narrower CSP of their own (e.g. the manifest page).
    if !is_docs && !headers.contains_key(header::CONTENT_SECURITY_POLICY) {
        headers.insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(
                "default-src 'self'; script-src 'self'; style-src 'self' https://fonts.googleapis.com; style-src-attr 'unsafe-inline'; font-src 'self' https://fonts.gstatic.com data:; img-src 'self' data: https:; connect-src 'self'; frame-ancestors 'none'",
            ),
        );
    }
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    // HSTS when forced, or when PUBLIC_URL (env/dashboard) is https.
    let hsts = std::env::var("CODASAURUS_HSTS")
        .map(|v| crate::util::flag_truthy(&v))
        .unwrap_or(false)
        || std::env::var("PUBLIC_URL")
            .map(|u| u.starts_with("https://"))
            .unwrap_or(false);
    if hsts {
        headers.insert(
            header::STRICT_TRANSPORT_SECURITY,
            HeaderValue::from_static("max-age=31536000; includeSubDomains"),
        );
    }
    headers.insert(
        header::HeaderName::from_static("permissions-policy"),
        HeaderValue::from_static("geolocation=(), microphone=(), camera=()"),
    );
    res
}

/// Try to load bot credentials from environment variables first, then
/// the DB (stored by the setup wizard). If env vars gave us a partial
/// config (e.g. GITHUB_APP_ID set but GITHUB_WEBHOOK_SECRET missing),
/// fall back to DB-stored values for the missing fields.
async fn resolve_bot_config(
    pool: &db::DbPool,
    host: &str,
    port: u16,
    env_config: Option<bot::BotConfig>,
) -> Option<bot::BotConfig> {
    // If env vars already gave us a config, use it with DB fallbacks
    if let Some(cfg) = env_config {
        let webhook_secret = if cfg.webhook_secret.trim().is_empty() {
            bot::resolve_github_webhook_secret(
                db::config::get_config(pool, "github_webhook_secret")
                    .await
                    .ok()
                    .flatten(),
            )
            .unwrap_or_default()
        } else {
            cfg.webhook_secret
        };
        return Some(bot::BotConfig {
            webhook_secret,
            ..cfg
        });
    }

    // Try loading from DB (setup wizard stores here), with env var fallbacks
    let (stored_app_id, stored_private_key, stored_webhook_secret) = tokio::join!(
        db::config::get_config(pool, "github_app_id"),
        db::config::get_config(pool, "github_private_key"),
        db::config::get_config(pool, "github_webhook_secret"),
    );
    let app_id = stored_app_id
        .ok()
        .flatten()
        .or_else(|| std::env::var("GITHUB_APP_ID").ok())?;

    let private_key = match stored_private_key {
        Ok(Some(key)) if !key.trim().is_empty() => key,
        _ => crate::github_jwt::resolve_private_key_from_env()?,
    };

    let webhook_secret = bot::resolve_github_webhook_secret(stored_webhook_secret.ok().flatten())
        .unwrap_or_default();

    Some(bot::BotConfig {
        app_id,
        private_key,
        webhook_secret,
        host: host.to_string(),
        port,
    })
}

/// A usable credential: non-empty and not a masked dashboard placeholder.
fn has_llm_credential(db_key: Option<&str>, env_key: Option<&str>) -> bool {
    [db_key, env_key].into_iter().flatten().any(|v| {
        let v = v.trim();
        !v.is_empty() && !v.contains('•') && !v.contains('*')
    })
}

async fn health_handler() -> impl IntoResponse {
    health_response(false).await
}

/// Readiness: requires writable data_dir **and** a successful DB ping.
async fn ready_handler() -> impl IntoResponse {
    health_response(true).await
}

async fn health_response(require_db: bool) -> impl IntoResponse {
    // Liveness-first for free PaaS + serverless Postgres cold starts:
    // `/health` stays 200 when only DB is waking; `/health/ready` fails closed.
    let db_ok = if let Some(pool) = crate::bot::CONFIG_POOL.get() {
        matches!(
            tokio::time::timeout(std::time::Duration::from_secs(2), pool.ping()).await,
            Ok(Ok(()))
        )
    } else {
        false
    };
    let data_dir = crate::storage::data_dir();
    let data_dir_ok = tokio::fs::create_dir_all(&data_dir).await.is_ok();
    let status = if !data_dir_ok || (require_db && !db_ok) {
        StatusCode::SERVICE_UNAVAILABLE
    } else {
        StatusCode::OK
    };

    let mut offline = crate::bot::offline::offline_mode_from_env_and_db(None);
    let mut llm_disabled = false;
    let mut db_llm_key = None;
    if let Some(pool) = crate::bot::CONFIG_POOL.get() {
        let config =
            db::config::get_configs(pool, &["offline_mode", "llm_provider", "llm_api_key"])
                .await
                .unwrap_or_default();
        offline = crate::bot::offline::offline_mode_from_env_and_db(
            config.get("offline_mode").map(String::as_str),
        );
        llm_disabled = config
            .get("llm_provider")
            .is_some_and(|provider| provider.eq_ignore_ascii_case("disabled"));
        db_llm_key = config.get("llm_api_key").cloned();
    }
    // Compose injects the gateway key as env only, so a DB row is not guaranteed.
    let env_llm_key = std::env::var("CODASAURUS_API_KEY").ok();
    let has_llm_endpoint = has_llm_credential(db_llm_key.as_deref(), env_llm_key.as_deref());
    let profile =
        crate::bot::offline::resolve_egress_profile(offline, llm_disabled, has_llm_endpoint);
    let llm_allowed = !llm_disabled && has_llm_endpoint && !offline;
    let egress = crate::bot::offline::health_json(profile, offline, llm_allowed);

    (
        status,
        axum::Json(serde_json::json!({
            "status": if db_ok && data_dir_ok { "ok" } else if data_dir_ok { "degraded" } else { "unhealthy" },
            "db": db_ok,
            "data_dir": data_dir_ok,
            "ready": db_ok && data_dir_ok,
            "version": env!("CARGO_PKG_VERSION"),
            "egress_profile": egress["egress_profile"],
            "offline_mode": egress["offline_mode"],
            "network": egress["network"],
            "note": egress["note"],
        })),
    )
}

async fn metrics_handler(headers: axum::http::HeaderMap) -> impl IntoResponse {
    let Ok(expected) = std::env::var("CODASAURUS_METRICS_TOKEN") else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if expected.is_empty() {
        return StatusCode::NOT_FOUND.into_response();
    }

    let authorized = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| {
            v.strip_prefix("Bearer ")
                .or_else(|| v.strip_prefix("bearer "))
        })
        .is_some_and(|token| bool::from(token.as_bytes().ct_eq(expected.as_bytes())));

    if !authorized {
        return StatusCode::UNAUTHORIZED.into_response();
    }

    if let Some(pool) = crate::bot::CONFIG_POOL.get() {
        crate::metrics::refresh_from_db(pool).await;
    }
    let body = crate::metrics::render_prometheus();
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/plain; version=0.0.4")],
        body,
    )
        .into_response()
}

/// PNG logo for operators to upload as the GitHub App badge after the wizard.
async fn branding_logo_png() -> impl IntoResponse {
    const PNG: &[u8] = include_bytes!("../assets/logo.png");
    (
        [
            (header::CONTENT_TYPE, "image/png"),
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        PNG,
    )
}

/// Walkthrough banner (hotlinked from PR comments when `PUBLIC_URL` is set).
async fn branding_review_banner_svg() -> impl IntoResponse {
    const SVG: &[u8] = include_bytes!("../assets/review-banner.svg");
    (
        [
            (header::CONTENT_TYPE, "image/svg+xml; charset=utf-8"),
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        SVG,
    )
}

async fn shutdown_signal() {
    let ctrl_c = async {
        signal::ctrl_c()
            .await
            .expect("failed to install Ctrl+C handler");
    };

    #[cfg(unix)]
    let terminate = async {
        signal::unix::signal(signal::unix::SignalKind::terminate())
            .expect("failed to install SIGTERM handler")
            .recv()
            .await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {
            println!("  Shutting down (Ctrl+C)...");
        }
        _ = terminate => {
            println!("  Shutting down (SIGTERM)...");
        }
    }
}

/// On startup, copy well-known env vars into the database config table.
/// Idempotent: if the DB already has a value and the env var is unset, leave DB alone.
/// Needed on hosts without persistent disk so a fresh container still sees the same
/// env the operator configured (wizard values survive via the next boot's env).
async fn sync_env_to_db(pool: &db::DbPool) {
    let existing = match db::config::get_all_config(pool).await {
        Ok(entries) => entries
            .into_iter()
            .map(|entry| (entry.key, entry.value))
            .collect::<HashMap<_, _>>(),
        Err(error) => {
            tracing::warn!(error = %error, "failed to read config while syncing env");
            return;
        }
    };
    let candidates = SYNC_KEYS.iter().filter_map(|(env_key, config_key)| {
        std::env::var(env_key)
            .ok()
            .map(|value| (*env_key, *config_key, value))
    });
    let missing = missing_env_sync_entries(&existing, candidates);
    if missing.is_empty() {
        return;
    }
    let entries = missing
        .iter()
        .map(|(_, config_key, value)| (*config_key, value.as_str()))
        .collect::<Vec<_>>();
    if let Err(error) = db::config::set_configs(pool, &entries).await {
        tracing::warn!(error = %error, "failed to sync env config to database");
    }
}

fn missing_env_sync_entries(
    existing: &HashMap<String, String>,
    candidates: impl IntoIterator<Item = (&'static str, &'static str, String)>,
) -> Vec<(&'static str, &'static str, String)> {
    candidates
        .into_iter()
        .filter(|(_, config_key, value)| !value.is_empty() && !existing.contains_key(*config_key))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request as HttpRequest};
    use std::collections::HashMap;

    #[test]
    fn env_gateway_key_counts_as_llm_endpoint() {
        assert!(has_llm_credential(None, Some("sk-env-key")));
        assert!(has_llm_credential(Some("sk-db-key"), None));
        assert!(!has_llm_credential(None, None));
        assert!(!has_llm_credential(Some(""), Some("   ")));
        assert!(!has_llm_credential(None, Some("••••••••")));
    }

    #[test]
    fn env_sync_only_returns_missing_nonempty_values() {
        let existing = HashMap::from([("github_app_id".to_string(), "stored".to_string())]);
        let candidates = vec![
            ("GITHUB_APP_ID", "github_app_id", "env".to_string()),
            (
                "GITHUB_WEBHOOK_SECRET",
                "github_webhook_secret",
                String::new(),
            ),
            ("CODASAURUS_API_KEY", "llm_api_key", "key".to_string()),
        ];

        let missing = missing_env_sync_entries(&existing, candidates);

        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].0, "CODASAURUS_API_KEY");
        assert_eq!(missing[0].1, "llm_api_key");
        assert_eq!(missing[0].2, "key");
    }

    #[tokio::test]
    async fn request_correlation_preserves_valid_uuid() {
        let request_id = uuid::Uuid::new_v4();
        let app = Router::new()
            .route("/test", get(|| async { StatusCode::NO_CONTENT }))
            .layer(middleware::from_fn(request_tracing_middleware));

        let response = app
            .oneshot(
                HttpRequest::builder()
                    .uri("/test")
                    .header(REQUEST_ID_HEADER, request_id.to_string())
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(
            response.headers().get(REQUEST_ID_HEADER).unwrap(),
            request_id.to_string().as_str()
        );
    }

    #[tokio::test]
    async fn request_correlation_replaces_untrusted_value() {
        let app = Router::new()
            .route("/test", get(|| async { StatusCode::NO_CONTENT }))
            .layer(middleware::from_fn(request_tracing_middleware));

        let response = app
            .oneshot(
                HttpRequest::builder()
                    .uri("/test")
                    .header(REQUEST_ID_HEADER, "attacker-controlled-value")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        let value = response
            .headers()
            .get(REQUEST_ID_HEADER)
            .unwrap()
            .to_str()
            .unwrap();
        assert_ne!(value, "attacker-controlled-value");
        assert!(uuid::Uuid::parse_str(value).is_ok());
    }
}
