//! Extra GitHub App actions: request reviewers + Check Runs.

use crate::detectors::Finding;
use crate::retry::{is_reqwest_error_retryable, retry_async, RetryConfig};
use anyhow::{Context, Result};
use reqwest::header::HeaderMap;

use crate::bot::USER_AGENT;
/// GitHub caps check-run annotations at 50.
const MAX_ANNOTATIONS: usize = 50;

/// POST JSON with the shared retry policy and GitHub auth headers.
async fn post_json(
    client: &reqwest::Client,
    headers: &HeaderMap,
    url: &str,
    body: &serde_json::Value,
    op: &'static str,
) -> Result<reqwest::Response> {
    retry_async(
        &RetryConfig::api_default(),
        op,
        &is_reqwest_error_retryable,
        || async {
            client
                .post(url)
                .headers(headers.clone())
                .header("User-Agent", USER_AGENT)
                .header("Accept", "application/vnd.github+json")
                .json(body)
                .send()
                .await
                .map_err(Into::into)
        },
    )
    .await
}

/// Split CODEOWNERS owners into user logins vs `org/team` slugs.
pub fn split_reviewers(owners: &[String]) -> (Vec<String>, Vec<String>) {
    let mut users = Vec::new();
    let mut teams = Vec::new();
    for o in owners {
        let o = o.trim().trim_start_matches('@');
        if o.is_empty() {
            continue;
        }
        if o.contains('/') {
            // API wants the team slug only (last segment).
            let slug = o.rsplit('/').next().unwrap_or(o).to_string();
            if !teams.iter().any(|t| t == &slug) {
                teams.push(slug);
            }
        } else if !users.iter().any(|u| u == o) {
            users.push(o.to_string());
        }
    }
    (users, teams)
}

/// PATCH a pull request's title and/or body. Returns Ok(true) on success.
pub async fn patch_pull_request(
    client: &reqwest::Client,
    headers: &HeaderMap,
    repo: &str,
    pr_number: i64,
    title: Option<&str>,
    body: Option<&str>,
) -> Result<bool> {
    if title.is_none() && body.is_none() {
        return Ok(false);
    }
    let url = crate::github_api::url(&format!("/repos/{repo}/pulls/{pr_number}"));
    let mut payload = serde_json::Map::new();
    if let Some(t) = title {
        payload.insert("title".into(), serde_json::Value::String(t.to_string()));
    }
    if let Some(b) = body {
        payload.insert("body".into(), serde_json::Value::String(b.to_string()));
    }
    let resp = retry_async(
        &RetryConfig::api_default(),
        "patch_pull_request",
        &is_reqwest_error_retryable,
        || async {
            client
                .patch(&url)
                .headers(headers.clone())
                .header("User-Agent", USER_AGENT)
                .json(&serde_json::Value::Object(payload.clone()))
                .send()
                .await
                .map_err(Into::into)
        },
    )
    .await?;
    if !resp.status().is_success() {
        tracing::warn!(status = %resp.status(), repo, pr_number, "patch_pull_request failed");
        return Ok(false);
    }
    Ok(true)
}

/// Request PR reviewers (users + teams). Best-effort; ignores permission errors.
pub async fn request_pull_reviewers(
    client: &reqwest::Client,
    headers: &HeaderMap,
    repo: &str,
    pr_number: i64,
    owners: &[String],
    pr_author: &str,
) -> Result<()> {
    let (mut users, teams) = split_reviewers(owners);
    users.retain(|u| !u.eq_ignore_ascii_case(pr_author));
    users.truncate(8);
    if users.is_empty() && teams.is_empty() {
        return Ok(());
    }

    let url = crate::github_api::url(&format!(
        "/repos/{repo}/pulls/{pr_number}/requested_reviewers"
    ));
    let body = serde_json::json!({
        "reviewers": users,
        "team_reviewers": teams,
    });

    let resp = post_json(client, headers, &url, &body, "request_reviewers").await?;

    if !resp.status().is_success() {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        tracing::warn!(%status, body = %text.chars().take(200).collect::<String>(), "request_reviewers failed");
    }
    Ok(())
}

fn annotation_level(severity: &str) -> &'static str {
    match severity {
        "blocking" => "failure",
        "warning" => "warning",
        _ => "notice",
    }
}

fn finding_annotations(findings: &[Finding]) -> Vec<serde_json::Value> {
    findings
        .iter()
        .filter(|finding| finding.line > 0)
        .take(MAX_ANNOTATIONS)
        .map(|finding| {
            let message: String = crate::bot::markdown::redact_secrets(&finding.message)
                .chars()
                .take(2000)
                .collect();
            serde_json::json!({
                "path": finding.file,
                "start_line": finding.line,
                "end_line": finding.line,
                "annotation_level": annotation_level(finding.severity),
                "message": message,
                "title": finding.detector,
            })
        })
        .collect()
}

/// Serializable check output persisted before attempting GitHub publication.
#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct ReviewCheck {
    conclusion: String,
    output: serde_json::Value,
}

pub(super) fn build_review_check(
    findings: &[Finding],
    summary_extra: &str,
    gate: Option<(&crate::gates::GateResult, bool)>,
) -> ReviewCheck {
    let blocking = findings.iter().filter(|f| f.severity == "blocking").count();
    let warning = findings.iter().filter(|f| f.severity == "warning").count();
    let info = findings.iter().filter(|f| f.severity == "info").count();
    let gate_failed = gate.is_some_and(|(g, _)| !g.passed);
    let gate_block_on_fail = gate.is_some_and(|(_, b)| b);
    let conclusion = if (gate_failed && gate_block_on_fail) || blocking > 0 {
        "action_required"
    } else if warning > 0 {
        "neutral"
    } else {
        "success"
    };

    let mut summary = format!(
        "### Codasaurus check\n\n\
         **{blocking}** blocking · {warning} warning · {info} info\n\n\
         Inline review comments and walkthrough are on the PR."
    );
    if let Some((g, _)) = gate {
        let gs = check_summary_fragment(&crate::gates::gate_summary(g));
        summary.push_str("\n\n---\n\n");
        summary.push_str(&gs);
    }
    if !summary_extra.trim().is_empty() {
        // GitHub check-run summary soft limit ~64KB; keep appendix short.
        let extra = check_summary_fragment(summary_extra);
        summary.push_str("\n\n---\n\n");
        summary.push_str(&extra);
    }

    let title = if blocking > 0 {
        format!("{blocking} blocking issue(s)")
    } else if warning > 0 {
        format!("{warning} warning(s)")
    } else {
        "No blocking issues".into()
    };
    let output = serde_json::json!({
        "title": title,
        "summary": summary,
        "annotations": finding_annotations(findings),
    });

    ReviewCheck {
        conclusion: conclusion.to_owned(),
        output,
    }
}

fn check_summary_fragment(markdown: &str) -> String {
    let redacted = markdown
        .split('\n')
        .map(|line| {
            let text = line.trim_start();
            format!(
                "{}{}",
                &line[..line.len() - text.len()],
                crate::bot::markdown::redact_secrets(text)
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    redacted.chars().take(4_000).collect()
}

impl ReviewCheck {
    pub(super) async fn publish(
        self,
        client: &reqwest::Client,
        headers: &HeaderMap,
        app_id: &str,
        repo: &str,
        head_sha: &str,
    ) -> Result<()> {
        anyhow::ensure!(!head_sha.is_empty(), "missing commit for GitHub check");
        publish_check_run(
            client,
            headers,
            &crate::github_api::url(&format!("/repos/{repo}")),
            head_sha,
            app_id.parse::<i64>().ok().filter(|id| *id > 0),
            &self.conclusion,
            self.output,
        )
        .await
    }
}

async fn publish_check_run(
    client: &reqwest::Client,
    headers: &HeaderMap,
    repository_url: &str,
    head_sha: &str,
    app_id: Option<i64>,
    conclusion: &str,
    mut output: serde_json::Value,
) -> Result<()> {
    let check_runs = format!("{repository_url}/check-runs");
    let lookup = format!("{repository_url}/commits/{head_sha}/check-runs");
    let mut request = client.get(lookup).headers(headers.clone()).query(&[
        ("check_name", "Codasaurus"),
        ("filter", "latest"),
        ("per_page", "100"),
    ]);
    if let Some(id) = app_id {
        request = request.query(&[("app_id", id)]);
    }
    let existing: serde_json::Value = read_check_data(request, "list_check_runs").await?;
    let runs = existing["check_runs"]
        .as_array()
        .context("GitHub check-run response is missing check_runs")?;
    let total_count = existing["total_count"]
        .as_u64()
        .context("GitHub check-run response is missing total_count")?;
    let mut matching_run = None;
    for run in runs {
        if run["name"]
            .as_str()
            .context("GitHub check run is missing its name")?
            != "Codasaurus"
        {
            continue;
        }
        if let Some(expected_app) = app_id {
            let actual_app = run["app"]["id"]
                .as_i64()
                .context("GitHub check run is missing its app ID")?;
            if actual_app != expected_app {
                continue;
            }
        }
        matching_run = Some(run);
        break;
    }

    let mut body = serde_json::json!({
        "status": "completed",
        "conclusion": conclusion,
    });
    let request = if let Some(run) = matching_run {
        let id = run["id"]
            .as_i64()
            .filter(|id| *id > 0)
            .context("GitHub returned an invalid check run ID")?;
        let run_url = format!("{check_runs}/{id}");
        let annotations = output["annotations"]
            .as_array_mut()
            .context("check output is missing annotations")?;
        if !annotations.is_empty() {
            retain_new_check_annotations(client, headers, &run_url, annotations).await?;
        }
        if annotations.is_empty() {
            output
                .as_object_mut()
                .context("invalid check output")?
                .remove("annotations");
        }
        client.patch(run_url)
    } else {
        anyhow::ensure!(
            total_count <= runs.len() as u64,
            "GitHub check-run lookup returned incomplete results"
        );
        body["name"] = serde_json::json!("Codasaurus");
        body["head_sha"] = serde_json::json!(head_sha);
        client.post(check_runs)
    };
    body["output"] = output;

    // GitHub appends annotations and has no idempotency key for check creation.
    // Treat failed mutations as ambiguous and reconcile on the next execution.
    request
        .headers(headers.clone())
        .json(&body)
        .send()
        .await?
        .error_for_status()?;
    Ok(())
}

async fn retain_new_check_annotations(
    client: &reqwest::Client,
    headers: &HeaderMap,
    run_url: &str,
    annotations: &mut Vec<serde_json::Value>,
) -> Result<()> {
    const PAGE_SIZE: usize = 100;
    let url = format!("{run_url}/annotations");
    for page in 1..=100 {
        let request = client
            .get(&url)
            .headers(headers.clone())
            .query(&[("per_page", PAGE_SIZE), ("page", page)]);
        let existing: Vec<serde_json::Value> =
            read_check_data(request, "list_check_annotations").await?;
        annotations.retain(|candidate| {
            !existing.iter().any(|previous| {
                [
                    "path",
                    "start_line",
                    "end_line",
                    "annotation_level",
                    "message",
                    "title",
                ]
                .iter()
                .all(|field| candidate[*field] == previous[*field])
            })
        });
        if annotations.is_empty() || existing.len() < PAGE_SIZE {
            return Ok(());
        }
    }
    anyhow::bail!("GitHub check annotations exceeded the pagination limit")
}

async fn read_check_data<T: serde::de::DeserializeOwned>(
    request: reqwest::RequestBuilder,
    operation: &str,
) -> Result<T> {
    retry_async(
        &RetryConfig::api_default(),
        operation,
        &is_reqwest_error_retryable,
        || async {
            Ok(request
                .try_clone()
                .context("could not duplicate GitHub check lookup")?
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?)
        },
    )
    .await
}

/// Apply suggested labels to a PR (issues API). Creates missing labels when possible.
pub async fn apply_labels(
    client: &reqwest::Client,
    headers: &HeaderMap,
    repo: &str,
    pr_number: i64,
    labels: &[String],
) -> Result<()> {
    if labels.is_empty() {
        return Ok(());
    }
    ensure_labels_exist(client, headers, repo, labels).await;

    let url = crate::github_api::url(&format!("/repos/{repo}/issues/{pr_number}/labels"));
    let body = serde_json::json!({ "labels": labels });
    let resp = post_json(client, headers, &url, &body, "apply_labels").await?;
    if !resp.status().is_success() {
        tracing::warn!(status = %resp.status(), "apply_labels failed");
    }
    Ok(())
}

fn label_color(name: &str) -> &'static str {
    match name {
        "security" => "d73a4a",
        "ci" => "5319e7",
        "tests" => "0e8a16",
        "documentation" => "0075ca",
        "dependencies" => "0366d6",
        "infrastructure" => "fbca04",
        "needs-review" => "e4e669",
        _ => "cfd3d7",
    }
}

/// Best-effort create repo labels so apply does not 422 on missing names.
async fn ensure_labels_exist(
    client: &reqwest::Client,
    headers: &HeaderMap,
    repo: &str,
    labels: &[String],
) {
    for name in labels {
        let url = crate::github_api::url(&format!("/repos/{repo}/labels"));
        let body = serde_json::json!({
            "name": name,
            "color": label_color(name),
        });
        let _ = client
            .post(&url)
            .headers(headers.clone())
            .header("User-Agent", USER_AGENT)
            .json(&body)
            .send()
            .await;
        // 201 created, 422 already exists — both fine
    }
}

/// Suggest labels from changed paths + finding detectors.
pub fn suggest_labels(paths: &[String], detectors: &[String]) -> Vec<String> {
    let mut labels = Vec::new();
    let joined = paths.join("\n").to_lowercase();
    if paths.iter().any(|p| {
        let l = p.to_lowercase();
        l.contains("test")
            || l.ends_with("_test.rs")
            || l.contains("spec.")
            || l.contains("__tests__")
    }) {
        labels.push("tests".into());
    }
    if joined.contains("dockerfile")
        || joined.contains(".github/workflows")
        || joined.contains(".gitlab-ci")
        || joined.contains("cloudbuild")
    {
        labels.push("ci".into());
    }
    if paths.iter().any(|p| {
        let l = p.to_lowercase();
        l.ends_with(".tf")
            || l.ends_with(".tfvars")
            || l.contains("/k8s/")
            || l.contains("/helm/")
            || l.contains("compose.y")
            || l.contains("deployment.y")
    }) {
        labels.push("infrastructure".into());
    }
    if paths
        .iter()
        .any(|p| p.ends_with(".md") || p.contains("docs/") || p.eq_ignore_ascii_case("readme.md"))
    {
        labels.push("documentation".into());
    }
    if detectors
        .iter()
        .any(|d| d == "secrets" || d == "vulnerabilities" || d == "iac")
    {
        labels.push("security".into());
    }
    if detectors
        .iter()
        .any(|d| d == "hallucinated-imports" || d == "phantom-deps")
    {
        labels.push("dependencies".into());
    }
    if labels.is_empty() {
        labels.push("needs-review".into());
    }
    labels.sort();
    labels.dedup();
    labels.truncate(5);
    labels
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn check_publication_reconciles_existing_annotations_and_aborts_on_errors() {
        use axum::{extract::Request, http::StatusCode, response::IntoResponse, Json, Router};
        use serde_json::json;
        use std::sync::{Arc, Mutex};

        let mutations = Arc::new(Mutex::new(Vec::new()));
        let server_mutations = Arc::clone(&mutations);
        let annotation = |line: u64| {
            json!({
                "path": "example.rs", "start_line": line, "end_line": line,
                "annotation_level": "warning", "title": "rule", "message": "finding",
            })
        };
        let app = Router::new().fallback(move |request: Request| {
            let mutations = Arc::clone(&server_mutations);
            async move {
                let (parts, body) = request.into_parts();
                let path = parts.uri.path();
                if path.ends_with("/commits/head/check-runs") {
                    if path.starts_with("/read-error/") {
                        return StatusCode::FORBIDDEN.into_response();
                    }
                    assert!(parts.uri.query().unwrap().contains("app_id=5"));
                    if path.starts_with("/absent/") {
                        return Json(json!({"total_count": 0, "check_runs": []})).into_response();
                    }
                    if path.starts_with("/malformed/") {
                        return Json(json!({"total_count": 1, "check_runs": []})).into_response();
                    }
                    return Json(json!({
                        "total_count": 2,
                        "check_runs": [
                            {"id": 12, "name": "Codasaurus", "app": {"id": 2}},
                            {"id": 34, "name": "Codasaurus", "app": {"id": 5}}
                        ]
                    }))
                    .into_response();
                }
                if path.ends_with("/check-runs/34/annotations") {
                    let mut previous = annotation(9);
                    previous["blob_href"] = json!("provider metadata");
                    return Json(vec![previous]).into_response();
                }
                let body = axum::body::to_bytes(body, 16384).await.unwrap();
                let payload: serde_json::Value = serde_json::from_slice(&body).unwrap();
                mutations
                    .lock()
                    .unwrap()
                    .push((parts.method, path.to_owned(), payload));
                if path.starts_with("/write-error/") {
                    return StatusCode::SERVICE_UNAVAILABLE.into_response();
                }
                StatusCode::OK.into_response()
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let client = reqwest::Client::new();
        let headers = HeaderMap::new();
        let output = json!({"title": "title", "summary": "summary", "annotations": [annotation(9), annotation(13)]});
        for (scenario, should_succeed) in [
            ("read-error", false),
            ("write-error", false),
            ("malformed", false),
            ("ok", true),
            ("absent", true),
        ] {
            let result = publish_check_run(
                &client,
                &headers,
                &format!("http://{address}/{scenario}"),
                "head",
                Some(5),
                "neutral",
                output.clone(),
            )
            .await;
            assert_eq!(result.is_ok(), should_succeed, "{result:?}");
        }
        server.abort();
        let mutations = mutations.lock().unwrap();
        assert_eq!(mutations.len(), 3);
        for (method, path, payload) in &mutations[..2] {
            assert_eq!(method, reqwest::Method::PATCH);
            assert!(path.ends_with("/check-runs/34"));
            assert_eq!(payload["output"]["annotations"], json!([annotation(13)]));
        }
        let (method, path, payload) = &mutations[2];
        assert_eq!(method, reqwest::Method::POST);
        assert_eq!(path, "/absent/check-runs");
        assert_eq!(payload["head_sha"], "head");
        assert_eq!(
            payload["output"]["annotations"],
            json!([annotation(9), annotation(13)])
        );
    }

    #[test]
    fn check_annotations_redact_finding_messages_before_truncation() {
        let token = "example0123456789abcdefghijklmnop";
        let annotation = finding_annotations(&[Finding {
            detector: "secrets".into(),
            severity: "blocking",
            file: "example.rs".into(),
            line: 8,
            column: 0,
            message: format!("{} {token}", "note ".repeat(397)),
            suggestion: None,
            evidence: None,
            codemod: None,
            confidence: None,
            judge_rationale: None,
            reachability: None,
        }]);
        let message = annotation[0]["message"].as_str().unwrap();
        assert!(message.contains("[redacted]"));
        assert!(!message.contains("example0123456789"));
        assert_eq!(annotation[0]["start_line"], 8);
        assert_eq!(annotation[0]["annotation_level"], "failure");
    }

    #[test]
    fn splits_users_and_teams() {
        let (u, t) = split_reviewers(&["alice".into(), "acme/backend".into(), "@bob".into()]);
        assert!(u.contains(&"alice".into()));
        assert!(u.contains(&"bob".into()));
        assert_eq!(t, vec!["backend".to_string()]);
    }

    #[test]
    fn suggests_security_label() {
        let labels = suggest_labels(&["src/auth.rs".into()], &["secrets".into()]);
        assert!(labels.contains(&"security".into()));
    }

    #[test]
    fn suggests_iac_and_infra_labels() {
        let labels = suggest_labels(&["infra/main.tf".into()], &["iac".into()]);
        assert!(labels.contains(&"security".into()));
        assert!(labels.contains(&"infrastructure".into()));
    }
}
