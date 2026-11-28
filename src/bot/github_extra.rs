//! Extra GitHub App actions: request reviewers + Check Runs.

use crate::detectors::Finding;
use crate::retry::{is_reqwest_error_retryable, retry_async, RetryConfig};
use anyhow::Result;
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
    let url = format!("https://api.github.com/repos/{repo}/pulls/{pr_number}");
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

    let url = format!("https://api.github.com/repos/{repo}/pulls/{pr_number}/requested_reviewers");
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

/// Create a completed Check Run with annotations mirroring findings.
/// `summary_extra` is appended (e.g. dependency delta markdown); pass `""` if none.
/// `gate` carries the quality-gate result and whether a failed gate blocks.
pub async fn create_findings_check_run(
    client: &reqwest::Client,
    headers: &HeaderMap,
    repo: &str,
    head_sha: &str,
    findings: &[Finding],
    summary_extra: &str,
    gate: Option<(&crate::gates::GateResult, bool)>,
) -> Result<()> {
    if head_sha.is_empty() {
        return Ok(());
    }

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
        let gs: String = crate::gates::gate_summary(g).chars().take(4_000).collect();
        summary.push_str("\n\n---\n\n");
        summary.push_str(&gs);
    }
    if !summary_extra.trim().is_empty() {
        // GitHub check-run summary soft limit ~64KB; keep appendix short.
        let extra: String = summary_extra.chars().take(4_000).collect();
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

    // Prefer updating an existing Codasaurus check on this SHA (force re-review /
    // duplicate deliveries) instead of stacking another completed run.
    if let Some(check_run_id) = find_codasaurus_check_run_id(client, headers, repo, head_sha).await
    {
        let update_url = format!("https://api.github.com/repos/{repo}/check-runs/{check_run_id}");
        let update_body = serde_json::json!({
            "status": "completed",
            "conclusion": conclusion,
            "output": output,
        });
        let resp = retry_async(
            &RetryConfig::api_default(),
            "update_check_run",
            &is_reqwest_error_retryable,
            || async {
                client
                    .patch(&update_url)
                    .headers(headers.clone())
                    .header("User-Agent", USER_AGENT)
                    .header("Accept", "application/vnd.github+json")
                    .json(&update_body)
                    .send()
                    .await
                    .map_err(Into::into)
            },
        )
        .await?;
        if resp.status().is_success() {
            tracing::info!(check_run_id, "updated existing Codasaurus check run");
            return Ok(());
        }
        tracing::warn!(
            check_run_id,
            status = %resp.status(),
            "failed to update check run — creating a new one"
        );
    }

    let url = format!("https://api.github.com/repos/{repo}/check-runs");
    let body = serde_json::json!({
        "name": "Codasaurus",
        "head_sha": head_sha,
        "status": "completed",
        "conclusion": conclusion,
        "output": output,
    });

    post_json(client, headers, &url, &body, "create_check_run")
        .await?
        .error_for_status()?;
    Ok(())
}

async fn find_codasaurus_check_run_id(
    client: &reqwest::Client,
    headers: &HeaderMap,
    repo: &str,
    head_sha: &str,
) -> Option<i64> {
    let url =
        format!("https://api.github.com/repos/{repo}/commits/{head_sha}/check-runs?per_page=20");
    let resp = retry_async(
        &RetryConfig::api_default(),
        "list_check_runs",
        &is_reqwest_error_retryable,
        || async {
            client
                .get(&url)
                .headers(headers.clone())
                .header("User-Agent", USER_AGENT)
                .header("Accept", "application/vnd.github+json")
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
    let v: serde_json::Value = resp.json().await.ok()?;
    v["check_runs"]
        .as_array()?
        .iter()
        .find(|c| c["name"].as_str() == Some("Codasaurus"))
        .and_then(|c| c["id"].as_i64())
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

    let url = format!("https://api.github.com/repos/{repo}/issues/{pr_number}/labels");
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
        let url = format!("https://api.github.com/repos/{repo}/labels");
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
