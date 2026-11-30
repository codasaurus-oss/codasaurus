use crate::detectors::Findings;

#[allow(clippy::too_many_arguments)]
pub(crate) async fn save_review_to_db(
    repo_id: Option<i64>,
    repo_name: &str,
    pr_number: i64,
    pr_title: &str,
    pr_author: &str,
    base_branch: &str,
    head_branch: &str,
    head_sha: &str,
    findings: &Findings,
    has_blocking: bool,
    policy_snapshot: &serde_json::Value,
    pending_check: Option<&serde_json::Value>,
    job_lease: Option<&str>,
) -> anyhow::Result<Option<i64>> {
    let (Some(pool), Some(repo_id)) = (crate::bot::CONFIG_POOL.get(), repo_id) else {
        anyhow::bail!("review persistence unavailable");
    };
    let review_id = crate::db::reviews::record_completed_review_with_check(
        pool,
        &crate::db::models::ReviewCreate {
            repo_id,
            pr_number,
            pr_title: Some(pr_title.to_string()),
            pr_author: if pr_author.is_empty() {
                None
            } else {
                Some(pr_author.to_string())
            },
            pr_base_branch: if base_branch.is_empty() {
                None
            } else {
                Some(base_branch.to_string())
            },
            pr_head_branch: if head_branch.is_empty() {
                None
            } else {
                Some(head_branch.to_string())
            },
            pr_head_sha: if head_sha.is_empty() {
                None
            } else {
                Some(head_sha.to_string())
            },
        },
        policy_snapshot,
        has_blocking,
        pending_check,
        job_lease,
        |review_id| findings_for_review(findings, review_id),
    )
    .await
    .map_err(|error| {
        tracing::error!(%error, repo = repo_name, pr = pr_number, "failed to persist review results");
        anyhow::anyhow!("review persistence failed")
    })?;
    let Some(review_id) = review_id else {
        tracing::warn!(
            repo = repo_name,
            pr = pr_number,
            "review lease lost before persistence; keeping the existing result"
        );
        return Ok(None);
    };
    let tier1 = findings
        .findings
        .iter()
        .filter(|f| matches!(f.detector.as_str(), "secrets" | "vulnerabilities" | "iac"))
        .count();
    crate::metrics::record_tier1_findings(tier1);
    let event_type = if has_blocking {
        "review.failed"
    } else {
        "review.passed"
    };
    crate::db::audit::log_review_result(pool, review_id, event_type).await;
    Ok(Some(review_id))
}

fn findings_for_review(
    findings: &Findings,
    review_id: i64,
) -> Vec<crate::db::models::FindingCreate> {
    findings
        .findings
        .iter()
        .map(|f| crate::db::models::FindingCreate {
            review_id,
            fingerprint: Some(format!("{review_id}:{}", f.fingerprint())),
            file_path: f.file.clone(),
            line_start: i32::try_from(f.line).ok().filter(|line| *line > 0),
            line_end: None,
            column_start: None,
            column_end: None,
            severity: f.severity.to_string(),
            detector: f.detector.clone(),
            rule_id: None,
            message: crate::bot::markdown::redact_secrets(&f.message),
            suggested_fix: f
                .suggestion
                .as_ref()
                .map(|s| crate::bot::markdown::redact_secrets(s)),
            code_snippet: f
                .codemod
                .as_ref()
                .map(|s| crate::bot::markdown::redact_secrets(s)),
            context: None,
            category: None,
            confidence: f.confidence.map(|c| c as i32),
            judge_rationale: f
                .judge_rationale
                .as_deref()
                .map(crate::bot::markdown::redact_secrets),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persisted_judge_rationale_uses_the_finding_redactor() {
        let fixture = "example0123456789abcdefghijklmnop";
        let mut findings = Findings {
            findings: vec![crate::detectors::Finding {
                detector: "secrets".into(),
                severity: "warning",
                file: "example.rs".into(),
                line: 1,
                column: 0,
                message: "Review finding".into(),
                suggestion: None,
                evidence: None,
                codemod: None,
                confidence: None,
                judge_rationale: Some(format!("Matched token {fixture}")),
                reachability: None,
            }],
        };

        let stored = findings_for_review(&findings, 1);
        let rationale = stored[0].judge_rationale.as_deref().unwrap();
        assert!(rationale.starts_with("Matched token "));
        assert!(rationale.contains("[redacted]"));
        assert!(!rationale.contains(fixture));
        assert_eq!(stored[0].line_start, Some(1));

        findings.findings[0].line = usize::MAX;
        let stored = findings_for_review(&findings, 1);
        assert_eq!(stored[0].line_start, None);
    }
}
