//! Webhook-driven review orchestration.
//!
//! This module owns review lifecycle policy, queue workers, GitHub calls, and
//! comment rendering. Persistence remains in [`crate::db`], while pure finding
//! generation stays in [`crate::detectors`].

use axum::response::{IntoResponse, Response};
use axum::{http::StatusCode, Json};
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::Mutex;
use tracing::Instrument;

pub(crate) mod agent_mode;
mod auth;
pub(crate) use auth::exchange_installation_token;
pub(crate) mod blast;
mod codeowners;
mod commands;
pub(crate) mod concern;
pub(crate) mod dep_delta;
mod github_extra;
pub(crate) mod github_files;
pub(crate) mod grounding;
mod issue_assessment;
pub(crate) mod maintenance;
pub(crate) mod markdown;
pub(crate) mod offline;
mod policy;
pub(crate) mod premerge;
pub(crate) mod provenance;
mod quality;
pub(crate) mod readiness;
pub(crate) use quality::{apply_signal_budget, SignalBudget};
pub mod queue;
mod reactions;
pub(crate) mod related_prs;
pub(crate) mod repo_context;
mod review;
mod threads;
pub(crate) use review::{
    effective_policy::EffectiveReviewPolicy, github_api_headers, github_get, github_post,
    next_github_link, GITHUB_CLIENT,
};
pub(crate) mod strictness;
pub(crate) mod title_fix;
mod verify;
mod worker;
pub use worker::start_review_worker;

use crate::db::{self, models::RepoCreate};

pub(crate) static USER_AGENT: &str = concat!("codasaurus/", env!("CARGO_PKG_VERSION"));

/// Per-PR locks to prevent concurrent duplicate reviews.
static PR_LOCKS: std::sync::LazyLock<Mutex<HashMap<String, Arc<Mutex<()>>>>> =
    std::sync::LazyLock::new(|| Mutex::new(HashMap::new()));

pub(crate) async fn pr_lock(repo: &str, pr_number: i64) -> Arc<Mutex<()>> {
    let key = format!("{repo}:{pr_number}");
    let mut map = PR_LOCKS.lock().await;
    map.entry(key)
        .or_insert_with(|| Arc::new(Mutex::new(())))
        .clone()
}

/// Drop idle PR lock entries so the map does not grow forever on long-lived serve.
/// The caller's `Arc` must be passed in so it is released before counting holders.
pub(crate) async fn prune_pr_lock(repo: &str, pr_number: i64, held: Arc<Mutex<()>>) {
    drop(held);
    let key = format!("{repo}:{pr_number}");
    let mut map = PR_LOCKS.lock().await;
    if let Some(lock) = map.get(&key) {
        if Arc::strong_count(lock) == 1 {
            map.remove(&key);
        }
    }
}

/// Persist delivery ID; returns true if this delivery was already seen.
async fn is_duplicate_delivery(delivery_id: &str) -> bool {
    let Some(pool) = CONFIG_POOL.get() else {
        // No DB — fall back to in-memory only for this process
        return false;
    };
    let result = crate::db::db_execute!(
        pool,
        "INSERT INTO webhook_deliveries (delivery_id) VALUES (?) ON CONFLICT(delivery_id) DO NOTHING",
        delivery_id
    );

    match result {
        Ok(r) => {
            if r > 0 {
                let _ = crate::db::db_execute!(
                    pool,
                    "DELETE FROM webhook_deliveries WHERE received_at < NOW() - INTERVAL '14 days'"
                );
            }
            r == 0
        }
        Err(e) => {
            tracing::warn!(error = %e, "failed to record webhook delivery");
            false
        }
    }
}

#[derive(Clone)]
pub struct BotConfig {
    pub app_id: String,
    pub private_key: String,
    pub webhook_secret: String,
    pub host: String,
    pub port: u16,
}

#[derive(Clone)]
pub(crate) struct WebhookContext {
    cfg: BotConfig,
    inst_id: Option<i64>,
    organization_id: String,
    repo_full_name: String,
}

impl WebhookContext {
    fn from_payload(cfg: BotConfig, payload: &WebhookPayload, organization_id: String) -> Self {
        Self {
            inst_id: payload.installation.as_ref().map(|i| i.id),
            organization_id,
            repo_full_name: payload
                .repo
                .as_ref()
                .and_then(|r| r["full_name"].as_str())
                .unwrap_or("unknown")
                .to_string(),
            cfg,
        }
    }
}

static BOT_CONFIG: std::sync::RwLock<Option<BotConfig>> = std::sync::RwLock::new(None);
pub(crate) static CONFIG_POOL: std::sync::OnceLock<crate::db::DbPool> = std::sync::OnceLock::new();
static WORKER_STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static WORKER_HANDLES: std::sync::OnceLock<tokio::sync::Mutex<Option<worker::WorkerHandles>>> =
    std::sync::OnceLock::new();
static SHUTDOWN_RX: std::sync::OnceLock<tokio::sync::watch::Receiver<bool>> =
    std::sync::OnceLock::new();

pub fn set_bot_config(config: BotConfig) {
    *BOT_CONFIG.write().expect("BOT_CONFIG lock poisoned") = Some(config);
}

/// Clear in-memory GitHub App credentials (e.g. after dashboard delete).
pub fn clear_bot_config() {
    *BOT_CONFIG.write().expect("BOT_CONFIG lock poisoned") = None;
}

/// Snapshot of the live bot config (reloaded after wizard / settings updates).
pub(crate) fn current_bot_config() -> Option<BotConfig> {
    BOT_CONFIG.read().expect("BOT_CONFIG lock poisoned").clone()
}

/// Store the process shutdown receiver so late-started workers (setup wizard)
/// observe the same signal as serve-started workers.
pub fn install_shutdown_receiver(rx: tokio::sync::watch::Receiver<bool>) {
    let _ = SHUTDOWN_RX.set(rx);
}

/// Shutdown receiver for worker startup. Defaults to pre-shut-down so test
/// routers never spawn unstoppable loops.
pub fn shutdown_receiver() -> tokio::sync::watch::Receiver<bool> {
    SHUTDOWN_RX
        .get()
        .cloned()
        .unwrap_or_else(|| tokio::sync::watch::channel(true).1)
}

/// Start durable queue workers once. Safe to call after wizard GitHub setup.
pub fn ensure_review_worker(pool: crate::db::DbPool, shutdown: tokio::sync::watch::Receiver<bool>) {
    if WORKER_STARTED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    let handles = worker::start_review_worker(pool, shutdown);
    let cell = WORKER_HANDLES.get_or_init(|| tokio::sync::Mutex::new(None));
    if let Ok(mut guard) = cell.try_lock() {
        *guard = Some(handles);
    }
}

/// Await worker/listener completion with a bounded deadline. On expiry, logs
/// the abandoned workers; it does not silently proceed.
pub async fn drain_workers(pool: &crate::db::DbPool, deadline: std::time::Duration) {
    let Some(cell) = WORKER_HANDLES.get() else {
        return;
    };
    let mut handles = cell.lock().await;
    let Some(handles) = handles.take() else {
        return;
    };
    let mut join_set = tokio::task::JoinSet::new();
    if let Some(listener) = handles.listener {
        join_set.spawn(async move {
            let _ = listener.await;
            "listener".to_string()
        });
    }
    for (idx, worker) in handles.workers.into_iter().enumerate() {
        join_set.spawn(async move {
            let _ = worker.await;
            format!("worker-{idx}")
        });
    }

    let total = join_set.len();
    let drain = async { while join_set.join_next().await.is_some() {} };
    if tokio::time::timeout(deadline, drain).await.is_err() {
        let remaining = join_set.len();
        let abandoned_jobs: Vec<i64> =
            sqlx::query_scalar("SELECT id FROM review_jobs WHERE status = 'running' ORDER BY id")
                .fetch_all(pool.as_pg())
                .await
                .unwrap_or_default();
        tracing::error!(
            remaining_workers = remaining,
            total_workers = total,
            deadline_secs = deadline.as_secs(),
            ?abandoned_jobs,
            "worker drain deadline exceeded; abandoning in-flight review workers (jobs may reclaim after lease expiry)"
        );
        join_set.abort_all();
        while join_set.join_next().await.is_some() {}
    }
}

pub fn set_config_pool(pool: crate::db::DbPool) {
    let _ = CONFIG_POOL.set(pool);
}

pub(crate) fn bot_db_pool() -> Option<&'static crate::db::DbPool> {
    CONFIG_POOL.get()
}

/// Opt-in org flag, overridden by an explicit repo `config_json` value.
pub(crate) async fn repo_or_global_flag(
    pool: &crate::db::DbPool,
    organization_id: &str,
    repo_full_name: &str,
    key: &str,
) -> bool {
    let (global, repo) = tokio::join!(
        crate::db::config::get_config(pool, key),
        crate::db::repos::get_organization_repo_by_full_name(pool, organization_id, repo_full_name),
    );
    let mut enabled = global
        .ok()
        .flatten()
        .is_some_and(|value| crate::util::flag_truthy(&value));
    if let Ok(Some(repo)) = repo {
        if let Some(config) = repo.config_json.as_deref() {
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(config) {
                if let Some(flag) = value.get(key).and_then(serde_json::Value::as_bool) {
                    enabled = flag;
                }
            }
        }
    }
    enabled
}

pub(crate) fn resolve_github_webhook_secret(stored: Option<String>) -> Option<String> {
    stored.filter(|value| !value.trim().is_empty()).or_else(|| {
        std::env::var("GITHUB_WEBHOOK_SECRET")
            .ok()
            .filter(|value| !value.trim().is_empty())
    })
}

async fn reload_bot_config() -> Option<BotConfig> {
    let pool = CONFIG_POOL.get()?;
    let entries = db::config::get_all_config(pool).await.ok()?;
    let value = |key: &str| {
        entries
            .iter()
            .find(|entry| entry.key == key)
            .map(|entry| entry.value.clone())
    };
    let app_id = value("github_app_id")?;
    let private_key = value("github_private_key")
        .filter(|key| !key.trim().is_empty())
        .or_else(crate::github_jwt::resolve_private_key_from_env)?;
    let webhook_secret =
        resolve_github_webhook_secret(value("github_webhook_secret")).unwrap_or_default();
    Some(BotConfig {
        app_id,
        private_key,
        webhook_secret,
        host: "0.0.0.0".into(),
        port: 3000,
    })
}

#[derive(Deserialize)]
struct InstallationInfo {
    id: i64,
}

#[derive(Deserialize)]
pub(crate) struct WebhookPayload {
    #[serde(rename = "action", default)]
    action: String,
    #[serde(rename = "pull_request")]
    pull_request: Option<serde_json::Value>,
    #[serde(rename = "repository")]
    repo: Option<serde_json::Value>,
    installation: Option<InstallationInfo>,
    #[serde(rename = "comment")]
    comment: Option<serde_json::Value>,
    #[serde(rename = "issue")]
    issue: Option<serde_json::Value>,
    /// `reaction` webhook event payload
    reaction: Option<serde_json::Value>,
    /// `pull_request_review_thread` webhook event payload
    thread: Option<serde_json::Value>,
    /// Actor who triggered the event (reactions, etc.)
    sender: Option<serde_json::Value>,
    /// Sent in `installation.created` event
    repositories: Option<Vec<serde_json::Value>>,
    /// Sent in `installation_repositories.added` event
    #[serde(rename = "repositories_added")]
    repositories_added: Option<Vec<serde_json::Value>>,
    /// Sent in `installation_repositories.removed` events.
    repositories_removed: Option<Vec<serde_json::Value>>,
    /// Head commit SHA of a `push` event
    after: Option<String>,
    /// `push` event commits
    commits: Option<Vec<serde_json::Value>>,
}

impl WebhookPayload {
    /// Minimal payload for programmatic reviews that only carry the PR object.
    pub(crate) fn for_pull_request(pull_request: Option<serde_json::Value>) -> Self {
        Self {
            action: String::new(),
            pull_request,
            repo: None,
            installation: None,
            comment: None,
            issue: None,
            reaction: None,
            thread: None,
            sender: None,
            repositories: None,
            repositories_added: None,
            repositories_removed: None,
            after: None,
            commits: None,
        }
    }
}

/// Paths added/modified across all commits of a `push` event payload.
fn payload_commits_paths(payload: &WebhookPayload) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(commits) = payload.commits.as_ref() {
        for commit in commits {
            for key in ["added", "modified"] {
                if let Some(list) = commit[key].as_array() {
                    for p in list {
                        if let Some(s) = p.as_str() {
                            out.push(s.to_string());
                        }
                    }
                }
            }
        }
    }
    out
}

/// Comment author association / identity from GitHub payload.
fn comment_author_login(payload: &WebhookPayload) -> &str {
    payload
        .comment
        .as_ref()
        .and_then(|c| c.pointer("/user/login"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
}

fn comment_author_association(payload: &WebhookPayload) -> &str {
    payload
        .comment
        .as_ref()
        .and_then(|c| c.get("author_association"))
        .and_then(|a| a.as_str())
        .unwrap_or("")
}

/// True when the comment was written by a GitHub App / bot (including ourselves).
///
/// Our own review comments mention `@codasaurus …` in the Commands footer; without
/// this filter, `issue_comment.created` re-parses those as commands and the bot
/// ACL-denies itself (`association: NONE`).
fn comment_from_bot(payload: &WebhookPayload) -> bool {
    let comment = match payload.comment.as_ref() {
        Some(c) => c,
        None => return false,
    };
    if comment
        .pointer("/user/type")
        .and_then(|v| v.as_str())
        .is_some_and(|t| t.eq_ignore_ascii_case("Bot"))
    {
        return true;
    }
    let login = comment
        .pointer("/user/login")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if login.is_empty() {
        return false;
    }
    let login_l = login.to_ascii_lowercase();
    if login_l.ends_with("[bot]") {
        return true;
    }
    if let Ok(slug) = std::env::var("GITHUB_APP_SLUG") {
        let slug = slug.trim().to_ascii_lowercase();
        if !slug.is_empty() && (login_l == slug || login_l == format!("{slug}[bot]")) {
            return true;
        }
    }
    false
}

/// Who may run `@codasaurus …` commands on a PR.
///
/// GitHub associations vary (personal repos vs orgs vs forks). Allow owners,
/// org members, collaborators, prior contributors, and the PR author / repo owner
/// by login — not only OWNER|MEMBER|COLLABORATOR.
fn author_can_command(payload: &WebhookPayload) -> bool {
    let association = comment_author_association(payload);
    if matches!(
        association,
        "OWNER" | "MEMBER" | "COLLABORATOR" | "CONTRIBUTOR"
    ) {
        return true;
    }

    let commenter = comment_author_login(payload);
    if commenter.is_empty() {
        return false;
    }

    let repo_owner = payload
        .repo
        .as_ref()
        .and_then(|r| r.pointer("/owner/login"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if commenter.eq_ignore_ascii_case(repo_owner) {
        return true;
    }

    // Issue (PR) author may command on their own PR.
    let pr_author = payload
        .issue
        .as_ref()
        .and_then(|i| i.pointer("/user/login"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    commenter.eq_ignore_ascii_case(pr_author)
}

/// Who may dismiss findings via emoji reactions (same trust bar as slash commands).
/// Login of the object's author, falling back to the webhook sender.
fn actor_login<'a>(
    object: Option<&'a serde_json::Value>,
    user_path: &str,
    payload: &'a WebhookPayload,
) -> Option<&'a str> {
    object
        .and_then(|o| o.pointer(user_path))
        .and_then(|v| v.as_str())
        .or_else(|| {
            payload
                .sender
                .as_ref()
                .and_then(|s| s.get("login"))
                .and_then(|v| v.as_str())
        })
}

fn reactor_can_dismiss(payload: &WebhookPayload) -> bool {
    let assoc = payload
        .reaction
        .as_ref()
        .and_then(|r| r.get("author_association"))
        .and_then(|a| a.as_str())
        .unwrap_or("");
    let login = actor_login(payload.reaction.as_ref(), "/user/login", payload);
    dismissal_allowed(payload, assoc, login)
}

fn dismissal_allowed(payload: &WebhookPayload, assoc: &str, login: Option<&str>) -> bool {
    actor_can_dismiss(
        assoc,
        login,
        repo_owner_login(payload),
        pr_author_login(payload),
    )
}

/// Who may dismiss findings by resolving a review thread (same trust bar as reactions).
fn thread_resolver_can_dismiss(payload: &WebhookPayload) -> bool {
    let assoc = payload
        .thread
        .as_ref()
        .and_then(|t| t.pointer("/comments/0/author_association"))
        .and_then(|a| a.as_str())
        .unwrap_or("");
    let login = actor_login(payload.thread.as_ref(), "/comments/0/user/login", payload);
    dismissal_allowed(payload, assoc, login)
}

fn actor_can_dismiss(assoc: &str, login: Option<&str>, repo_owner: &str, pr_author: &str) -> bool {
    if matches!(assoc, "OWNER" | "MEMBER" | "COLLABORATOR" | "CONTRIBUTOR") {
        return true;
    }
    let Some(login) = login.filter(|l| !l.is_empty()) else {
        return false;
    };
    login.eq_ignore_ascii_case(repo_owner) || login.eq_ignore_ascii_case(pr_author)
}

fn repo_owner_login(payload: &WebhookPayload) -> &str {
    payload
        .repo
        .as_ref()
        .and_then(|r| r.pointer("/owner/login"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
}

fn pr_author_login(payload: &WebhookPayload) -> &str {
    payload
        .issue
        .as_ref()
        .and_then(|i| i.pointer("/user/login"))
        .and_then(|v| v.as_str())
        .or_else(|| {
            payload
                .pull_request
                .as_ref()
                .and_then(|pr| pr.pointer("/user/login"))
                .and_then(|v| v.as_str())
        })
        .unwrap_or("")
}

/// Webhook errors are part of the HTTP contract: GitHub retries 503s, and a
/// backpressure 503 carries `Retry-After` so retries are paced.
#[derive(Debug)]
pub(crate) enum WebhookError {
    Status(StatusCode),
    Backpressure,
}

impl From<StatusCode> for WebhookError {
    fn from(status: StatusCode) -> Self {
        Self::Status(status)
    }
}

impl IntoResponse for WebhookError {
    fn into_response(self) -> Response {
        match self {
            Self::Status(status) => status.into_response(),
            Self::Backpressure => {
                let mut response = (
                    StatusCode::SERVICE_UNAVAILABLE,
                    Json(serde_json::json!({
                        "status": "unavailable",
                        "reason": "queue_backpressure"
                    })),
                )
                    .into_response();
                response.headers_mut().insert(
                    axum::http::header::RETRY_AFTER,
                    axum::http::HeaderValue::from_static("30"),
                );
                response
            }
        }
    }
}

pub(crate) async fn handle_webhook(
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> Result<Json<serde_json::Value>, WebhookError> {
    let mut config = BOT_CONFIG.read().expect("BOT_CONFIG lock poisoned").clone();

    if config
        .as_ref()
        .map(|c| c.webhook_secret.is_empty())
        .unwrap_or(true)
    {
        if let Some(reloaded) = reload_bot_config().await {
            if !reloaded.webhook_secret.is_empty() {
                set_bot_config(reloaded.clone());
                config = Some(reloaded);
            }
        }
    }

    let config = config.ok_or(StatusCode::INTERNAL_SERVER_ERROR)?;

    let sig = headers
        .get("x-hub-signature-256")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if !verify::verify_signature(&config.webhook_secret, &body, sig) {
        return Err(StatusCode::UNAUTHORIZED.into());
    }

    let delivery_id = headers
        .get("x-github-delivery")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if delivery_id.is_empty() {
        tracing::warn!("rejecting webhook without X-GitHub-Delivery");
        return Err(StatusCode::BAD_REQUEST.into());
    }
    let event = headers
        .get("x-github-event")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    // GitHub sends `ping` on app setup and webhook changes. It has no `action`
    // and needs no processing; acknowledge it instead of failing the delivery.
    if event == "ping" {
        return Ok(Json(serde_json::json!({"status": "ok", "event": "ping"})));
    }

    let payload: WebhookPayload =
        serde_json::from_slice(&body).map_err(|_| StatusCode::BAD_REQUEST)?;

    if event == "pull_request"
        && matches!(
            payload.action.as_str(),
            "opened" | "reopened" | "synchronize" | "ready_for_review"
        )
    {
        return ingest_review_delivery(&payload, delivery_id).await;
    }
    if is_duplicate_delivery(delivery_id).await {
        return Ok(Json(serde_json::json!({"status": "ok", "duplicate": true})));
    }
    if event == "push" {
        // Incremental symbol-index: re-parse files touched by the push.
        let repo_full_name = payload
            .repo
            .as_ref()
            .and_then(|r| r["full_name"].as_str())
            .unwrap_or("unknown")
            .to_string();
        let inst_id = payload.installation.as_ref().map(|i| i.id);
        let after_sha = payload.after.clone().unwrap_or_default();
        let deleted_branch = after_sha.is_empty() || after_sha.chars().all(|c| c == '0');
        let cfg = config.clone();
        let delivery = delivery_id.to_string();
        let changed: Vec<String> = payload_commits_paths(&payload)
            .into_iter()
            .filter(|p| {
                let lower = p.to_ascii_lowercase();
                lower.ends_with(".rs")
                    || lower.ends_with(".go")
                    || lower.ends_with(".py")
                    || lower.ends_with(".js")
                    || lower.ends_with(".jsx")
                    || lower.ends_with(".mjs")
                    || lower.ends_with(".ts")
                    || lower.ends_with(".tsx")
            })
            .collect();
        if repo_full_name != "unknown" && !deleted_branch && !changed.is_empty() {
            let span = tracing::info_span!(
                target: crate::telemetry::OTEL_TARGET,
                "webhook.push_index",
                github.delivery_id = %delivery,
            );
            tokio::spawn(
                async move {
                    let Some(pool) = bot_db_pool() else {
                        return;
                    };
                    let Some(organization_id) = webhook_repository_organization(&payload).await
                    else {
                        return;
                    };
                    let full_cfg = crate::config::Config::load_for_bot(Some(pool)).await;
                    let index_cfg = full_cfg.index;
                    if !index_cfg.enabled {
                        return;
                    }
                    let llm_cfg = if full_cfg.checks.semantic_index {
                        crate::llm::LlmConfig::from_db_or_env(Some(pool)).await
                    } else {
                        None
                    };
                    let Some(client) = crate::bot::review::github::GITHUB_CLIENT.as_ref() else {
                        return;
                    };
                    let Ok(token) =
                        auth::get_owned_installation_token(&cfg, &organization_id, inst_id).await
                    else {
                        tracing::warn!("index: no installation token");
                        return;
                    };
                    let auth_header = format!("Bearer {token}");
                    let Ok(headers) = crate::bot::review::github::github_api_headers(&auth_header)
                    else {
                        return;
                    };
                    crate::index::reindex_files(
                        pool,
                        &organization_id,
                        client,
                        &headers,
                        &repo_full_name,
                        &after_sha,
                        &changed,
                        &index_cfg,
                        llm_cfg.as_ref(),
                    )
                    .await;
                }
                .instrument(span),
            );
        }
    } else if event == "issue_comment" && payload.action == "created" {
        // Ignore our own (and other bots') comments — review footers mention
        // `@codasaurus help` / command names and must not re-trigger ACL denials.
        if comment_from_bot(&payload) {
            return Ok(Json(
                serde_json::json!({"status": "ok", "ignored": "bot_comment"}),
            ));
        }
        let comment_body = payload
            .comment
            .as_ref()
            .and_then(|c| c.get("body").and_then(|b| b.as_str()))
            .unwrap_or("");
        let cmd = commands::parse_bot_command(comment_body);

        if let Some(cmd) = cmd {
            let Some(organization_id) = webhook_repository_organization(&payload).await else {
                return Ok(Json(
                    serde_json::json!({"status": "ok", "ignored": "repository_unconnected"}),
                ));
            };
            let is_pr = payload
                .issue
                .as_ref()
                .and_then(|i| i.get("pull_request"))
                .is_some();
            let pr_number = payload
                .issue
                .as_ref()
                .and_then(|i| i["number"].as_i64())
                .unwrap_or(0);
            if !author_can_command(&payload) {
                let association = comment_author_association(&payload).to_string();
                let commenter = comment_author_login(&payload).to_string();
                tracing::info!(
                    %association,
                    %commenter,
                    pr = pr_number,
                    "ignoring command from unauthorized commenter"
                );
                if is_pr && pr_number > 0 {
                    let ctx = WebhookContext::from_payload(
                        config.clone(),
                        &payload,
                        organization_id.clone(),
                    );
                    let notice = format!(
                        "### Codasaurus\n\n\
                         Commands are limited to the **repo owner**, org **members**, \
                         **collaborators**, prior **contributors**, and the **PR author**.\n\n\
                         Commenter `{commenter}` has association `{association}`.\n\n\
                         <sub>If you own this repo, check that you commented from the same \
                         GitHub account that owns it.</sub>"
                    );
                    tokio::spawn(async move {
                        commands::notify_command_denied(ctx, pr_number, notice).await;
                    });
                }
            } else if is_pr && pr_number > 0 {
                let ctx = WebhookContext::from_payload(config.clone(), &payload, organization_id);
                let timeout_secs =
                    crate::bot_runtime::BotRuntimeConfig::default().review_timeout_secs;
                tokio::spawn(async move {
                    commands::handle_bot_command(ctx, pr_number, cmd, timeout_secs).await;
                });
            }
        }
    } else if event == "reaction" && payload.action == "created" {
        let content = payload
            .reaction
            .as_ref()
            .and_then(|r| r.get("content"))
            .and_then(|c| c.as_str())
            .unwrap_or("");
        let comment_body = payload
            .comment
            .as_ref()
            .and_then(|c| c.get("body"))
            .and_then(|b| b.as_str())
            .unwrap_or("");
        let repo_full_name = payload
            .repo
            .as_ref()
            .and_then(|r| r["full_name"].as_str())
            .unwrap_or("")
            .to_string();
        if !content.is_empty() && !comment_body.is_empty() && !repo_full_name.is_empty() {
            let content = content.to_string();
            let comment_body = comment_body.to_string();
            let allowed = reactor_can_dismiss(&payload);
            tokio::spawn(async move {
                if let (Some(pool), Some(organization)) = (
                    bot_db_pool(),
                    webhook_repository_organization(&payload).await,
                ) {
                    let store = crate::learning::store::LearningStore::for_organization(
                        pool,
                        &organization,
                    );
                    if let Err(e) = reactions::handle_reaction_event(
                        &store,
                        &content,
                        &comment_body,
                        &repo_full_name,
                        allowed,
                    )
                    .await
                    {
                        tracing::warn!(error = %e, "reaction learning failed");
                    }
                }
            });
        }
    } else if event == "pull_request_review_thread"
        && matches!(payload.action.as_str(), "resolved" | "unresolved")
    {
        let repo_full_name = payload
            .repo
            .as_ref()
            .and_then(|r| r["full_name"].as_str())
            .unwrap_or("")
            .to_string();
        if !repo_full_name.is_empty() {
            if let Some(thread) = payload.thread.clone() {
                let action = payload.action.clone();
                let allowed = thread_resolver_can_dismiss(&payload);
                tokio::spawn(async move {
                    if let (Some(pool), Some(organization)) = (
                        bot_db_pool(),
                        webhook_repository_organization(&payload).await,
                    ) {
                        let store = crate::learning::store::LearningStore::for_organization(
                            pool,
                            &organization,
                        );
                        if let Err(e) = threads::handle_thread_event(
                            &store,
                            &action,
                            &thread,
                            &repo_full_name,
                            allowed,
                        )
                        .await
                        {
                            tracing::warn!(error = %e, "review thread learning failed");
                        }
                    }
                });
            }
        }
    } else if event == "installation" && payload.action == "created" {
        tokio::spawn(handle_installation_created(
            payload.installation,
            payload.repositories.unwrap_or_default(),
        ));
    } else if event == "installation" {
        use db::installations::InstallationStatus;
        let status = match payload.action.as_str() {
            "deleted" => Some(InstallationStatus::Removed),
            "suspend" => Some(InstallationStatus::Suspended),
            "unsuspend" => Some(InstallationStatus::Active),
            _ => None,
        };
        if let (Some(inst), Some(status)) = (payload.installation, status) {
            tokio::spawn(handle_installation_status(inst.id, status));
        }
    } else if event == "installation_repositories" && payload.action == "added" {
        tokio::spawn(handle_repos_added(
            payload.installation,
            payload.repositories_added.unwrap_or_default(),
        ));
    } else if event == "installation_repositories" && payload.action == "removed" {
        if let (Some(inst), Some(repos)) = (payload.installation, payload.repositories_removed) {
            tokio::spawn(async move {
                let Some(pool) = bot_db_pool() else { return };
                let ids: Vec<_> = repos
                    .iter()
                    .filter_map(|repo| repo["id"].as_i64())
                    .collect();
                if let Err(error) =
                    db::installations::deactivate_detached_repositories(pool, inst.id, &ids).await
                {
                    tracing::warn!(%error, "failed to deactivate removed repositories");
                }
            });
        }
    }
    Ok(Json(serde_json::json!({"status": "ok"})))
}

async fn webhook_repository_organization(payload: &WebhookPayload) -> Option<String> {
    let pool = bot_db_pool()?;
    let repo = payload.repo.as_ref()?;
    let name = repo["full_name"].as_str()?;
    let github_id = repo["id"].as_i64()?;
    let installation_id = payload.installation.as_ref()?.id;
    match db::repos::connected_organization(pool, name, github_id, installation_id).await {
        Ok(organization) => organization,
        Err(error) => {
            tracing::warn!(%error, "could not verify webhook repository ownership");
            None
        }
    }
}

/// Global concurrency limit for reviews (org-scale safety).
pub(crate) static REVIEW_PERMITS: std::sync::LazyLock<tokio::sync::Semaphore> =
    std::sync::LazyLock::new(|| {
        let default = if std::env::var_os("CODASAURUS_FREE_TIER").is_some()
            || std::env::var_os("RENDER").is_some()
            || std::env::var_os("RENDER_SERVICE_ID").is_some()
        {
            1usize
        } else {
            4usize
        };
        let n = std::env::var("CODASAURUS_MAX_CONCURRENT_REVIEWS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(default);
        tokio::sync::Semaphore::new(n.max(1))
    });

/// Shared repo-sync loop for `installation.created`, `installation_repositories.added`,
/// and the claim flow's post-commit sync.
pub(crate) async fn sync_installation_repos(
    pool: &crate::db::DbPool,
    inst_id: i64,
    repos: &[serde_json::Value],
) -> Result<Option<(String, u64)>, sqlx::Error> {
    let Some(organization_id) = db::installations::owner_organization(pool, inst_id).await? else {
        return Ok(None);
    };
    if !db::installations::claim_for_organization(pool, &organization_id, inst_id).await? {
        return Ok(None);
    }
    let creates: Vec<RepoCreate> = repos
        .iter()
        .filter_map(|repo| {
            let full_name = repo["full_name"].as_str()?;
            let (owner, name) = full_name.split_once('/')?;
            Some(RepoCreate {
                github_id: repo["id"].as_i64(),
                full_name: full_name.to_string(),
                owner: owner.to_string(),
                name: name.to_string(),
                default_branch: repo["default_branch"].as_str().map(str::to_string),
                installation_id: inst_id,
                private: repo["private"].as_bool().unwrap_or(false),
            })
        })
        .collect();
    let synced =
        db::repos::upsert_repos_from_installation(pool, &organization_id, &creates).await?;
    Ok(Some((organization_id, synced)))
}

async fn handle_installation_created(
    installation: Option<InstallationInfo>,
    repos: Vec<serde_json::Value>,
) {
    let inst_id = match installation {
        Some(i) => i.id,
        None => return,
    };
    let pool = match bot_db_pool() {
        Some(p) => p,
        None => {
            tracing::warn!("DB pool not available, skipping repo sync");
            return;
        }
    };
    match sync_installation_repos(pool, inst_id, &repos).await {
        Ok(Some((organization_id, count))) => {
            crate::db::audit::log_event(
                pool,
                &organization_id,
                "installation.created",
                None,
                Some("installation"),
                Some(inst_id),
            )
            .await;
            tracing::info!(count, "synced repos from installation");
        }
        Ok(None) => {}
        Err(error) => tracing::warn!(%error, "installation sync failed"),
    }
}

async fn handle_installation_status(inst_id: i64, status: db::installations::InstallationStatus) {
    let Some(pool) = bot_db_pool() else {
        tracing::warn!("Cannot record installation lifecycle event without a database");
        return;
    };
    if let Err(error) = db::installations::record_status(pool, inst_id, status).await {
        tracing::error!(%error, "failed to record installation lifecycle event");
    }
}

async fn handle_repos_added(installation: Option<InstallationInfo>, repos: Vec<serde_json::Value>) {
    let inst_id = match installation {
        Some(i) => i.id,
        None => return,
    };
    let pool = match bot_db_pool() {
        Some(p) => p,
        None => return,
    };
    match sync_installation_repos(pool, inst_id, &repos).await {
        Ok(Some((_, count))) => tracing::info!(count, "synced added repos"),
        Ok(None) => {}
        Err(error) => tracing::warn!(%error, "repository sync failed"),
    }
}

async fn ingest_review_delivery(
    payload: &WebhookPayload,
    delivery_id: &str,
) -> Result<Json<serde_json::Value>, WebhookError> {
    let Some(pool) = bot_db_pool() else {
        return Err(StatusCode::SERVICE_UNAVAILABLE.into());
    };
    ingest_review_delivery_with_pool(
        pool,
        payload,
        delivery_id,
        crate::env::u64("CODASAURUS_QUEUE_MAX_READY", 10_000).max(1),
    )
    .await
}

/// Admission path. `max_ready` is injected so the shedding decision is testable.
async fn ingest_review_delivery_with_pool(
    pool: &db::DbPool,
    payload: &WebhookPayload,
    delivery_id: &str,
    max_ready: u64,
) -> Result<Json<serde_json::Value>, WebhookError> {
    let repo = payload.repo.as_ref().ok_or(StatusCode::BAD_REQUEST)?;
    let github_id = repo["id"]
        .as_i64()
        .filter(|id| *id > 0)
        .ok_or(StatusCode::BAD_REQUEST)?;
    let full_name = repo["full_name"].as_str().ok_or(StatusCode::BAD_REQUEST)?;
    let (owner, name) = full_name.split_once('/').ok_or(StatusCode::BAD_REQUEST)?;
    if owner.is_empty() || name.is_empty() {
        return Err(StatusCode::BAD_REQUEST.into());
    }
    let pr = payload
        .pull_request
        .as_ref()
        .ok_or(StatusCode::BAD_REQUEST)?;
    let pr_number = pr["number"]
        .as_i64()
        .filter(|number| *number > 0)
        .ok_or(StatusCode::BAD_REQUEST)?;
    let sha = pr["head"]["sha"]
        .as_str()
        .filter(|sha| !sha.is_empty())
        .ok_or(StatusCode::BAD_REQUEST)?;
    let Some(installation) = payload
        .installation
        .as_ref()
        .map(|installation| installation.id)
    else {
        return Ok(Json(
            serde_json::json!({"status": "ok", "skipped": "installation_unavailable"}),
        ));
    };
    let organization_id = match db::installations::owner_organization(pool, installation).await {
        Ok(Some(organization_id)) => organization_id,
        Ok(None) => {
            return Ok(Json(
                serde_json::json!({"status": "ok", "skipped": "installation_unavailable"}),
            ));
        }
        Err(error) => {
            tracing::warn!(%error, "could not resolve installation owner");
            return Err(StatusCode::SERVICE_UNAVAILABLE.into());
        }
    };

    // Shed load before the enqueue CTE can record the delivery receipt: GitHub
    // must retry rather than treat a shed delivery as accepted.
    let depth = match tokio::time::timeout(
        std::time::Duration::from_secs(1),
        queue::runnable_depth(pool),
    )
    .await
    {
        Ok(Ok(depth)) => depth,
        Ok(Err(error)) => {
            tracing::warn!(%error, %delivery_id, "queue depth check failed");
            return Err(StatusCode::SERVICE_UNAVAILABLE.into());
        }
        Err(_) => {
            tracing::warn!(%delivery_id, "queue depth check timed out");
            return Err(StatusCode::SERVICE_UNAVAILABLE.into());
        }
    };
    if depth >= max_ready as i64 {
        tracing::warn!(
            %delivery_id,
            repo = %full_name,
            pr = pr_number,
            depth,
            limit = max_ready,
            "queue admission backpressure"
        );
        return Err(WebhookError::Backpressure);
    }

    let span = tracing::info_span!(
        target: crate::telemetry::OTEL_TARGET,
        "webhook.pull_request",
        github.delivery_id = %delivery_id,
        review.job_id = tracing::field::Empty,
    );
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(8),
        async {
            let existing = crate::db::db_fetch_optional!(
                pool,
                (bool, i64, Option<i64>),
                "SELECT active, installation_id, github_id FROM repos
                 WHERE organization_id = ?::text::uuid AND full_name = ?",
                &organization_id,
                full_name
            )?;
            let Some((active, stored_installation, stored_github_id)) = existing else {
                let discovered = db::repos::discover_from_pull_request(
                    pool,
                    &organization_id,
                    &RepoCreate {
                        github_id: Some(github_id),
                        full_name: full_name.into(),
                        owner: owner.into(),
                        name: name.into(),
                        default_branch: repo["default_branch"].as_str().map(String::from),
                        installation_id: installation,
                        private: repo["private"].as_bool().unwrap_or(false),
                    },
                )
                .await?;
                let reason = if discovered { "repository_paused" } else { "connection_unavailable" };
                return Ok::<_, anyhow::Error>(
                    serde_json::json!({"status": "ok", "skipped": reason}),
                );
            };
            if stored_github_id != Some(github_id) {
                return Ok(serde_json::json!({"status": "ok", "skipped": "repository_identity_unverified"}));
            }
            if !active {
                return Ok(serde_json::json!({"status": "ok", "skipped": "repository_paused"}));
            }
            if (stored_installation > 0 && stored_installation != installation)
                || !db::installations::claim_for_organization(
                    pool,
                    &organization_id,
                    installation,
                )
                .await?
            {
                return Ok(
                    serde_json::json!({"status": "ok", "skipped": "installation_unavailable"}),
                );
            }
            match queue::enqueue_delivery(
                pool,
                queue::NewReviewJob {
                    organization_id: &organization_id,
                    repo: full_name,
                    pr_number,
                    head_sha: sha,
                    installation_id: Some(installation),
                    action: &payload.action,
                },
                queue::VerifiedDelivery { id: delivery_id, github_id },
            )
            .await?
            {
                queue::DeliveryOutcome::Enqueued(id) => {
                    tracing::Span::current().record("review.job_id", id);
                    worker::QUEUE_NOTIFY.notify_waiters();
                    Ok(serde_json::json!({"status": "ok", "job_id": id}))
                }
                queue::DeliveryOutcome::Duplicate => {
                    Ok(serde_json::json!({"status": "ok", "duplicate": true}))
                }
                queue::DeliveryOutcome::ConnectionChanged => {
                    Ok(serde_json::json!({"status": "ok", "skipped": "connection_changed"}))
                }
            }
        }
        .instrument(span),
    )
    .await;
    match result {
        Ok(Ok(body)) => Ok(Json(body)),
        Ok(Err(error)) => {
            tracing::warn!(%error, "failed to persist pull request delivery");
            Err(StatusCode::SERVICE_UNAVAILABLE.into())
        }
        Err(_) => Err(StatusCode::SERVICE_UNAVAILABLE.into()),
    }
}

#[cfg(test)]
mod author_acl_tests {
    use super::*;

    fn payload(assoc: &str, commenter: &str, repo_owner: &str, pr_author: &str) -> WebhookPayload {
        WebhookPayload {
            action: "created".into(),
            comment: Some(serde_json::json!({
                "author_association": assoc,
                "user": { "login": commenter },
                "body": "@codasaurus help"
            })),
            repo: Some(serde_json::json!({
                "full_name": format!("{repo_owner}/demo"),
                "owner": { "login": repo_owner }
            })),
            issue: Some(serde_json::json!({
                "number": 1,
                "user": { "login": pr_author },
                "pull_request": {}
            })),
            pull_request: None,
            installation: None,
            reaction: None,
            thread: None,
            sender: None,
            repositories: None,
            repositories_added: None,
            repositories_removed: None,
            after: None,
            commits: None,
        }
    }

    #[test]
    fn ignores_bot_commenters() {
        let mut p = payload("NONE", "codasaurus-e0a6[bot]", "alice", "bob");
        if let Some(c) = p.comment.as_mut() {
            c["user"]["type"] = serde_json::json!("Bot");
        }
        assert!(comment_from_bot(&p));
        assert!(comment_from_bot(&payload(
            "NONE",
            "dependabot[bot]",
            "alice",
            "bob"
        )));
        assert!(!comment_from_bot(&payload(
            "OWNER", "alice", "alice", "bob"
        )));
    }

    #[test]
    fn allows_owner_association() {
        assert!(author_can_command(&payload(
            "OWNER", "alice", "alice", "bob"
        )));
    }

    #[test]
    fn allows_repo_owner_login_even_if_association_none() {
        assert!(author_can_command(&payload(
            "NONE", "alice", "alice", "carol"
        )));
    }

    #[test]
    fn allows_pr_author() {
        assert!(author_can_command(&payload(
            "FIRST_TIME_CONTRIBUTOR",
            "bob",
            "org",
            "bob"
        )));
    }

    #[test]
    fn rejects_unrelated_none() {
        assert!(!author_can_command(&payload("NONE", "eve", "alice", "bob")));
    }

    fn thread_payload(
        assoc: &str,
        resolver: &str,
        repo_owner: &str,
        pr_author: &str,
    ) -> WebhookPayload {
        let mut p = payload(assoc, resolver, repo_owner, pr_author);
        p.thread = Some(serde_json::json!({
            "node_id": "PRRT_x",
            "comments": [{
                "author_association": assoc,
                "user": { "login": resolver },
                "body": "**Secrets** · `blocking`\n<sub>`fingerprint: abcdef012345`</sub>"
            }]
        }));
        p.pull_request = Some(serde_json::json!({
            "user": { "login": pr_author }
        }));
        p
    }

    #[test]
    fn thread_owner_association_allows_dismiss() {
        assert!(thread_resolver_can_dismiss(&thread_payload(
            "OWNER", "alice", "alice", "bob"
        )));
    }

    #[test]
    fn thread_repo_owner_login_allows_even_if_none() {
        assert!(thread_resolver_can_dismiss(&thread_payload(
            "NONE", "alice", "alice", "carol"
        )));
    }

    #[test]
    fn thread_pr_author_allows() {
        assert!(thread_resolver_can_dismiss(&thread_payload(
            "FIRST_TIME_CONTRIBUTOR",
            "bob",
            "org",
            "bob"
        )));
    }

    #[test]
    fn thread_unrelated_none_rejected() {
        assert!(!thread_resolver_can_dismiss(&thread_payload(
            "NONE", "eve", "alice", "bob"
        )));
    }

    #[test]
    fn ping_payload_without_action_parses() {
        let payload: WebhookPayload =
            serde_json::from_str(r#"{"zen":"Keep it simple.","hook_id":1}"#)
                .expect("ping payload must parse");
        assert!(payload.action.is_empty());
    }
}

#[cfg(test)]
mod ingress_backpressure_tests {
    use super::*;
    use axum::body::to_bytes;
    use axum::http::header::RETRY_AFTER;

    async fn pool() -> db::DbPool {
        db::create_pool(&db::test_database_url()).await.unwrap()
    }

    fn pr_payload(repo: &db::models::Repo, sha: &str) -> WebhookPayload {
        WebhookPayload {
            action: "opened".into(),
            pull_request: Some(serde_json::json!({"number": 7, "head": {"sha": sha}})),
            repo: Some(serde_json::json!({
                "id": repo.github_id.unwrap(),
                "full_name": repo.full_name,
            })),
            installation: Some(InstallationInfo {
                id: repo.installation_id,
            }),
            comment: None,
            issue: None,
            reaction: None,
            thread: None,
            sender: None,
            repositories: None,
            repositories_added: None,
            repositories_removed: None,
            after: None,
            commits: None,
        }
    }

    async fn seed_repo(pool: &db::DbPool) -> db::models::Repo {
        let unique = uuid::Uuid::new_v4().simple().to_string();
        let github_id = (uuid::Uuid::new_v4().as_u128() & 0x7fff_ffff_ffff_ffff) as i64;
        assert!(db::installations::claim_for_organization(
            pool,
            db::DEFAULT_ORGANIZATION_ID,
            github_id
        )
        .await
        .unwrap());
        let repo = db::repos::create_repo(
            pool,
            db::DEFAULT_ORGANIZATION_ID,
            &db::models::RepoCreate {
                github_id: Some(github_id),
                full_name: format!("fixture/{unique}"),
                owner: "fixture".into(),
                name: unique,
                default_branch: None,
                installation_id: github_id,
                private: true,
            },
        )
        .await
        .unwrap();
        assert!(db::repos::update_repo(
            pool,
            db::DEFAULT_ORGANIZATION_ID,
            repo.id,
            None,
            Some(true),
            None,
        )
        .await
        .unwrap());
        repo
    }

    async fn cleanup(pool: &db::DbPool, repo: &db::models::Repo, delivery_id: &str) {
        sqlx::query("DELETE FROM webhook_deliveries WHERE delivery_id = $1")
            .bind(delivery_id)
            .execute(pool.as_pg())
            .await
            .unwrap();
        db::repos::delete_repo(pool, db::DEFAULT_ORGANIZATION_ID, repo.id)
            .await
            .unwrap();
        sqlx::query("DELETE FROM github_installations WHERE id = $1")
            .bind(repo.installation_id)
            .execute(pool.as_pg())
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn over_limit_rejects_without_enqueueing_or_consuming_receipt() {
        let _guard = db::TEST_POOL_LOCK.lock().await;
        let pool = pool().await;
        let repo = seed_repo(&pool).await;
        let filler = format!("fixture/filler-{}", uuid::Uuid::new_v4().simple());
        // `running` with a live lease: runnable, and not reclaimable by workers.
        sqlx::query(
            "INSERT INTO review_jobs (repo, pr_number, head_sha, status, queue_name, run_at,
                                       lease_id, leased_until, organization_id)
             VALUES ($1, 1, $2, 'running', 'reviews', NOW(), gen_random_uuid(),
                     NOW() + INTERVAL '1 hour', $3::text::uuid)",
        )
        .bind(&filler)
        .bind(format!("sha-{filler}"))
        .bind(db::DEFAULT_ORGANIZATION_ID)
        .execute(pool.as_pg())
        .await
        .unwrap();

        let delivery_id = format!("backpressure-{}", uuid::Uuid::new_v4().simple());
        let sha = format!("over-limit-{}", uuid::Uuid::new_v4().simple());
        let payload = pr_payload(&repo, &sha);
        let response = ingest_review_delivery_with_pool(&pool, &payload, &delivery_id, 1)
            .await
            .unwrap_err()
            .into_response();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            response.headers().get(RETRY_AFTER).unwrap(),
            axum::http::HeaderValue::from_static("30")
        );
        let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
        assert!(String::from_utf8_lossy(&body).contains("queue_backpressure"));

        let jobs: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM review_jobs WHERE head_sha = $1")
            .bind(&sha)
            .fetch_one(pool.as_pg())
            .await
            .unwrap();
        assert_eq!(jobs, 0, "a shed delivery must not enqueue work");
        let receipt: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM webhook_deliveries WHERE delivery_id = $1)",
        )
        .bind(&delivery_id)
        .fetch_one(pool.as_pg())
        .await
        .unwrap();
        assert!(!receipt, "a shed delivery must not consume its receipt");

        sqlx::query("DELETE FROM review_jobs WHERE repo = $1")
            .bind(&filler)
            .execute(pool.as_pg())
            .await
            .unwrap();
        cleanup(&pool, &repo, &delivery_id).await;
    }

    #[tokio::test]
    async fn under_limit_enqueues_and_consumes_receipt() {
        let _guard = db::TEST_POOL_LOCK.lock().await;
        let pool = pool().await;
        let repo = seed_repo(&pool).await;
        let delivery_id = format!("admitted-{}", uuid::Uuid::new_v4().simple());
        let sha = format!("under-limit-{}", uuid::Uuid::new_v4().simple());
        let payload = pr_payload(&repo, &sha);
        let body = ingest_review_delivery_with_pool(&pool, &payload, &delivery_id, 10_000)
            .await
            .unwrap()
            .0;
        assert_eq!(body["status"], "ok");
        assert!(body["job_id"].is_i64(), "{body}");

        let (jobs, receipt): (i64, bool) = sqlx::query_as(
            "SELECT
               (SELECT COUNT(*) FROM review_jobs WHERE head_sha = $1),
               EXISTS(SELECT FROM webhook_deliveries WHERE delivery_id = $2)",
        )
        .bind(&sha)
        .bind(&delivery_id)
        .fetch_one(pool.as_pg())
        .await
        .unwrap();
        assert_eq!(jobs, 1);
        assert!(receipt);
        cleanup(&pool, &repo, &delivery_id).await;
    }

    #[tokio::test]
    async fn depth_check_failure_fails_closed() {
        let pool = pool().await;
        pool.close().await;
        let repo = db::models::Repo {
            id: 0,
            github_id: Some(1),
            full_name: "fixture/closed".into(),
            owner: "fixture".into(),
            name: "closed".into(),
            default_branch: None,
            installation_id: 1,
            installation_status: None,
            private: true,
            active: true,
            config_json: None,
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
        };
        let err = ingest_review_delivery_with_pool(
            &pool,
            &pr_payload(&repo, "closed-sha"),
            "closed-delivery",
            10_000,
        )
        .await
        .unwrap_err();
        assert!(matches!(
            err,
            WebhookError::Status(StatusCode::SERVICE_UNAVAILABLE)
        ));
    }
}
