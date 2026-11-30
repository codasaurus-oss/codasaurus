use crate::retry::{is_reqwest_error_retryable, retry_async, RetryConfig};
use crate::state::ReviewState;
use anyhow::Result;
use reqwest::Method;
use std::sync::LazyLock;
use std::time::Duration;
use tracing::Instrument;

const PER_PAGE: usize = crate::util::github::PR_FILES_PER_PAGE;
/// GitHub exposes at most 3,000 PR files (30 pages of 100).
const MAX_PR_FILE_PAGES: usize = crate::util::github::MAX_PR_FILE_PAGES;

// The one process-wide GitHub base lives in `crate::github_api`. These
// re-exports keep the historical seam names used by callers and tests.
pub(crate) use crate::github_api::base as github_api_base;

/// Build a production-configured GitHub API client with timeouts and pooling.
pub(crate) static GITHUB_CLIENT: LazyLock<Option<reqwest::Client>> = LazyLock::new(|| {
    match reqwest::Client::builder()
        .timeout(Duration::from_secs(60))
        .connect_timeout(Duration::from_secs(10))
        .pool_max_idle_per_host(10)
        .pool_idle_timeout(Duration::from_secs(180))
        .tcp_nodelay(true)
        .build()
    {
        Ok(client) => Some(client),
        Err(error) => {
            tracing::error!(error = %error, "failed to build GitHub API client");
            None
        }
    }
});

/// Fetch the complete PR object for a comment-triggered review.
pub async fn fetch_pull_request(
    token: &str,
    repo_name: &str,
    pr_number: i64,
) -> Result<serde_json::Value> {
    let client = GITHUB_CLIENT
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("GitHub API client not available (failed to initialize)"))?;
    let headers = github_api_headers(&format!("Bearer {token}"))?;
    let url = crate::github_api::url(&format!("/repos/{repo_name}/pulls/{pr_number}"));
    github_get(
        client,
        &headers,
        &url,
        "fetch_pull_request",
        &RetryConfig::api_default(),
    )
    .await
}

pub(crate) fn pull_request_head(pr: &serde_json::Value) -> Result<&str> {
    pr["head"]["sha"]
        .as_str()
        .filter(|sha| !sha.is_empty())
        .ok_or_else(|| anyhow::anyhow!("GitHub pull request response is missing its head SHA"))
}

/// Concatenate the first `max_files` non-empty patches into one bounded diff.
pub(crate) fn unified_diff_from_files(
    files: &[serde_json::Value],
    max_files: usize,
    max_bytes: usize,
) -> String {
    let mut diff = String::new();
    for f in files.iter().take(max_files) {
        let name = f["filename"].as_str().unwrap_or("?");
        let patch = f["patch"].as_str().unwrap_or("");
        if patch.is_empty() {
            continue;
        }
        use std::fmt::Write as _;
        let _ = write!(diff, "--- a/{name}\n+++ b/{name}\n{patch}\n");
        if diff.len() > max_bytes {
            break;
        }
    }
    diff
}

/// GET a GitHub API resource with the shared retry policy.
pub(crate) async fn github_get<T: serde::de::DeserializeOwned>(
    client: &reqwest::Client,
    headers: &reqwest::header::HeaderMap,
    url: &str,
    op: &'static str,
    retry: &RetryConfig,
) -> Result<T> {
    github_request(Method::GET, client, headers, url, None, op, retry).await
}

/// POST a JSON body to a GitHub API resource with the shared retry policy.
/// `body` is `None` for endpoints like the installation-token exchange that
/// take no parameters.
pub(crate) async fn github_post<T: serde::de::DeserializeOwned>(
    client: &reqwest::Client,
    headers: &reqwest::header::HeaderMap,
    url: &str,
    body: Option<&serde_json::Value>,
    op: &'static str,
    retry: &RetryConfig,
) -> Result<T> {
    github_request(Method::POST, client, headers, url, body, op, retry).await
}

async fn github_request<T: serde::de::DeserializeOwned>(
    method: Method,
    client: &reqwest::Client,
    headers: &reqwest::header::HeaderMap,
    url: &str,
    body: Option<&serde_json::Value>,
    op: &'static str,
    retry: &RetryConfig,
) -> Result<T> {
    let span = tracing::info_span!(
        target: crate::telemetry::OTEL_TARGET,
        "github.api.request",
        github.operation = op,
        http.request.method = %method,
        http.response.status_code = tracing::field::Empty,
    );
    retry_async(retry, op, &is_reqwest_error_retryable, || async {
        let mut req = client.request(method.clone(), url).headers(headers.clone());
        if let Some(body) = body {
            req = req.json(body);
        }
        let response = req.send().await?;
        tracing::Span::current().record("http.response.status_code", response.status().as_u16());
        response
            .error_for_status()?
            .json()
            .await
            .map_err(Into::into)
    })
    .instrument(span)
    .await
}

/// Same auth/User-Agent headers reused across all GitHub API calls.
pub(crate) fn github_api_headers(auth_header: &str) -> Result<reqwest::header::HeaderMap> {
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        reqwest::header::AUTHORIZATION,
        reqwest::header::HeaderValue::from_str(auth_header)
            .map_err(|e| anyhow::anyhow!("Invalid GitHub auth token: {e}"))?,
    );
    headers.insert(
        reqwest::header::ACCEPT,
        reqwest::header::HeaderValue::from_static("application/vnd.github+json"),
    );
    headers.insert(
        reqwest::header::USER_AGENT,
        reqwest::header::HeaderValue::from_static(concat!(
            "codasaurus/",
            env!("CARGO_PKG_VERSION")
        )),
    );
    Ok(headers)
}

/// Fetch all changed files for a PR. GitHub caps this endpoint at 3,000 files.
pub(crate) async fn fetch_pr_files(
    client: &reqwest::Client,
    repo_name: &str,
    pr_number: i64,
    auth_header: &str,
) -> Result<Vec<serde_json::Value>> {
    let headers = github_api_headers(auth_header)?;
    let mut all_files = Vec::new();
    for page_number in 1..=MAX_PR_FILE_PAGES {
        let url = crate::github_api::url(&format!(
            "/repos/{repo_name}/pulls/{pr_number}/files?per_page={PER_PAGE}&page={page_number}"
        ));
        let page: Vec<serde_json::Value> = github_get(
            client,
            &headers,
            &url,
            "fetch_pr_files_page",
            &RetryConfig::api_default(),
        )
        .await?;
        let is_last_page = page.len() < PER_PAGE;
        all_files.extend(page);
        if is_last_page || page_number == MAX_PR_FILE_PAGES {
            return Ok(all_files);
        }
    }

    unreachable!("the bounded page loop always returns")
}

/// Fingerprint prefixes already posted on this PR, read from GitHub because a
/// persisted finding may never have been commented. Failures return empty so a
/// duplicate is preferred to hiding a blocking finding.
pub(crate) async fn posted_inline_fingerprints(
    client: &reqwest::Client,
    headers: &reqwest::header::HeaderMap,
    repo_name: &str,
    pr_number: i64,
) -> std::collections::HashSet<String> {
    let mut seen = std::collections::HashSet::new();
    for page in 1..=MAX_INLINE_COMMENT_PAGES {
        let url = crate::github_api::url(&format!(
            "/repos/{repo_name}/pulls/{pr_number}/comments?per_page={PER_PAGE}&page={page}"
        ));
        let fetched = github_get::<Vec<serde_json::Value>>(
            client,
            headers,
            &url,
            "list_review_comments",
            &RetryConfig::api_default(),
        )
        .await;
        let Ok(comments) = fetched else {
            tracing::warn!(
                repo = repo_name,
                pr_number,
                "listing review comments failed; inline comments may be duplicated"
            );
            break;
        };
        let count = comments.len();
        for c in comments {
            if let Some(body) = c["body"].as_str() {
                seen.extend(parse_fingerprint_markers(body));
            }
        }
        if count < PER_PAGE {
            break;
        }
    }
    seen
}

/// Pages of inline comments to scan. Past this a PR has more review comments
/// than we would ever post, and the scan costs more than a duplicate.
const MAX_INLINE_COMMENT_PAGES: usize = 10;
/// Bound review-history scans to 10 pages of 100 reviews. Past this bound the
/// marker may be missed and a duplicate review is possible: GitHub's create-
/// review endpoint is not idempotent, so we prefer a bounded scan over an
/// unbounded listing on every publish.
const MAX_REVIEW_PAGES: usize = 10;

/// Pull every `fingerprint: <hex>` marker out of one comment body. The marker is
/// written by [`crate::bot::markdown::inline_finding_comment`]; keep the two in step.
fn parse_fingerprint_markers(body: &str) -> Vec<String> {
    body.match_indices("fingerprint: ")
        .map(|(i, m)| {
            body[i + m.len()..]
                .chars()
                .take_while(char::is_ascii_hexdigit)
                .collect::<String>()
        })
        .filter(|fp: &String| !fp.is_empty())
        .collect()
}

/// Marker appended to every issue comment owned by this module so a retry can
/// find the comment a previous run created even when its persisted id is gone.
const COMMENT_MARKER_PREFIX: &str = "<!-- codasaurus:comment:";
const COMMENT_MARKER_SUFFIX: &str = " -->";
/// Bound issue-comment scans: 10 pages of 100 covers an ordinary high-activity
/// PR, and a deeper miss is cheaper to leave to a safe reconciling retry.
const MAX_ISSUE_COMMENT_PAGES: usize = 10;

fn comment_marker(kind: &str) -> String {
    format!("{COMMENT_MARKER_PREFIX}{kind}{COMMENT_MARKER_SUFFIX}")
}

fn with_comment_marker(body: &str, kind: &str) -> String {
    let marker = comment_marker(kind);
    if body.contains(&marker) {
        body.to_owned()
    } else {
        format!("{body}\n{marker}")
    }
}

/// Marker appended to every pull-request review posted by this path. It is
/// stable for a given head SHA + kind and distinct across kinds, so a retry can
/// recognise a review an earlier attempt created.
const REVIEW_MARKER_PREFIX: &str = "<!-- codasaurus:review:";
const REVIEW_MARKER_SUFFIX: &str = " -->";

pub(crate) fn review_marker(head_sha: &str, kind: &str) -> String {
    format!("{REVIEW_MARKER_PREFIX}{head_sha}:{kind}{REVIEW_MARKER_SUFFIX}")
}

pub(crate) fn with_review_marker(body: &str, head_sha: &str, kind: &str) -> String {
    let marker = review_marker(head_sha, kind);
    if body.contains(&marker) {
        body.to_owned()
    } else {
        format!("{body}\n{marker}")
    }
}

/// PATCH an issue comment with the shared retry policy. `Ok(false)` means the
/// id is unusable (404, 403, 5xx after retries); the caller reconciles it.
async fn patch_issue_comment(
    client: &reqwest::Client,
    headers: &reqwest::header::HeaderMap,
    update_url: &str,
    body: &str,
) -> Result<bool> {
    let resp = retry_async(
        &RetryConfig::api_default(),
        "update_comment",
        &is_reqwest_error_retryable,
        || async {
            client
                .patch(update_url)
                .headers(headers.clone())
                .json(&serde_json::json!({"body": body}))
                .send()
                .await
                .map_err(Into::into)
        },
    )
    .await?;
    Ok(resp.status().is_success())
}

/// Find the newest comment carrying `marker`. Listing errors propagate so the
/// job retries instead of posting a possible duplicate.
async fn find_marked_comment(
    client: &reqwest::Client,
    headers: &reqwest::header::HeaderMap,
    api_base: &str,
    repo_name: &str,
    pr_number: i64,
    marker: &str,
) -> Result<Option<i64>> {
    let mut comments = Vec::new();
    for page in 1..=MAX_ISSUE_COMMENT_PAGES {
        let url = format!(
            "{api_base}/repos/{repo_name}/issues/{pr_number}/comments?per_page={PER_PAGE}&page={page}"
        );
        let page_comments: Vec<serde_json::Value> = github_get(
            client,
            headers,
            &url,
            "list_issue_comments",
            &RetryConfig::api_default(),
        )
        .await?;
        let is_last_page = page_comments.len() < PER_PAGE;
        comments.extend(page_comments);
        if is_last_page {
            break;
        }
    }
    // GitHub lists issue comments oldest first; prefer the newest survivor.
    Ok(comments.iter().rev().find_map(|c| {
        if c["body"].as_str().is_some_and(|b| b.contains(marker)) {
            c["id"].as_i64()
        } else {
            None
        }
    }))
}

/// Post or update an issue comment using a named slot for idempotency
/// (`walkthrough`, `llm_summary`, `describe`, …) so slots never overwrite each other.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn post_or_update_comment(
    client: &reqwest::Client,
    auth_header: &str,
    repo_name: &str,
    pr_number: i64,
    body: &str,
    state: &Option<ReviewState>,
    kind: &str,
) -> Result<i64> {
    let stored = match state {
        Some(s) => s.get_comment_id_async(repo_name, pr_number, kind).await,
        None => Ok(None),
    };
    let comment_id = post_or_update_comment_inner(
        client,
        auth_header,
        crate::github_api::base(),
        repo_name,
        pr_number,
        body,
        stored,
        kind,
    )
    .await?;

    if comment_id > 0 {
        if let Some(s) = state {
            if let Err(e) = s
                .set_comment_id_async(repo_name, pr_number, kind, comment_id)
                .await
            {
                tracing::warn!(%kind, comment_id, error = %e, "failed to store comment ID");
            }
        }
    }
    Ok(comment_id)
}

/// Inner implementation with an injectable API base and a pre-resolved stored
/// id, so the reconciliation paths can be driven against a local stub.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn post_or_update_comment_inner(
    client: &reqwest::Client,
    auth_header: &str,
    api_base: &str,
    repo_name: &str,
    pr_number: i64,
    body: &str,
    stored: Result<Option<i64>>,
    kind: &str,
) -> Result<i64> {
    let headers = github_api_headers(auth_header)?;
    let body = with_comment_marker(body, kind);

    if let Ok(Some(comment_id)) = stored {
        let update_url = format!("{api_base}/repos/{repo_name}/issues/comments/{comment_id}");
        match patch_issue_comment(client, &headers, &update_url, &body).await {
            Ok(true) => {
                tracing::info!(%kind, comment_id, "updated existing PR comment in place");
                return Ok(comment_id);
            }
            Ok(false) => {
                tracing::warn!(%kind, comment_id, "stored comment id failed; reconciling by marker")
            }
            Err(e) => {
                tracing::warn!(%kind, comment_id, error = %e, "stored comment id failed; reconciling by marker")
            }
        }
    } else if let Err(e) = stored {
        tracing::warn!(%kind, error = %e, "failed to load comment slot; reconciling by marker");
    }

    // Reconciliation is the only safe way to create: a listing failure must
    // surface so the at-least-once job retries instead of adding a duplicate.
    let marker = comment_marker(kind);
    let found =
        find_marked_comment(client, &headers, api_base, repo_name, pr_number, &marker).await?;

    if let Some(comment_id) = found {
        let update_url = format!("{api_base}/repos/{repo_name}/issues/comments/{comment_id}");
        if !patch_issue_comment(client, &headers, &update_url, &body).await? {
            anyhow::bail!("reconciled comment {comment_id} for {kind} could not be updated");
        }
        tracing::info!(%kind, comment_id, "updated reconciled PR comment in place");
        return Ok(comment_id);
    }

    let url = format!("{api_base}/repos/{repo_name}/issues/{pr_number}/comments");
    let resp: serde_json::Value = retry_async(
        &RetryConfig::api_default(),
        "create_comment",
        &is_reqwest_error_retryable,
        || async {
            client
                .post(&url)
                .headers(headers.clone())
                .json(&serde_json::json!({"body": body}))
                .send()
                .await?
                .error_for_status()?
                .json()
                .await
                .map_err(Into::into)
        },
    )
    .await?;

    Ok(resp["id"].as_i64().unwrap_or(0))
}

/// Parse GitHub `Link: <url>; rel="next"` header (SSRF-safe: api.github.com only).
pub(crate) fn next_github_link(headers: &reqwest::header::HeaderMap) -> Option<String> {
    let link = headers.get(reqwest::header::LINK)?.to_str().ok()?;
    for part in link.split(',') {
        let part = part.trim();
        if !(part.contains("rel=\"next\"") || part.contains("rel='next'")) {
            continue;
        }
        let start = part.find('<')? + 1;
        let end = part.find('>')?;
        if start >= end {
            continue;
        }
        let candidate = &part[start..end];
        let Ok(url) = url::Url::parse(candidate) else {
            continue;
        };
        let Some(host) = url.host_str() else {
            continue;
        };
        if host.eq_ignore_ascii_case("api.github.com")
            && url.scheme() == "https"
            && url.port_or_known_default() == Some(443)
            && url.username().is_empty()
            && url.password().is_none()
        {
            return Some(candidate.to_string());
        }
    }
    None
}

/// True when GitHub already has a review for `head_sha`. A set `marker` is
/// matched in addition to `head_sha`, so an earlier attempt's review is found
/// even when GitHub normalises or omits `commit_id`.
pub(crate) async fn review_exists(
    client: &reqwest::Client,
    auth_header: &str,
    repo_name: &str,
    pr_number: i64,
    head_sha: &str,
    marker: Option<&str>,
) -> Result<bool> {
    if head_sha.is_empty() {
        return Ok(false);
    }
    let headers = github_api_headers(auth_header)?;
    for page in 1..=MAX_REVIEW_PAGES {
        let url = format!(
            "{}/repos/{repo_name}/pulls/{pr_number}/reviews?per_page=100&page={page}",
            github_api_base(),
        );
        let reviews: Vec<serde_json::Value> = github_get(
            client,
            &headers,
            &url,
            "list_pr_reviews",
            &RetryConfig::quick(),
        )
        .await?;
        let page_len = reviews.len();
        if reviews.iter().any(|r| match marker {
            // Keep the original SHA check and add the marker: an earlier
            // attempt's review is found even if GitHub reports a different or
            // missing `commit_id`.
            Some(m) => {
                r["body"].as_str().is_some_and(|body| body.contains(m))
                    || r["commit_id"].as_str().is_some_and(|sha| sha == head_sha)
            }
            None => r["commit_id"].as_str().is_some_and(|sha| sha == head_sha),
        }) {
            return Ok(true);
        }
        if page_len < 100 {
            break;
        }
    }
    Ok(false)
}

/// True when GitHub already has a review whose body carries `marker`.
///
/// Unlike [`review_exists`], this ignores `commit_id` on purpose: the auto-fix
/// review is a different kind from the Tier-1 review already posted for the
/// same commit, so SHA matching would suppress it entirely.
pub(crate) async fn review_exists_with_marker(
    client: &reqwest::Client,
    auth_header: &str,
    repo_name: &str,
    pr_number: i64,
    marker: &str,
) -> Result<bool> {
    let headers = github_api_headers(auth_header)?;
    for page in 1..=MAX_REVIEW_PAGES {
        let url = format!(
            "{}/repos/{repo_name}/pulls/{pr_number}/reviews?per_page=100&page={page}",
            github_api_base(),
        );
        let reviews: Vec<serde_json::Value> = github_get(
            client,
            &headers,
            &url,
            "list_pr_reviews",
            &RetryConfig::quick(),
        )
        .await?;
        let page_len = reviews.len();
        if reviews
            .iter()
            .any(|r| r["body"].as_str().is_some_and(|body| body.contains(marker)))
        {
            return Ok(true);
        }
        if page_len < 100 {
            break;
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::{next_github_link, parse_fingerprint_markers};

    #[test]
    fn pagination_only_accepts_the_authenticated_github_api_origin() {
        let mut headers = reqwest::header::HeaderMap::new();
        for url in [
            "http://api.github.com/app/installations?page=2",
            "https://api.github.com:444/app/installations?page=2",
            "https://user@api.github.com/app/installations?page=2",
            "https://other.example/app/installations?page=2",
        ] {
            headers.insert(
                reqwest::header::LINK,
                format!("<{url}>; rel=\"next\"").parse().unwrap(),
            );
            assert_eq!(next_github_link(&headers), None);
        }
        let next = "https://api.github.com/app/installations?page=2";
        headers.insert(
            reqwest::header::LINK,
            format!("<{next}>; rel=\"next\"").parse().unwrap(),
        );
        assert_eq!(next_github_link(&headers).as_deref(), Some(next));
    }

    #[test]
    fn reads_the_marker_inline_comments_actually_write() {
        let f = crate::detectors::Finding {
            detector: "secrets".into(),
            severity: "blocking",
            file: "a.rs".into(),
            line: 3,
            column: 0,
            message: "hardcoded token".into(),
            suggestion: None,
            evidence: None,
            codemod: None,
            confidence: None,
            judge_rationale: None,
            reachability: None,
        };
        let body = crate::bot::markdown::inline_finding_comment(&f);
        let fp = crate::bot::markdown::short_fp(&f);
        assert_eq!(parse_fingerprint_markers(&body), vec![fp]);
    }

    #[test]
    fn ignores_bodies_without_a_marker() {
        assert!(parse_fingerprint_markers("nice catch, fixing now").is_empty());
        // The trailing `</code>` must not end up in the fingerprint.
        assert_eq!(
            parse_fingerprint_markers("<code>fingerprint: abc123</code>"),
            vec!["abc123".to_string()]
        );
    }

    // Local GitHub stub used by the comment-reconciliation tests. The production
    // function builds api.github.com URLs; the inner seam takes a base so no
    // network egress or new test dependency is needed.
    struct CommentStub {
        base: String,
        log: std::sync::Arc<std::sync::Mutex<Vec<(String, String, serde_json::Value)>>>,
        server: tokio::task::JoinHandle<()>,
    }

    impl CommentStub {
        async fn start(
            patch_status: u16,
            list_status: u16,
            listed: Vec<serde_json::Value>,
        ) -> Self {
            use axum::{extract::Request, http::StatusCode, response::IntoResponse, Json, Router};
            let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let logged = std::sync::Arc::clone(&log);
            let app = Router::new().fallback(move |request: Request| {
                let logged = std::sync::Arc::clone(&logged);
                let listed = listed.clone();
                async move {
                    let (parts, body) = request.into_parts();
                    let method = parts.method.to_string();
                    let path = parts.uri.path().to_string();
                    let bytes = axum::body::to_bytes(body, 1 << 20)
                        .await
                        .unwrap_or_default();
                    let payload = serde_json::from_slice::<serde_json::Value>(&bytes)
                        .unwrap_or(serde_json::Value::Null);
                    logged
                        .lock()
                        .unwrap()
                        .push((method.clone(), path.clone(), payload));
                    if method == "GET" {
                        if list_status != 200 {
                            return StatusCode::from_u16(list_status).unwrap().into_response();
                        }
                        return Json(listed).into_response();
                    }
                    if method == "PATCH" {
                        // Only the stale stored id fails; the reconciled id succeeds.
                        if patch_status != 200 && path.ends_with("/issues/comments/101") {
                            return StatusCode::from_u16(patch_status).unwrap().into_response();
                        }
                        return Json(serde_json::json!({"id": 101})).into_response();
                    }
                    if method == "POST" {
                        return Json(serde_json::json!({"id": 900})).into_response();
                    }
                    StatusCode::NOT_FOUND.into_response()
                }
            });
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
            Self { base, log, server }
        }

        fn entries(&self) -> Vec<(String, String, serde_json::Value)> {
            self.log.lock().unwrap().clone()
        }

        fn methods(&self) -> Vec<String> {
            self.entries().into_iter().map(|(m, _, _)| m).collect()
        }
    }

    impl Drop for CommentStub {
        fn drop(&mut self) {
            self.server.abort();
        }
    }

    const MARKER: &str = "<!-- codasaurus:comment:walkthrough -->";

    fn marked_comment(id: i64) -> serde_json::Value {
        serde_json::json!({"id": id, "body": format!("older walkthrough\n{MARKER}")})
    }

    async fn post_to_stub(
        stub: &CommentStub,
        body: &str,
        stored: anyhow::Result<Option<i64>>,
    ) -> anyhow::Result<i64> {
        super::post_or_update_comment_inner(
            &reqwest::Client::new(),
            "Bearer test",
            &stub.base,
            "owner/repo",
            7,
            body,
            stored,
            "walkthrough",
        )
        .await
    }

    #[tokio::test]
    async fn failed_stored_patch_reconciles_to_marked_comment_without_creating() {
        let stub = CommentStub::start(404, 200, vec![marked_comment(777)]).await;
        let id = post_to_stub(&stub, "new walkthrough", Ok(Some(101)))
            .await
            .unwrap();
        assert_eq!(id, 777);
        let entries = stub.entries();
        assert_eq!(entries.iter().filter(|(m, _, _)| m == "PATCH").count(), 2);
        assert!(entries
            .iter()
            .any(|(m, p, _)| m == "PATCH" && p.ends_with("/issues/comments/777")));
        assert_eq!(entries.iter().filter(|(m, _, _)| m == "POST").count(), 0);
    }

    #[tokio::test]
    async fn missing_stored_id_reconciles_to_marked_comment_without_creating() {
        let stub = CommentStub::start(200, 200, vec![marked_comment(777)]).await;
        let id = post_to_stub(&stub, "new walkthrough", Ok(None))
            .await
            .unwrap();
        assert_eq!(id, 777);
        let entries = stub.entries();
        assert_eq!(entries.iter().filter(|(m, _, _)| m == "PATCH").count(), 1);
        assert!(entries
            .iter()
            .any(|(m, p, _)| m == "PATCH" && p.ends_with("/issues/comments/777")));
        assert_eq!(entries.iter().filter(|(m, _, _)| m == "POST").count(), 0);
    }

    #[tokio::test]
    async fn no_markered_comment_creates_once_with_marker() {
        let stub = CommentStub::start(
            200,
            200,
            vec![serde_json::json!({"id": 5, "body": "unrelated human comment"})],
        )
        .await;
        let id = post_to_stub(&stub, "new walkthrough", Ok(None))
            .await
            .unwrap();
        assert_eq!(id, 900);
        let entries = stub.entries();
        assert_eq!(entries.iter().filter(|(m, _, _)| m == "POST").count(), 1);
        let posted = entries.iter().find(|(m, _, _)| m == "POST").unwrap().2["body"]
            .as_str()
            .unwrap();
        assert!(posted.contains(MARKER));
        assert_eq!(posted.matches(MARKER).count(), 1);
    }

    #[tokio::test]
    async fn failed_listing_returns_error_and_never_creates() {
        let stub = CommentStub::start(404, 403, Vec::new()).await;
        let result = post_to_stub(&stub, "new walkthrough", Ok(Some(101))).await;
        assert!(result.is_err(), "{result:?}");
        assert_eq!(stub.methods().iter().filter(|m| *m == "POST").count(), 0);
    }
}
