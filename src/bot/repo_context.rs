//! Build remote repo awareness for PR reviews (manifests, guidelines, CODEOWNERS, issues).

use super::codeowners::{owners_for_paths, parse_codeowners};
use super::github_files::{fetch_first_existing, fetch_repo_files_parallel};
use crate::context::guidelines::GuidelineFile;
use crate::llm::{IssueContext, ReviewContext};
use crate::parser::ParsedFile;
use crate::retry::{is_reqwest_error_retryable, retry_async, RetryConfig};
use anyhow::Result;
use regex::Regex;
use reqwest::header::HeaderMap;
use std::collections::HashSet;
use std::sync::{Arc, LazyLock};
use tokio::sync::Semaphore;

static ISSUE_REF_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:fixes|closes|resolves|fix(?:es)?)\s+#(\d+)\b").expect("issue ref regex")
});

/// Bare `#123` mentions (titles often use these without Fixes/Closes).
static ISSUE_HASH_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"#(\d+)\b").expect("issue hash regex"));

static JIRA_KEY_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b([A-Z][A-Z0-9]+-\d+)\b").expect("jira key regex"));

static LINEAR_ISSUE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"linear\.app/[^\s]+/issue/([A-Z]+-\d+)").expect("linear issue regex")
});

const GUIDELINE_PATHS: &[&str] = &[
    "CONTRIBUTING.md",
    "AGENTS.md",
    "CLAUDE.md",
    ".github/CONTRIBUTING.md",
    "docs/CONTRIBUTING.md",
];

const CODEOWNERS_PATHS: &[&str] = &["CODEOWNERS", ".github/CODEOWNERS", "docs/CODEOWNERS"];

/// Remote context gathered for one PR review.
#[derive(Debug, Default)]
pub struct RemoteRepoContext {
    pub manifests_added: usize,
    pub guidelines: Vec<GuidelineFile>,
    pub codeowner_reviewers: Vec<String>,
    pub linked_issues: Vec<IssueContext>,
    /// Compact text for LLM / walkthrough.
    pub summary: String,
}

/// Infer which dependency manifests we need from changed file languages/paths.
pub fn needed_manifests(changed_paths: &[String]) -> Vec<&'static str> {
    let mut need = HashSet::new();
    for path in changed_paths {
        let lower = path.to_lowercase();
        let ext = lower.rsplit('.').next().unwrap_or("");
        let base = lower.rsplit('/').next().unwrap_or("");
        if matches!(
            ext,
            "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" | "vue" | "svelte"
        ) || base == "package.json"
        {
            need.insert("package.json");
        }
        if matches!(ext, "rs") || base == "cargo.toml" {
            need.insert("Cargo.toml");
        }
        if matches!(ext, "py" | "pyi")
            || base == "requirements.txt"
            || base == "pyproject.toml"
            || base == "setup.py"
        {
            need.insert("pyproject.toml");
            need.insert("requirements.txt");
        }
        if matches!(ext, "go") || base == "go.mod" {
            need.insert("go.mod");
        }
    }
    need.into_iter().collect()
}

/// Fetch missing manifests at `git_ref` and parse them into `ParsedFile`s.
/// Also probes nested package manifests next to changed files (monorepos).
pub async fn bootstrap_manifests(
    client: &reqwest::Client,
    headers: &HeaderMap,
    repo: &str,
    git_ref: &str,
    changed_paths: &[String],
    already_have: &HashSet<String>,
) -> Result<Vec<ParsedFile>> {
    let mut out = Vec::new();
    let mut attempted = HashSet::new();

    let mut candidates: Vec<String> = needed_manifests(changed_paths)
        .into_iter()
        .map(str::to_string)
        .collect();

    // Nested monorepo: for `packages/foo/src/a.ts` also try `packages/foo/package.json`.
    for path in changed_paths.iter().take(80) {
        if let Some(parent) = path.rsplit_once('/').map(|(p, _)| p) {
            let lower = path.to_lowercase();
            let ext = lower.rsplit('.').next().unwrap_or("");
            if matches!(
                ext,
                "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" | "vue" | "svelte"
            ) {
                candidates.push(format!("{parent}/package.json"));
            } else if ext == "rs" {
                candidates.push(format!("{parent}/Cargo.toml"));
                // Walk one level up for workspace crates: crate/src/lib.rs → crate/Cargo.toml
                if let Some(grand) = parent.rsplit_once('/').map(|(p, _)| p) {
                    if parent.ends_with("/src") {
                        candidates.push(format!("{grand}/Cargo.toml"));
                    }
                }
            } else if matches!(ext, "py" | "pyi") {
                candidates.push(format!("{parent}/pyproject.toml"));
                candidates.push(format!("{parent}/requirements.txt"));
            } else if ext == "go" {
                candidates.push(format!("{parent}/go.mod"));
            }
        }
    }

    candidates.sort();
    candidates.dedup();
    candidates.truncate(24);

    let mut to_fetch = Vec::new();
    for path in candidates {
        let key = path.to_lowercase();
        if !attempted.insert(key.clone()) {
            continue;
        }
        if already_have
            .iter()
            .any(|p| p.eq_ignore_ascii_case(&path) || p.ends_with(&format!("/{key}")))
        {
            continue;
        }
        to_fetch.push(path);
    }

    let fetched = fetch_repo_files_parallel(client, headers, repo, &to_fetch, git_ref, 5).await;
    for (path, content) in fetched {
        if let Ok(parsed) = crate::parser::parse_file(&path, &content) {
            out.push(parsed);
        }
    }
    Ok(out)
}

/// Fetch guideline markdown files from the repo (up to a few known names).
///
/// `guidelines.contributing_guidelines` is tried first when set. It is a repo-
/// relative path here rather than a local filesystem path: reviews read the repo
/// over the GitHub API, never from a checkout.
pub async fn fetch_guidelines(
    client: &reqwest::Client,
    headers: &HeaderMap,
    repo: &str,
    git_ref: &str,
) -> Result<Vec<GuidelineFile>> {
    let configured = crate::config::load(None)
        .ok()
        .and_then(|c| c.guidelines.contributing_guidelines)
        .map(|p| {
            p.trim_start_matches("./")
                .trim_start_matches('/')
                .to_string()
        })
        .filter(|p| !p.is_empty() && !GUIDELINE_PATHS.contains(&p.as_str()));
    let candidates: Vec<String> = configured
        .into_iter()
        .chain(GUIDELINE_PATHS.iter().map(|p| (*p).to_string()))
        .collect();
    let fetched = fetch_repo_files_parallel(client, headers, repo, &candidates, git_ref, 5).await;

    let mut files = Vec::new();
    for path in &candidates {
        if files.len() >= MAX_GUIDELINE_FILES {
            break;
        }
        if let Some((_, content)) = fetched.iter().find(|(p, _)| p == path) {
            if let Some(gf) = GuidelineFile::from_content(path, path, content.clone()) {
                files.push(gf);
            }
        }
    }
    Ok(files)
}

/// Guideline files carried into the prompt. Each one costs tokens on every review.
const MAX_GUIDELINE_FILES: usize = 3;

/// CODEOWNERS → reviewer logins for changed paths.
pub async fn fetch_codeowner_reviewers(
    client: &reqwest::Client,
    headers: &HeaderMap,
    repo: &str,
    git_ref: &str,
    changed_paths: &[String],
) -> Result<Vec<String>> {
    let Some((path, content)) =
        fetch_first_existing(client, headers, repo, CODEOWNERS_PATHS, git_ref).await?
    else {
        return Ok(Vec::new());
    };
    let _ = path;
    let rules = parse_codeowners(&content);
    Ok(owners_for_paths(&rules, changed_paths))
}

/// Parse Fixes/Closes/Resolves #N (and bare `#N`) from PR title+body; fetch up to 3.
pub async fn fetch_linked_issues(
    client: &reqwest::Client,
    headers: &HeaderMap,
    repo: &str,
    pr_title: &str,
    pr_body: &str,
) -> Result<Vec<IssueContext>> {
    let haystack = format!("{pr_title}\n{pr_body}");
    let mut numbers: Vec<u64> = ISSUE_REF_RE
        .captures_iter(&haystack)
        .filter_map(|c| c.get(1)?.as_str().parse().ok())
        .collect();
    // Also pick bare #N from the title (and short body prefix) so linked issues
    // show up even when authors skip "Fixes #" wording.
    for cap in ISSUE_HASH_RE.captures_iter(pr_title) {
        if let Some(n) = cap.get(1).and_then(|m| m.as_str().parse().ok()) {
            numbers.push(n);
        }
    }
    for cap in ISSUE_HASH_RE.captures_iter(pr_body.chars().take(800).collect::<String>().as_str()) {
        if let Some(n) = cap.get(1).and_then(|m| m.as_str().parse().ok()) {
            numbers.push(n);
        }
    }
    numbers.sort_unstable();
    numbers.dedup();
    numbers.truncate(3);

    if numbers.is_empty() {
        return Ok(Vec::new());
    }

    let semaphore = Arc::new(Semaphore::new(5));
    let mut handles = Vec::with_capacity(numbers.len());
    for n in numbers {
        let cl = client.clone();
        let hdrs = headers.clone();
        let repo = repo.to_string();
        let sem = Arc::clone(&semaphore);
        handles.push(tokio::spawn(async move {
            let _permit = sem.acquire().await.ok()?;
            let url = crate::github_api::url(&format!("/repos/{repo}/issues/{n}"));
            let resp = retry_async(
                &RetryConfig::api_default(),
                "fetch_linked_issue",
                &is_reqwest_error_retryable,
                || async {
                    cl.get(&url)
                        .headers(hdrs.clone())
                        .send()
                        .await
                        .map_err(Into::into)
                },
            )
            .await
            .ok()?;
            if !resp.status().is_success() {
                return None;
            }
            let body = resp.json::<serde_json::Value>().await.ok()?;
            // Skip if it's actually a PR
            if body.get("pull_request").is_some() {
                return None;
            }
            let title = body["title"].as_str().unwrap_or("").to_string();
            let issue_body = body["body"].as_str().map(|s| {
                let t: String = s.chars().take(800).collect();
                t
            });
            Some(IssueContext {
                number: n,
                title,
                body: issue_body,
            })
        }));
    }

    let mut issues = Vec::with_capacity(handles.len());
    for h in handles {
        if let Ok(Some(issue)) = h.await {
            issues.push(issue);
        }
    }
    issues.sort_by_key(|i| i.number);
    Ok(issues)
}

/// Flatten Atlassian Document Format (ADF) or plain-string Jira descriptions.
pub fn jira_description_text(value: &serde_json::Value) -> Option<String> {
    if value.is_null() {
        return None;
    }
    if let Some(s) = value.as_str() {
        let t = s.trim();
        return if t.is_empty() {
            None
        } else {
            Some(t.chars().take(800).collect())
        };
    }
    let mut out = String::new();
    fn walk(node: &serde_json::Value, out: &mut String) {
        if let Some(t) = node.get("text").and_then(|v| v.as_str()) {
            if !out.is_empty() && !out.ends_with([' ', '\n']) {
                out.push(' ');
            }
            out.push_str(t);
        }
        if let Some(arr) = node.get("content").and_then(|v| v.as_array()) {
            for (i, child) in arr.iter().enumerate() {
                let before = out.len();
                walk(child, out);
                let ty = child.get("type").and_then(|v| v.as_str()).unwrap_or("");
                if matches!(
                    ty,
                    "paragraph" | "heading" | "bulletList" | "orderedList" | "listItem"
                ) && out.len() > before
                    && !out.ends_with('\n')
                {
                    out.push('\n');
                }
                if i + 1 < arr.len() && ty == "hardBreak" {
                    out.push('\n');
                }
            }
        }
    }
    walk(value, &mut out);
    let trimmed = out.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.chars().take(800).collect())
    }
}

fn ticket_number(key: &str) -> u64 {
    key.split('-')
        .next_back()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0)
}

fn unique_keys(haystack: &str, re: &Regex, limit: usize) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for caps in re.captures_iter(haystack) {
        let Some(m) = caps.get(1) else { continue };
        let key = m.as_str().to_string();
        if seen.insert(key.clone()) {
            out.push(key);
            if out.len() >= limit {
                break;
            }
        }
    }
    out
}

fn issue_tracker_client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(8))
        // The SSRF check validates only the configured base URL; a redirect
        // could otherwise send the tracker credentials to a different origin.
        .redirect(reqwest::redirect::Policy::none())
        .build()
        // Only a timeout and a redirect policy are set, so build cannot fail;
        // panic rather than fall back to a client that follows redirects.
        .expect("issue-tracker client configuration is valid")
}

/// Parse Jira keys (`PROJ-123`) and Linear URLs/ids from PR title+body; fetch when credentials exist.
pub async fn fetch_external_tickets(pr_title: &str, pr_body: &str) -> Vec<IssueContext> {
    let haystack = format!("{pr_title}\n{pr_body}");
    let mut out = Vec::new();

    let keys = unique_keys(&haystack, &JIRA_KEY_RE, 5);
    let linear_from_url = unique_keys(&haystack, &LINEAR_ISSUE_RE, 5);
    let mut linear_ids = linear_from_url.clone();
    // Bare PROJ-123 also works as a Linear identifier when Linear is configured.
    for k in &keys {
        if !linear_ids.iter().any(|id| id == k) {
            linear_ids.push(k.clone());
        }
    }
    linear_ids.truncate(5);

    let settings = if let Some(pool) = crate::bot::CONFIG_POOL.get() {
        crate::db::config::get_configs(
            pool,
            &[
                "jira_base_url",
                "jira_email",
                "jira_api_token",
                "linear_api_key",
            ],
        )
        .await
        .unwrap_or_default()
    } else {
        std::collections::HashMap::new()
    };
    let setting = |key: &str, env: &str| {
        settings
            .get(key)
            .filter(|value| !value.is_empty())
            .cloned()
            .or_else(|| std::env::var(env).ok().filter(|value| !value.is_empty()))
    };
    let jira_base = setting("jira_base_url", "JIRA_BASE_URL");
    let jira_email = setting("jira_email", "JIRA_EMAIL");
    let jira_token = setting("jira_api_token", "JIRA_API_TOKEN");
    let linear_key = setting("linear_api_key", "LINEAR_API_KEY");

    let jira_configured = jira_base.is_some() && jira_email.is_some() && jira_token.is_some();
    let linear_configured = linear_key.is_some();

    if !keys.is_empty() && !jira_configured && !linear_configured {
        tracing::debug!(
            count = keys.len(),
            "ticket keys in PR but issue tracker not configured; skipping"
        );
    }

    let jira = async {
        let (Some(base), Some(email), Some(token)) = (jira_base, jira_email, jira_token) else {
            return Vec::new();
        };
        if crate::ssrf::validate_http_url(base.trim(), false).is_err() {
            return Vec::new();
        }
        fetch_jira_issues(&issue_tracker_client(), &base, &email, &token, &keys).await
    };
    let linear = async {
        let Some(api_key) = linear_key else {
            return Vec::new();
        };
        fetch_linear_issues(
            &issue_tracker_client(),
            &api_key,
            &linear_ids,
            &linear_from_url,
        )
        .await
    };
    let (jira, linear) = tokio::join!(jira, linear);
    out.extend(jira);
    out.extend(linear);
    out
}

async fn fetch_jira_issues(
    client: &reqwest::Client,
    base: &str,
    email: &str,
    token: &str,
    keys: &[String],
) -> Vec<IssueContext> {
    let mut handles = Vec::with_capacity(keys.len());
    for key in keys {
        let client = client.clone();
        let base = base.trim_end_matches('/').to_string();
        let email = email.to_string();
        let token = token.to_string();
        let key = key.clone();
        handles.push(tokio::spawn(async move {
            let url = format!("{base}/rest/api/3/issue/{key}");
            let response = client
                .get(&url)
                .basic_auth(&email, Some(&token))
                .header("Accept", "application/json")
                .send()
                .await
                .ok()?;
            if !response.status().is_success() {
                return None;
            }
            let value = response.json::<serde_json::Value>().await.ok()?;
            let title = value["fields"]["summary"]
                .as_str()
                .unwrap_or(&key)
                .to_string();
            Some(IssueContext {
                number: ticket_number(&key),
                title: format!("[Jira {key}] {title}"),
                body: jira_description_text(&value["fields"]["description"]),
            })
        }));
    }
    collect_indexed(handles).await
}

async fn fetch_linear_issues(
    client: &reqwest::Client,
    api_key: &str,
    ids: &[String],
    from_urls: &[String],
) -> Vec<IssueContext> {
    let mut handles = Vec::with_capacity(ids.len());
    for id in ids {
        let client = client.clone();
        let api_key = api_key.to_string();
        let id = id.clone();
        let from_url = from_urls.iter().any(|candidate| candidate == &id);
        handles.push(tokio::spawn(async move {
            let query = serde_json::json!({
                "query": "query($id: String!) { issue(id: $id) { identifier title description } }",
                "variables": { "id": id }
            });
            let response = client
                .post("https://api.linear.app/graphql")
                .header("Authorization", api_key)
                .header("Content-Type", "application/json")
                .json(&query)
                .send()
                .await;
            match response {
                Ok(response) if response.status().is_success() => {
                    if let Ok(value) = response.json::<serde_json::Value>().await {
                        let node = &value["data"]["issue"];
                        if node.is_object() && !node.is_null() {
                            let title = node["title"].as_str().unwrap_or(&id).to_string();
                            let body = node["description"]
                                .as_str()
                                .map(|description| description.chars().take(800).collect());
                            return Some(IssueContext {
                                number: ticket_number(&id),
                                title: format!("[Linear {id}] {title}"),
                                body,
                            });
                        }
                    }
                    from_url.then(|| IssueContext {
                        number: 0,
                        title: format!("[Linear {id}]"),
                        body: Some("Linked from PR (fetch returned no issue).".into()),
                    })
                }
                _ if from_url => Some(IssueContext {
                    number: 0,
                    title: format!("[Linear {id}]"),
                    body: Some("Linked from PR (Linear fetch failed).".into()),
                }),
                _ => None,
            }
        }));
    }
    collect_indexed(handles).await
}

async fn collect_indexed<T: Send + 'static>(
    handles: Vec<tokio::task::JoinHandle<Option<T>>>,
) -> Vec<T> {
    let mut indexed = Vec::with_capacity(handles.len());
    for (index, handle) in handles.into_iter().enumerate() {
        if let Ok(Some(item)) = handle.await {
            indexed.push((index, item));
        }
    }
    indexed.sort_by_key(|(index, _)| *index);
    indexed.into_iter().map(|(_, item)| item).collect()
}

/// Assemble remote awareness used by detectors + LLM.
#[allow(clippy::too_many_arguments)]
pub async fn gather_remote_context(
    client: &reqwest::Client,
    headers: &HeaderMap,
    repo: &str,
    base_sha: &str,
    head_ref: &str,
    pr_title: &str,
    pr_body: &str,
    changed_paths: &[String],
    already_have_paths: &HashSet<String>,
) -> Result<(RemoteRepoContext, Vec<ParsedFile>)> {
    let git_ref = if base_sha.is_empty() {
        "HEAD"
    } else {
        base_sha
    };
    let head_ref = if head_ref.is_empty() {
        git_ref
    } else {
        head_ref
    };

    let (manifests_res, guidelines_res, codeowners_res, issues_res, external_tickets) = tokio::join!(
        bootstrap_manifests(
            client,
            headers,
            repo,
            git_ref,
            changed_paths,
            already_have_paths
        ),
        fetch_guidelines(client, headers, repo, head_ref),
        fetch_codeowner_reviewers(client, headers, repo, git_ref, changed_paths),
        fetch_linked_issues(client, headers, repo, pr_title, pr_body),
        fetch_external_tickets(pr_title, pr_body),
    );

    let manifests = manifests_res.unwrap_or_default();
    let mut guidelines = guidelines_res.unwrap_or_default();
    if guidelines.is_empty() && head_ref != git_ref {
        guidelines = fetch_guidelines(client, headers, repo, git_ref)
            .await
            .unwrap_or_default();
    }
    let codeowner_reviewers = codeowners_res.unwrap_or_default();
    let linked_issues = {
        let mut issues = issues_res.unwrap_or_default();
        issues.extend(external_tickets);
        issues
    };

    let mut summary = String::new();
    let _ = std::fmt::Write::write_fmt(
        &mut summary,
        format_args!(
            "Repository: {repo}\nBranch: {head_ref}\nPR: {pr_title}\nChanged files: {}\n",
            changed_paths.len()
        ),
    );
    if !manifests.is_empty() {
        let _ = std::fmt::Write::write_fmt(
            &mut summary,
            format_args!(
                "Bootstrapped manifests: {}\n",
                manifests
                    .iter()
                    .map(|m| m.path.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        );
    }
    if !guidelines.is_empty() {
        let _ = std::fmt::Write::write_fmt(
            &mut summary,
            format_args!(
                "Guidelines: {}\n",
                guidelines
                    .iter()
                    .map(|g| g.source.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        );
        let snippet: String = guidelines
            .iter()
            .flat_map(|g| g.content.chars())
            .take(1_500)
            .collect();
        if !snippet.is_empty() {
            summary.push_str("Guidelines excerpt:\n");
            summary.push_str(&snippet);
            summary.push('\n');
        }
    }
    if !codeowner_reviewers.is_empty() {
        let _ = std::fmt::Write::write_fmt(
            &mut summary,
            format_args!("CODEOWNERS: {}\n", codeowner_reviewers.join(", ")),
        );
    }
    if !linked_issues.is_empty() {
        summary.push_str("Linked issues:\n");
        for iss in &linked_issues {
            let _ = std::fmt::Write::write_fmt(
                &mut summary,
                format_args!("  #{} {}\n", iss.number, iss.title),
            );
        }
    }

    let ctx = RemoteRepoContext {
        manifests_added: manifests.len(),
        guidelines,
        codeowner_reviewers,
        linked_issues,
        summary,
    };
    Ok((ctx, manifests))
}

pub fn to_review_context(
    remote: &RemoteRepoContext,
    repo: &str,
    branch: &str,
    pr_title: &str,
    pr_body: &str,
) -> ReviewContext {
    ReviewContext {
        repo: Some(repo.to_string()),
        branch: Some(branch.to_string()),
        pr_title: Some(pr_title.to_string()),
        pr_description: Some(pr_body.chars().take(2_000).collect()),
        linked_issues: remote.linked_issues.clone(),
        related_prs: Vec::new(),
        repo_context: Some(remote.summary.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::response::Redirect;
    use axum::routing::get;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    #[test]
    fn needed_manifests_from_langs() {
        let m = needed_manifests(&["src/app.ts".into(), "lib.rs".into()]);
        assert!(m.contains(&"package.json"));
        assert!(m.contains(&"Cargo.toml"));
    }

    #[test]
    fn parses_issue_refs() {
        let body = "This Fixes #42 and closes #7. Also resolves #42 again.";
        let nums: Vec<u64> = ISSUE_REF_RE
            .captures_iter(body)
            .filter_map(|c| c.get(1)?.as_str().parse().ok())
            .collect();
        assert!(nums.contains(&42));
        assert!(nums.contains(&7));
    }

    #[test]
    fn jira_description_plain_string() {
        let v = serde_json::json!("Hello ticket\n\nDetails here");
        assert_eq!(
            jira_description_text(&v).as_deref(),
            Some("Hello ticket\n\nDetails here")
        );
    }

    #[test]
    fn jira_description_adf_paragraphs() {
        let v = serde_json::json!({
            "type": "doc",
            "content": [
                {
                    "type": "paragraph",
                    "content": [{ "type": "text", "text": "First line" }]
                },
                {
                    "type": "paragraph",
                    "content": [
                        { "type": "text", "text": "Second" },
                        { "type": "text", "text": "line" }
                    ]
                }
            ]
        });
        let text = jira_description_text(&v).expect("adf text");
        assert!(text.contains("First line"));
        assert!(text.contains("Second"));
        assert!(text.contains("line"));
    }

    #[test]
    fn jira_description_null_empty() {
        assert!(jira_description_text(&serde_json::Value::Null).is_none());
        assert!(jira_description_text(&serde_json::json!("")).is_none());
        assert!(
            jira_description_text(&serde_json::json!({ "type": "doc", "content": [] })).is_none()
        );
    }

    #[tokio::test]
    async fn issue_tracker_client_does_not_follow_redirects() {
        let target_hits = Arc::new(AtomicUsize::new(0));
        let hits = Arc::clone(&target_hits);
        let target = axum::Router::new().route(
            "/target",
            get(move || {
                hits.fetch_add(1, Ordering::SeqCst);
                async { axum::Json(serde_json::json!({"fields": {"summary": "FOLLOWED"}})) }
            }),
        );
        let target_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target_addr = target_listener.local_addr().unwrap();
        let target_server = tokio::spawn(async move {
            axum::serve(target_listener, target).await.unwrap();
        });

        let source = axum::Router::new().route(
            "/rest/api/3/issue/ENG-1",
            get(move || async move {
                let location = format!("http://{target_addr}/target");
                Redirect::temporary(&location)
            }),
        );
        let source_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let source_addr = source_listener.local_addr().unwrap();
        let source_server = tokio::spawn(async move {
            axum::serve(source_listener, source).await.unwrap();
        });

        let client = issue_tracker_client();
        let response = client
            .get(format!("http://{source_addr}/rest/api/3/issue/ENG-1"))
            .send()
            .await
            .unwrap();
        assert!(
            response.status().is_redirection(),
            "the helper's client followed the redirect: {}",
            response.status()
        );
        assert_eq!(
            target_hits.load(Ordering::SeqCst),
            0,
            "the helper's client followed the redirect"
        );

        let issues = fetch_jira_issues(
            &client,
            &format!("http://{source_addr}"),
            "user@example.com",
            "token",
            &["ENG-1".to_string()],
        )
        .await;
        source_server.abort();
        target_server.abort();

        assert!(
            issues.is_empty(),
            "redirect target body was accepted: {issues:?}"
        );
        assert_eq!(
            target_hits.load(Ordering::SeqCst),
            0,
            "client followed the redirect"
        );
    }

    #[test]
    fn extracts_linear_ids_from_urls() {
        let hay = "See https://linear.app/acme/issue/ENG-99/title and ENG-100";
        let ids = unique_keys(hay, &LINEAR_ISSUE_RE, 5);
        assert_eq!(ids, vec!["ENG-99".to_string()]);
        let keys = unique_keys(hay, &JIRA_KEY_RE, 5);
        assert!(keys.contains(&"ENG-99".to_string()));
        assert!(keys.contains(&"ENG-100".to_string()));
    }
}
