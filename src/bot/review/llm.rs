use crate::detectors::{Finding, Findings};
use crate::state::ReviewState;
use anyhow::Result;
use std::fmt::Write;

use super::github::{post_or_update_comment, review_exists};

/// Marks the body of the LLM auto-fix suggestion review so its own idempotency
/// check never collides with the Tier-1 review already posted for the same commit.
const AUTO_FIX_MARKER: &str = "<!-- codasaurus:auto-fix -->";

/// Non-empty `(filename, patch)` pairs from a GitHub PR files response.
fn patches_from_files(files: &[&serde_json::Value]) -> Vec<(String, String)> {
    files
        .iter()
        .filter_map(|f| {
            let name = f["filename"].as_str()?.to_string();
            let patch = f["patch"].as_str().unwrap_or("").to_string();
            (!patch.is_empty()).then_some((name, patch))
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn maybe_post_auto_improve(
    client: &reqwest::Client,
    auth_header: &str,
    organization_id: &str,
    repo_name: &str,
    pr_number: i64,
    head_sha: &str,
    files: &[serde_json::Value],
    llm_cfg: &crate::llm::LlmConfig,
    review_ctx: &crate::llm::ReviewContext,
    state: &Option<ReviewState>,
    max_diff_chars: usize,
    max_issues: usize,
    mcp_servers: &[crate::mcp::McpServerSpec],
    pool: Option<&crate::db::DbPool>,
    semantic_index_enabled: bool,
) -> Result<()> {
    let llm_files = crate::llm::filter_llm_files(files);
    if llm_files.is_empty() {
        tracing::info!("skipping auto review_diff: no high-signal patches after path filter");
        return Ok(());
    }

    let mut diff = String::new();
    for f in llm_files.iter().take(40) {
        let name = f["filename"].as_str().unwrap_or("?");
        let patch = f["patch"].as_str().unwrap_or("");
        if patch.is_empty() {
            continue;
        }
        let _ = write!(diff, "--- a/{name}\n+++ b/{name}\n{patch}\n");
        if diff.len() > max_diff_chars {
            break;
        }
    }
    if diff.is_empty() {
        return Ok(());
    }

    let mut grounded_ctx = review_ctx.clone();
    let patches = patches_from_files(&llm_files);
    let paths: Vec<String> = patches.iter().map(|(p, _)| p.clone()).collect();
    let mut grounding = crate::bot::grounding::build_grounding_block(&paths, &patches);
    if semantic_index_enabled {
        if let Some(pool) = pool {
            let changed_symbols: Vec<String> = patches
                .iter()
                .flat_map(|(_, patch)| crate::bot::grounding::extract_symbols(patch).into_iter())
                .collect();
            if !changed_symbols.is_empty() {
                let semantic_block = crate::index::semantic::related_symbols(
                    pool,
                    llm_cfg,
                    organization_id,
                    repo_name,
                    &changed_symbols,
                    &paths,
                    8,
                )
                .await
                .unwrap_or_default();
                if !semantic_block.is_empty() {
                    let mut block = String::from(
                        "## Cross-repo context (semantically related, not directly imported)\n",
                    );
                    for s in &semantic_block {
                        let _ =
                            writeln!(block, "- `{}:{}` `{}`", s.file_path, s.line, s.symbol_name);
                    }
                    if grounding.is_empty() {
                        grounding = block;
                    } else {
                        grounding.push('\n');
                        grounding.push_str(&block);
                    }
                }
            }
        }
    }
    if !grounding.is_empty() {
        grounded_ctx.repo_context = Some(match grounded_ctx.repo_context.take() {
            Some(existing) if !existing.trim().is_empty() => format!("{existing}\n\n{grounding}"),
            _ => grounding,
        });
    }

    let output = crate::llm::review_diff(&diff, llm_cfg, Some(&grounded_ctx), mcp_servers).await?;
    let known_paths: Vec<String> = files
        .iter()
        .filter_map(|f| f["filename"].as_str().map(str::to_string))
        .collect();
    let file_contents = patches_from_files(&llm_files);
    let issues =
        crate::bot::provenance::reverify_llm_issues(&output.issues, &known_paths, &file_contents);
    if issues.is_empty() {
        return Ok(());
    }

    let mut text = String::from("### Codasaurus improve (auto)\n\n");
    if let Some(summary) = output.summary.as_deref().filter(|s| !s.is_empty()) {
        let _ = writeln!(text, "{summary}\n");
    }
    text.push_str("| File | Line | Severity | Conf | Suggestion | Source |\n| --- | ---: | --- | --- | --- | --- |\n");
    for issue in issues.iter().take(max_issues.max(1)) {
        let sug = issue
            .suggestion
            .as_deref()
            .unwrap_or(&issue.description)
            .replace('|', "\\|")
            .chars()
            .take(140)
            .collect::<String>();
        let _ = writeln!(
            text,
            "| `{}` | {} | `{}` | `{}` | {sug} | `llm` |",
            issue.file, issue.line, issue.severity, issue.confidence
        );
    }
    text.push_str(
        "\n<details>\n<summary>Notes</summary>\n\n\
         LLM findings were re-verified (path + confidence + evidence) before posting. \
         Low-confidence issues are dropped automatically.\n\
         Enable with repo `config_json.auto_review_diff: true` (opt-in; skipped when Tier-1 blocks).\n\n\
         </details>\n",
    );

    post_or_update_comment(
        client,
        auth_header,
        repo_name,
        pr_number,
        &text,
        state,
        "auto_improve",
    )
    .await?;

    post_auto_fix_suggestions(client, auth_header, repo_name, pr_number, head_sha, &issues).await?;

    Ok(())
}

/// Post verified LLM `replacement`s as a GitHub suggestion-fence review, reusing the
/// same rendering the Tier-1 pipeline uses for `Finding.codemod` (`inline_finding_comment`).
/// This is a second, independent review from Tier-1's — see `AUTO_FIX_MARKER` for why its
/// idempotency check can't reuse `review_exists_for_commit`.
async fn post_auto_fix_suggestions(
    client: &reqwest::Client,
    auth_header: &str,
    repo_name: &str,
    pr_number: i64,
    head_sha: &str,
    issues: &[crate::llm::LlmIssue],
) -> Result<()> {
    let comments: Vec<serde_json::Value> = issues
        .iter()
        .filter_map(|issue| {
            let repl = issue.replacement.as_ref()?;
            let finding = Finding {
                detector: format!("llm-{}", issue.category),
                severity: "info",
                file: issue.file.clone(),
                line: issue.line,
                column: 0,
                message: issue.description.clone(),
                suggestion: issue.suggestion.clone(),
                evidence: None,
                codemod: Some(repl.replacement.clone()),
                confidence: None,
                judge_rationale: None,
                reachability: None,
            };
            Some(serde_json::json!({
                "path": finding.file,
                "line": finding.line,
                "side": "RIGHT",
                "body": crate::bot::markdown::inline_finding_comment(&finding),
            }))
        })
        .collect();
    if comments.is_empty() || head_sha.is_empty() {
        return Ok(());
    }

    if review_exists(
        client,
        auth_header,
        repo_name,
        pr_number,
        head_sha,
        Some(AUTO_FIX_MARKER),
    )
    .await
    .unwrap_or(false)
    {
        return Ok(());
    }

    let review_body = serde_json::json!({
        "body": format!(
            "{AUTO_FIX_MARKER}\n### Codasaurus auto-fix\n\n{} one-click suggestion{} from re-verified LLM findings.",
            comments.len(),
            if comments.len() == 1 { "" } else { "s" }
        ),
        "event": "COMMENT",
        "comments": comments,
    });
    let review_url =
        crate::github_api::url(&format!("/repos/{repo_name}/pulls/{pr_number}/reviews"));
    let resp = client
        .post(&review_url)
        .header("Authorization", auth_header)
        .header("Accept", "application/vnd.github+json")
        .header(
            "User-Agent",
            concat!("codasaurus/", env!("CARGO_PKG_VERSION")),
        )
        .json(&review_body)
        .send()
        .await?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp
            .text()
            .await
            .unwrap_or_default()
            .chars()
            .take(400)
            .collect::<String>();
        let error = anyhow::anyhow!("GitHub API create_auto_fix_review returned {status}: {body}");
        // Ambiguous failure: the create may have landed server-side. Re-list by
        // marker and reconcile instead of re-POSTing; surface the original error
        // only when no marked review exists.
        return match review_exists(
            client,
            auth_header,
            repo_name,
            pr_number,
            head_sha,
            Some(AUTO_FIX_MARKER),
        )
        .await
        {
            Ok(true) => {
                tracing::warn!(
                    status = %status,
                    "reconciled auto-fix suggestion review posted by an earlier attempt"
                );
                Ok(())
            }
            Ok(false) => Err(error),
            Err(list_error) => Err(error.context(format!(
                "also failed to reconcile auto-fix reviews by marker: {list_error}"
            ))),
        };
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn generate_and_post_summary(
    client: &reqwest::Client,
    auth_header: &str,
    repo_name: &str,
    pr_number: i64,
    findings: &Findings,
    llm_cfg: &crate::llm::LlmConfig,
    pr_title: &str,
    pr_body: &str,
    state: &Option<ReviewState>,
    review_ctx: &crate::llm::ReviewContext,
) -> Result<()> {
    let mut findings_text = String::new();
    if let Some(ref ctx) = review_ctx.repo_context {
        let _ = writeln!(findings_text, "Repo context:\n{ctx}\n");
    }
    if !review_ctx.linked_issues.is_empty() {
        let _ = writeln!(findings_text, "Linked issues:");
        for iss in &review_ctx.linked_issues {
            let _ = writeln!(findings_text, "- #{} {}", iss.number, iss.title);
        }
        findings_text.push('\n');
    }
    // Prefer blocking findings first; cap volume for token cost.
    let mut ordered: Vec<&Finding> = findings.findings.iter().collect();
    ordered.sort_by_key(|f| match f.severity {
        "blocking" => 0,
        "warning" => 1,
        _ => 2,
    });
    for f in ordered.iter().take(40) {
        let _ = writeln!(
            findings_text,
            "- {}: {} (line {})",
            f.severity, f.message, f.line
        );
    }

    let summary = crate::llm::summarize_pr(pr_title, pr_body, &findings_text, llm_cfg).await?;

    let summary_body = format!(
        "### Codasaurus summary\n\n{summary}\n\n---\n<sub>LLM summary · Tier-1 findings remain authoritative</sub>"
    );

    post_or_update_comment(
        client,
        auth_header,
        repo_name,
        pr_number,
        &summary_body,
        state,
        "llm_summary",
    )
    .await?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{post_auto_fix_suggestions, AUTO_FIX_MARKER};
    use crate::llm::{LlmIssue, LlmReplacement};
    use std::sync::atomic::Ordering;

    fn issue() -> LlmIssue {
        LlmIssue {
            severity: "warning".into(),
            category: "correctness".into(),
            file: "src/lib.rs".into(),
            line: 3,
            description: "off-by-one".into(),
            suggestion: None,
            confidence: "high".into(),
            rationale: None,
            replacement: Some(LlmReplacement {
                original: "let n = 0;".into(),
                replacement: "let n = 1;".into(),
            }),
        }
    }

    async fn post(pr_number: i64) -> anyhow::Result<()> {
        post_auto_fix_suggestions(
            &reqwest::Client::new(),
            "Bearer test",
            "acme/repo",
            pr_number,
            "auto-fix-head",
            &[issue()],
        )
        .await
    }

    #[tokio::test]
    async fn failed_post_that_stored_the_review_is_reconciled() {
        let _guard = crate::db::TEST_POOL_LOCK.lock().await;
        let fake = crate::github_api::test_support::fake();
        fake.reset();
        // The fake records the create, then answers the POST with a 500.
        fake.fail_next_post_with_500.store(true, Ordering::SeqCst);

        post(11).await.expect("a stored review must reconcile");

        assert!(
            !fake.fail_next_post_with_500.load(Ordering::SeqCst),
            "the POST must have been the one answered with 500"
        );
        assert_eq!(fake.review_posts().len(), 1);
        assert!(fake.review_posts()[0]["body"]
            .as_str()
            .is_some_and(|body| body.contains(AUTO_FIX_MARKER)));
        fake.reset();
    }

    #[tokio::test]
    async fn failed_post_without_a_stored_review_surfaces_the_error() {
        let _guard = crate::db::TEST_POOL_LOCK.lock().await;
        let fake = crate::github_api::test_support::fake();
        fake.reset();
        fake.fail_post_without_storing.store(true, Ordering::SeqCst);

        let error = post(12)
            .await
            .expect_err("an unstored review must surface the POST failure");

        assert!(error.to_string().contains("500"), "{error}");
        assert!(fake.reviews.lock().unwrap().is_empty());
        fake.reset();
    }
}
