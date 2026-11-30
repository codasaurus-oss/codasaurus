use crate::bot::github_extra::{build_review_check, ReviewCheck};
use crate::bot::WebhookPayload;
use crate::detectors::{self, Finding, Findings};
use crate::retry::{is_reqwest_error_retryable, retry_async, RetryConfig};
use crate::state::{ReviewState, ShaClaim};
use anyhow::{Context, Result};

use super::findings::{
    collect_registry_pairs, is_critical_full_file_path, merge_vulnerability_findings,
    severity_at_least,
};
use super::github::{fetch_pr_files, github_api_headers, post_or_update_comment, GITHUB_CLIENT};
use super::llm::{generate_and_post_summary, maybe_post_auto_improve};
use super::persist::save_review_to_db;
use super::reviewers::{suggest_reviewers, MAX_REVIEWER_FILES};

/// Options for a single review invocation (webhook vs slash-command).
#[derive(Debug, Clone)]
pub struct ReviewOptions {
    /// Legacy: second describe comment (kept off — walkthrough covers open).
    pub auto_describe: bool,
    /// Run LLM `review_diff` when PR size is under budget.
    pub auto_review_diff: bool,
    /// Review draft PRs (slash `/review` and similar).
    pub force_draft: bool,
    /// Bypass completed same-SHA claim (slash `@codasaurus review`).
    pub force_rereview: bool,
    /// Queue lease the caller must still own when it persists the verdict.
    pub job_lease: Option<String>,
}

impl Default for ReviewOptions {
    fn default() -> Self {
        Self {
            auto_describe: false,
            auto_review_diff: true,
            force_draft: false,
            force_rereview: false,
            job_lease: None,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ReviewRunOutcome {
    Handled,
    Superseded,
    Deferred,
}

pub(crate) async fn review_pr_with_options(
    token: &str,
    app_id: &str,
    organization_id: &str,
    repo_name: &str,
    payload: &WebhookPayload,
    options: ReviewOptions,
) -> Result<ReviewRunOutcome> {
    let pr = match &payload.pull_request {
        Some(p) => p,
        None => return Ok(ReviewRunOutcome::Handled),
    };

    // Draft PRs: skip unless explicitly forced (slash-command path).
    let is_draft = pr["draft"].as_bool().unwrap_or(false);
    if is_draft && !options.force_draft {
        tracing::info!(repo = repo_name, "skipping draft PR");
        return Ok(ReviewRunOutcome::Handled);
    }

    let pr_number = pr["number"].as_i64().unwrap_or(0);
    let mut pr_title = pr["title"].as_str().unwrap_or("").to_string();
    let pr_body = pr["body"].as_str().unwrap_or("").to_string();
    let head_sha = super::github::pull_request_head(pr)?;

    let pool = crate::bot::CONFIG_POOL.get();
    let job_lease = options.job_lease.clone();

    // Honor dashboard active toggle (single fetch; reused for config overlay below).
    let db_repo = if let Some(pool) = pool {
        Some(
            crate::db::repos::get_organization_repo_by_full_name(pool, organization_id, repo_name)
                .await?
                .ok_or_else(|| anyhow::anyhow!("Repository is no longer connected"))?,
        )
    } else {
        None
    };
    if let Some(ref repo) = db_repo {
        if repo.github_id.is_none() || repo.github_id != pr["base"]["repo"]["id"].as_i64() {
            anyhow::bail!("GitHub repository identity does not match the connected repository");
        }
        if !repo.active {
            tracing::info!(repo = repo_name, "repo inactive, skipping review");
            return Ok(ReviewRunOutcome::Handled);
        }
    }

    let effective = super::effective_policy::EffectiveReviewPolicy::load(
        pool,
        organization_id,
        db_repo.as_ref(),
        options,
    )
    .await?;
    let policy_snapshot = effective.snapshot();
    let options = &effective.options;

    let state = pool.map(|pool| ReviewState::for_organization(pool, organization_id));

    // Claim SHA at start to close TOCTOU race between concurrent workers
    let claimed_state = if let Some(ref s) = state {
        match s
            .claim_sha(repo_name, pr_number, head_sha, options.force_rereview)
            .await
            .context("failed to claim the review SHA")?
        {
            ShaClaim::InProgress => return Ok(ReviewRunOutcome::Deferred),
            ShaClaim::Completed => {
                tracing::info!(
                    repo = repo_name,
                    pr = pr_number,
                    sha = head_sha,
                    "skipping completed SHA"
                );
                let sha_short = head_sha.get(..7).unwrap_or(head_sha);
                let notice = format!(
                    "### Codasaurus\n\n\
                     Already reviewed `{sha_short}` — skipping duplicate work.\n\n\
                     Push a new commit, or comment `@codasaurus review` to force a re-run."
                );
                let auth_header = format!("Bearer {token}");
                let client = GITHUB_CLIENT.as_ref().ok_or_else(|| {
                    anyhow::anyhow!("GitHub API client not available (failed to initialize)")
                })?;
                let _ = post_or_update_comment(
                    client,
                    &auth_header,
                    repo_name,
                    pr_number,
                    &notice,
                    &state,
                    "status",
                )
                .await;
                return Ok(ReviewRunOutcome::Handled);
            }
            ShaClaim::Acquired => Some(s),
        }
    } else {
        None
    };

    let options = effective.options;
    let repo_flags = effective.flags;
    let repo_llm_enabled = effective.llm_enabled;
    let offline_mode = effective.offline;
    let strictness = effective.strictness;
    let policy_pack = effective.pack;
    let mut config = effective.config;
    let gate = effective.gate;
    let block_on_gate_failure = effective.block_on_gate_failure;

    crate::registry::init_cache_from_config(&config);
    crate::registry::set_offline_mode(offline_mode);
    if offline_mode {
        tracing::info!(
            repo = repo_name,
            "offline_mode enabled: LLM disabled, registry cache-only"
        );
    }
    tracing::info!(strictness = %strictness.as_str(), "review strictness applied");
    let policy = crate::config::BotPolicy {
        min_severity: policy_pack.min_severity.clone(),
    };
    let runtime = crate::bot_runtime::BotRuntimeConfig::default();

    // Keep local FS guidelines off; remote guidelines applied after Contents API fetch.
    let want_guidelines = config.checks.guidelines;
    config.checks.guidelines = false;

    let client = GITHUB_CLIENT
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("GitHub API client not available (failed to initialize)"))?;
    let auth_header = format!("Bearer {token}");
    let headers = github_api_headers(&auth_header)?;

    let base_sha = pr["base"]["sha"].as_str().unwrap_or("");
    let head_ref = pr["head"]["ref"].as_str().unwrap_or("");
    let expected_repo_id = db_repo.as_ref().and_then(|repo| repo.github_id);
    let confirm_target = || {
        confirm_review_target(
            token,
            repo_name,
            pr_number,
            head_sha,
            expected_repo_id,
            claimed_state,
        )
    };

    let finish_review =
        async |review_id: i64, check: Option<ReviewCheck>| -> Result<ReviewRunOutcome> {
            let published_id = if let Some(check) = check {
                if !confirm_target().await? {
                    return Ok(ReviewRunOutcome::Superseded);
                }
                check
                    .publish(client, &headers, app_id, repo_name, head_sha)
                    .await
                    .context("GitHub check publication failed")?;
                Some(review_id)
            } else {
                None
            };
            state
                .as_ref()
                .context("review claim is unavailable")?
                .complete_sha(repo_name, pr_number, head_sha, published_id)
                .await?;
            Ok(ReviewRunOutcome::Handled)
        };

    let repo_id = db_repo.as_ref().map(|repo| repo.id);
    if let (Some(pool), Some(repo_id)) = (pool, repo_id) {
        if let Some((review_id, payload)) = crate::db::reviews::pending_github_check(
            pool,
            organization_id,
            repo_id,
            pr_number,
            head_sha,
        )
        .await?
        {
            let check = serde_json::from_value(payload).context("invalid saved GitHub check")?;
            return finish_review(review_id, Some(check)).await;
        }
    }

    let files = fetch_pr_files(client, repo_name, pr_number, &auth_header)
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "failed to fetch PR files");
            e
        })?;
    let exclude = config.checks.exclude_patterns.clone();
    let exclude_prepared = crate::detectors::prepare_exclude_patterns(&exclude);
    let files: Vec<serde_json::Value> = files
        .into_iter()
        .filter(|f| {
            let name = f["filename"].as_str().unwrap_or("");
            !crate::detectors::is_excluded_prepared(name, &exclude_prepared)
        })
        .collect();
    if files.is_empty() {
        if !confirm_target().await? {
            return Ok(ReviewRunOutcome::Superseded);
        }
        tracing::info!(
            repo = repo_name,
            pr = pr_number,
            "no reviewable files in PR"
        );
        complete_sha_claim(&state, repo_name, pr_number, head_sha).await?;
        return Ok(ReviewRunOutcome::Handled);
    }

    if let Some(pool) = pool {
        if let Err(e) = crate::baseline::clear_pr_diff_lines(pool, repo_name, pr_number).await {
            tracing::warn!(error = %e, "clear pr_diff_lines failed");
        }
        let changed_lines: Vec<(&str, std::collections::HashSet<usize>)> = files
            .iter()
            .filter_map(|file| {
                let path = file["filename"].as_str()?;
                let patch = file["patch"].as_str().unwrap_or("");
                let changed = crate::baseline::parse_patch_changed_lines(patch);
                (!changed.is_empty()).then_some((path, changed))
            })
            .collect();
        let batch: Vec<(&str, &std::collections::HashSet<usize>)> = changed_lines
            .iter()
            .map(|(path, lines)| (*path, lines))
            .collect();
        if let Err(e) = crate::baseline::save_pr_diff_lines_batch(
            pool,
            organization_id,
            repo_name,
            pr_number,
            &batch,
        )
        .await
        {
            tracing::warn!(error = %e, "save pr_diff_lines failed");
        }
    }

    let changed_paths: Vec<String> = files
        .iter()
        .filter_map(|f| f["filename"].as_str().map(String::from))
        .collect();
    let low_signal_only = crate::llm::all_paths_low_signal(&changed_paths);
    if low_signal_only {
        tracing::info!(
            repo = repo_name,
            pr = pr_number,
            "low-signal PR (lockfile/vendor/generated): skipping Contents fan-out, prefetch, and LLM"
        );
    }

    let mut parsed_files_collected: Vec<crate::parser::ParsedFile> = Vec::new();
    let mut already_have = std::collections::HashSet::new();
    for file in &files {
        let filename = file["filename"].as_str().unwrap_or("unknown");
        already_have.insert(filename.to_string());
        let patch = file["patch"].as_str().unwrap_or("");
        if !patch.is_empty() && patch.len() < 100_000 {
            let parsed = match crate::parser::parse_unified_diff(filename, patch) {
                Ok(p) => Some(p),
                Err(e) => {
                    tracing::warn!(file = %filename, error = %e, "failed to parse file");
                    None
                }
            };
            if let Some(p) = parsed {
                parsed_files_collected.push(p);
            }
        }
    }

    // Full-file fetch for critical paths (auth/crypto/IaC/Docker) when under size budget.
    // Overlap with commits fetch — commits do not depend on critical file contents.
    let critical_paths: Vec<String> = if !low_signal_only {
        let rich_paths: std::collections::HashSet<&str> = parsed_files_collected
            .iter()
            .filter(|p| p.raw_content.len() > 400)
            .map(|p| p.path.as_str())
            .collect();
        changed_paths
            .iter()
            .filter(|path| is_critical_full_file_path(path))
            .filter(|path| !rich_paths.contains(path.as_str()))
            .cloned()
            .collect()
    } else {
        Vec::new()
    };

    let pr_author = pr["user"]["login"].as_str().unwrap_or("");
    let commits_url =
        crate::github_api::url(&format!("/repos/{repo_name}/pulls/{pr_number}/commits"));
    let (fetched_critical, commit_messages) = tokio::join!(
        async {
            if critical_paths.is_empty() {
                Vec::new()
            } else {
                crate::bot::github_files::fetch_repo_files_parallel(
                    client,
                    &headers,
                    repo_name,
                    &critical_paths,
                    head_sha,
                    5,
                )
                .await
            }
        },
        async {
            match retry_async(
                &RetryConfig::api_default(),
                "fetch_pr_commits",
                &is_reqwest_error_retryable,
                || async {
                    client
                        .get(&commits_url)
                        .headers(headers.clone())
                        .send()
                        .await
                        .and_then(|response| response.error_for_status())
                        .map_err(Into::into)
                },
            )
            .await
            {
                Ok(r) => match r.json::<Vec<serde_json::Value>>().await {
                    Ok(commits) => commits
                        .iter()
                        .filter_map(|c| c["commit"]["message"].as_str().map(String::from))
                        .collect(),
                    Err(_) => vec![],
                },
                Err(error) => {
                    tracing::warn!(error = %error, "failed to fetch PR commits; continuing without commit context");
                    vec![]
                }
            }
        },
    );
    for (path, content) in fetched_critical {
        if let Ok(parsed) = crate::parser::parse_file(&path, &content) {
            parsed_files_collected.retain(|p| p.path != path);
            parsed_files_collected.push(parsed);
        }
    }

    // Capture head-side manifest text before base-branch bootstrap overwrites.
    let mut head_manifests: std::collections::HashMap<String, String> =
        std::collections::HashMap::new();
    for p in &parsed_files_collected {
        if crate::bot::dep_delta::is_manifest_path(&p.path) && !p.raw_content.is_empty() {
            head_manifests.insert(p.path.clone(), p.raw_content.clone());
        }
    }
    if !low_signal_only {
        // Always fetch the full head file: a parsed manifest from the diff is a
        // patch slice, so detectors would miss dependencies added outside the
        // hunk and report them as phantom imports.
        let manifest_paths: Vec<String> = changed_paths
            .iter()
            .filter(|p| crate::bot::dep_delta::is_manifest_path(p))
            .cloned()
            .collect();
        for (path, content) in crate::bot::github_files::fetch_repo_files_parallel(
            client,
            &headers,
            repo_name,
            &manifest_paths,
            head_sha,
            5,
        )
        .await
        {
            head_manifests.insert(path, content);
        }
    }

    // Repo awareness: manifests, CONTRIBUTING/AGENTS, CODEOWNERS, linked issues.
    let (remote_ctx, bootstrapped) = if low_signal_only {
        (Default::default(), Vec::new())
    } else {
        crate::bot::repo_context::gather_remote_context(
            client,
            &headers,
            repo_name,
            base_sha,
            head_ref,
            &pr_title,
            &pr_body,
            &changed_paths,
            &already_have,
        )
        .await
        .unwrap_or_default()
    };

    let mut dep_deltas: Vec<crate::bot::dep_delta::DepDelta> = Vec::new();
    for base in &bootstrapped {
        if let Some(new_content) = head_manifests.get(&base.path) {
            if let Some(d) =
                crate::bot::dep_delta::diff_manifest(&base.path, &base.raw_content, new_content)
            {
                dep_deltas.push(d);
            }
        }
    }
    // Changed manifests skipped by bootstrap (already in the PR) still need a real base fetch.
    let bootstrapped_paths: std::collections::HashSet<&str> =
        bootstrapped.iter().map(|b| b.path.as_str()).collect();
    let changed_set: std::collections::HashSet<&str> =
        changed_paths.iter().map(String::as_str).collect();
    let base_fetch_paths: Vec<String> = head_manifests
        .keys()
        .filter(|path| !bootstrapped_paths.contains(path.as_str()))
        .filter(|path| changed_set.contains(path.as_str()))
        .cloned()
        .collect();
    let base_contents = crate::bot::github_files::fetch_repo_files_parallel(
        client,
        &headers,
        repo_name,
        &base_fetch_paths,
        base_sha,
        5,
    )
    .await;
    for (path, old_content) in base_contents {
        if let Some(new_content) = head_manifests.get(&path) {
            if let Some(d) = crate::bot::dep_delta::diff_manifest(&path, &old_content, new_content)
            {
                dep_deltas.push(d);
            }
        }
    }
    for file in &files {
        let path = file["filename"].as_str().unwrap_or("");
        if !crate::bot::dep_delta::is_manifest_path(path) {
            continue;
        }
        if dep_deltas.iter().any(|d| d.path == path) {
            continue;
        }
        let patch = file["patch"].as_str().unwrap_or("");
        if let Some(d) = crate::bot::dep_delta::delta_from_patch(path, patch) {
            dep_deltas.push(d);
        }
    }

    // Prefer full base-branch manifests over incomplete patch slices.
    for m in bootstrapped {
        parsed_files_collected.retain(|p| p.path != m.path);
        parsed_files_collected.push(m);
    }
    // Re-inject full head manifests so detectors see complete files, not hunk-only slices.
    for (path, content) in &head_manifests {
        if content.is_empty() {
            continue;
        }
        if let Ok(parsed) = crate::parser::parse_file(path, content) {
            parsed_files_collected.retain(|p| &p.path != path);
            parsed_files_collected.push(parsed);
        }
    }
    if remote_ctx.manifests_added > 0 {
        tracing::info!(
            n = remote_ctx.manifests_added,
            "bootstrapped dependency manifests from base branch"
        );
    }

    // Warm registry/OSV caches concurrently before sync detectors run.
    let prefetch_pairs = collect_registry_pairs(&parsed_files_collected);
    if !prefetch_pairs.is_empty() && !offline_mode && !low_signal_only {
        crate::registry::prefetch_packages(&prefetch_pairs).await;
    }

    // Detectors stay sync but registry hits are now mostly cache; still isolate on a worker.
    // Move parsed files into the closure (no clone) and move them back for later use.
    let mut findings = if parsed_files_collected.is_empty() {
        Findings::new()
    } else {
        let cfg = config.clone();
        let parsed = std::mem::take(&mut parsed_files_collected);
        let (out, parsed_back) = tokio::task::spawn_blocking(move || {
            let out = detectors::scan(&parsed, &cfg);
            (out, parsed)
        })
        .await
        .map_err(|e| anyhow::anyhow!("detector task join error: {e}"))?;
        parsed_files_collected = parsed_back;
        out
    };

    let learning = pool
        .map(|pool| crate::learning::store::LearningStore::for_organization(pool, organization_id));
    if let Some(store) = &learning {
        match store
            .filter_findings_async(&findings.findings, Some(repo_name))
            .await
        {
            Ok(filtered) => findings.findings = filtered,
            Err(error) => tracing::warn!(%error, "could not apply learned rules"),
        }
    }

    // Version-aware CVE checking is asynchronous because it queries OSV.
    if config.checks.dependency_vulns && !offline_mode {
        let dep_vuln_findings = detectors::dependency_vulns::detect(&parsed_files_collected)
            .await
            .context("dependency vulnerability scan incomplete")?;
        findings.findings.extend(dep_vuln_findings);
    }

    if want_guidelines && !remote_ctx.guidelines.is_empty() {
        // Probe required files from guidelines (budgeted Contents GETs).
        let mut required: Vec<String> = Vec::new();
        for gf in &remote_ctx.guidelines {
            for rule in &gf.rules {
                if let crate::context::rules::ExtractedRule::FileRequired { path } = rule {
                    let p = path.trim().trim_start_matches('/').to_string();
                    if !p.is_empty() && !required.iter().any(|x| x == &p) {
                        required.push(p);
                    }
                }
            }
        }
        required.truncate(5);
        let mut present_paths = changed_paths.clone();
        let git_ref = if head_ref.is_empty() {
            if base_sha.is_empty() {
                "HEAD"
            } else {
                base_sha
            }
        } else {
            head_ref
        };
        for (path, _) in crate::bot::github_files::fetch_repo_files_parallel(
            client, &headers, repo_name, &required, git_ref, 5,
        )
        .await
        {
            present_paths.push(path);
        }

        let g = detectors::guidelines::detect_remote(
            &remote_ctx.guidelines,
            head_ref,
            &commit_messages,
            &present_paths,
            &pr_title,
        );
        findings.findings.extend(g);
    }

    // Mine feedback, related PRs, and reviewer suggestions concurrently (independent I/O).
    let (mine_result, related_prs, mut reviewers) = tokio::join!(
        async {
            if let Some(store) = &learning {
                crate::learning::mine::mine_pr_comment_feedback(
                    client, &headers, repo_name, pr_number, store,
                )
                .await
            } else {
                Ok(0usize)
            }
        },
        crate::bot::related_prs::find_related_prs(
            client,
            &headers,
            repo_name,
            &changed_paths,
            pr_number,
        ),
        suggest_reviewers(
            client,
            &auth_header,
            repo_name,
            &files,
            pr_author,
            runtime.max_reviewer_files.min(MAX_REVIEWER_FILES),
        ),
    );
    match mine_result {
        Ok(n) if n > 0 => tracing::info!(learned = n, "mined PR feedback into rules"),
        Ok(_) => {}
        Err(e) => tracing::debug!(error = %e, "feedback mining skipped"),
    }
    let related_prs = related_prs.unwrap_or_default();
    if !related_prs.is_empty() {
        tracing::info!(n = related_prs.len(), "found related PRs");
    }

    // Collect all detector output before floors/budgets so every finding is treated equally.
    let slop_findings = crate::detectors::slop::detect_slop(
        &parsed_files_collected,
        &pr_title,
        &pr_body,
        &commit_messages,
    );
    findings.findings.extend(slop_findings);

    // Forbidden-path hits must see pre-budget volume (count caps are meaningful only then).
    findings
        .findings
        .extend(crate::bot::policy::forbidden_path_findings(
            &changed_paths,
            &policy_pack.forbidden_paths,
        ));

    findings
        .findings
        .retain(|f| severity_at_least(f.severity, &policy.min_severity));

    crate::bot::policy::enforce_pr_metadata(
        &mut findings.findings,
        &config.pre_merge,
        &pr_title,
        &pr_body,
    );
    crate::bot::policy::enforce_count_caps(&mut findings.findings, &policy_pack);

    let agent_signal =
        crate::bot::agent_mode::detect_agent_pr(&pr_title, &pr_body, &commit_messages, pr_author);
    let mut budget = crate::bot::SignalBudget::default();
    budget = strictness.signal_budget(budget);
    if agent_signal.is_agent {
        budget = crate::bot::agent_mode::agent_signal_budget(budget);
        tracing::info!(
            reasons = ?agent_signal.reasons,
            "agent-authored PR: Tier-1 prioritized budget"
        );
    }

    // Surface highest-signal findings only; policy detector ranks near secrets.
    crate::bot::apply_signal_budget(&mut findings.findings, &budget);

    if let Some(pool) = pool {
        match crate::baseline::filter_new_code_findings(
            pool,
            repo_name,
            pr_number,
            &findings.findings,
        )
        .await
        {
            Ok(filtered) => findings.findings = filtered,
            Err(e) => tracing::warn!(error = %e, "baseline filter failed; keeping all findings"),
        }
    }

    crate::confidence::apply_base(&mut findings.findings);

    if repo_llm_enabled {
        if let Some(llm_cfg) = crate::llm::LlmConfig::from_db_or_env(pool).await {
            match crate::llm::judge_findings(&llm_cfg, &findings.findings).await {
                Ok(verdicts) => {
                    for v in verdicts {
                        if let Some(f) = findings.findings.get_mut(v.index) {
                            f.confidence = Some(v.confidence);
                            f.judge_rationale = Some(v.rationale);
                        }
                    }
                }
                Err(e) => tracing::warn!(error = %e, "LLM judge failed; keeping base confidence"),
            }
        }
    }

    if config.confidence.drop_ungrounded {
        crate::confidence::retain_grounded(&mut findings.findings);
    }

    let gate_result = crate::gates::evaluate_gate(&gate, &findings.findings);
    let gate_blocks_review = block_on_gate_failure && !gate_result.passed;
    tracing::info!(
        repo = repo_name,
        pr = pr_number,
        gate_passed = gate_result.passed,
        gate = %gate.name,
        "quality gate evaluated"
    );

    let blast_report =
        crate::bot::blast::estimate_blast_radius(&parsed_files_collected, &changed_paths);
    let blast_md = crate::bot::blast::blast_markdown(&blast_report);
    let index_callers_md = if let Some(pool) = crate::bot::CONFIG_POOL.get() {
        crate::index::callers_markdown(pool, organization_id, repo_name, &changed_paths).await
    } else {
        String::new()
    };
    let blast_md = if index_callers_md.is_empty() {
        blast_md
    } else {
        format!("{blast_md}\n{index_callers_md}")
    };
    let vuln_pkgs: Vec<String> = findings
        .findings
        .iter()
        .filter(|f| f.detector == "vulnerabilities")
        .filter_map(|f| {
            f.suggestion
                .as_ref()
                .and_then(|s| s.split('`').nth(1).map(str::to_string))
                .or_else(|| f.message.split('`').nth(1).map(str::to_string))
        })
        .collect();
    let dep_delta_md = crate::bot::dep_delta::dep_delta_markdown(&dep_deltas, &vuln_pkgs);
    let agent_badge_owned = crate::bot::agent_mode::agent_badge(&agent_signal);

    // CODEOWNERS first, then history-based (deduped).
    for owner in remote_ctx.codeowner_reviewers.iter().rev() {
        if owner != pr_author && !reviewers.iter().any(|r| r == owner) {
            reviewers.insert(0, owner.clone());
        }
    }
    reviewers.truncate(8);

    // Request CODEOWNERS / suggested reviewers via GitHub API (not just suggest in markdown).
    if policy_pack.request_reviewers && !reviewers.is_empty() {
        if let Err(e) = crate::bot::github_extra::request_pull_reviewers(
            client, &headers, repo_name, pr_number, &reviewers, pr_author,
        )
        .await
        {
            tracing::warn!(error = %e, "request_reviewers failed");
        }
    }

    let mut review_ctx = crate::bot::repo_context::to_review_context(
        &remote_ctx,
        repo_name,
        head_ref,
        &pr_title,
        &pr_body,
    );
    review_ctx.related_prs = related_prs.clone();
    let mut prior_findings = Vec::new();
    if let (Some(pool), Some(store)) = (pool, &learning) {
        let (instructions, prior, dismissed) = tokio::join!(
            crate::db::config::get_config(pool, "custom_instructions"),
            load_prior_findings(
                pool,
                organization_id,
                db_repo.as_ref().map(|repo| repo.id),
                pr_number,
            ),
            store.recent_maintainer_dismissals(Some(repo_name), 25),
        );
        prior_findings = prior;
        if let Some(instructions) = instructions.ok().flatten().filter(|v| !v.trim().is_empty()) {
            let existing = review_ctx.repo_context.take().unwrap_or_default();
            review_ctx.repo_context = Some(format!(
                "Org custom instructions:\n{instructions}\n\n{existing}"
            ));
        }
        if let Some(memory) = prior_review_memory(&prior_findings, &dismissed.unwrap_or_default()) {
            let existing = review_ctx.repo_context.take().unwrap_or_default();
            review_ctx.repo_context = Some(format!("{memory}\n\n{existing}"));
        }
        let tone = strictness.llm_tone_hint();
        let existing = review_ctx.repo_context.take().unwrap_or_default();
        review_ctx.repo_context = Some(format!("{tone}\n\n{existing}"));
    } else {
        let tone = strictness.llm_tone_hint();
        let existing = review_ctx.repo_context.take().unwrap_or_default();
        review_ctx.repo_context = Some(format!("{tone}\n\n{existing}"));
    }
    let issue_assessment = crate::bot::issue_assessment::assess_linked_issues(
        &pr_title,
        &changed_paths,
        &review_ctx.linked_issues,
    );
    let issue_assessment_md = crate::bot::issue_assessment::assessment_markdown(&issue_assessment);

    // Inline comments Codasaurus already posted on this PR, so a finding that is
    // still open after a push doesn't get a second identical comment.
    let already_commented =
        super::github::posted_inline_fingerprints(client, &headers, repo_name, pr_number).await;

    let mut review_comments: Vec<serde_json::Value> = Vec::new();
    let mut has_blocking = false;
    let mut seen_detectors: std::collections::HashSet<(String, String)> =
        std::collections::HashSet::new();

    // Merge vulnerability findings on the same (file, line) to avoid spam.
    // One package with 9 CVEs → one inline comment, not nine.
    let display_findings = merge_vulnerability_findings(&findings.findings);

    let mut prioritized: Vec<&Finding> = display_findings.iter().collect();
    prioritized.sort_by_key(|f| match f.severity {
        "blocking" => 0,
        "warning" => 1,
        _ => 2,
    });

    for f in &prioritized {
        if f.severity == "blocking" {
            has_blocking = true;
        }
        if f.line == 0 {
            continue;
        }
        if crate::detectors::is_golden_fixture_path(&f.file) {
            continue;
        }
        if review_comments.len() >= runtime.max_inline_comments {
            break;
        }

        // Dedup: only 1 inline comment per (file, detector) pair.
        let key = (f.file.clone(), f.detector.clone());
        if !seen_detectors.insert(key) {
            continue;
        }

        if already_commented.contains(&crate::bot::markdown::short_fp(f)) {
            continue;
        }

        let comment_body = crate::bot::markdown::inline_finding_comment(f);
        let comment = serde_json::json!({
            "path": f.file,
            "line": f.line,
            "side": "RIGHT",
            "body": comment_body,
        });
        review_comments.push(comment);
    }

    let progress = finding_progress(&prior_findings, &findings);
    let advisory_draft = crate::bot::concern::is_advisory_draft(&findings.findings, has_blocking);

    if !confirm_target().await? {
        return Ok(ReviewRunOutcome::Superseded);
    }

    let title_fix_note = maybe_fix_pr_title(
        client,
        &headers,
        repo_name,
        pr_number,
        &mut pr_title,
        &commit_messages,
        &changed_paths,
        &remote_ctx.guidelines,
        repo_flags.pr_title_fix,
    )
    .await;

    // Clean PR: overview only; optional APPROVE (merge still needs a human maintainer).
    if findings.is_empty() {
        let sequence = maybe_sequence_diagram(
            repo_llm_enabled && !low_signal_only,
            pool,
            &pr_title,
            &files,
            &changed_paths,
        )
        .await;
        post_split_review_comments(
            client,
            &auth_header,
            repo_name,
            pr_number,
            &state,
            &findings,
            false,
            &pr_title,
            &files,
            &reviewers,
            &config,
            &runtime,
            agent_badge_owned.as_deref(),
            &related_prs,
            &issue_assessment_md,
            &blast_md,
            &dep_delta_md,
            sequence.as_deref(),
            progress.as_ref(),
            false,
            title_fix_note.as_ref(),
        )
        .await?;
        if repo_flags.auto_approve && !gate_blocks_review {
            let sha_short = head_sha.get(..7).unwrap_or(head_sha);
            let review_body = serde_json::json!({
                "commit_id": head_sha,
                "body": format!(
                    "### Codasaurus\n\nCommit `{sha_short}` looks clear on Tier-1 checks. \
                     A maintainer still needs to merge."
                ),
                "event": "APPROVE",
            });
            if let Err(e) = publish_pr_review(
                client,
                &auth_header,
                repo_name,
                pr_number,
                head_sha,
                "approve",
                &review_body,
            )
            .await
            {
                tracing::warn!(error = %e, "auto APPROVE failed");
            }
        }
        let check = policy_pack.create_check_run.then(|| {
            build_review_check(
                &findings.findings,
                &dep_delta_md,
                Some((&gate_result, block_on_gate_failure)),
            )
        });
        let Some(review_id) = persist_review(
            repo_id,
            repo_name,
            pr_number,
            &pr_title,
            pr,
            head_sha,
            &findings,
            gate_blocks_review,
            &policy_snapshot,
            check.as_ref(),
            job_lease.as_deref(),
        )
        .await?
        else {
            tracing::warn!(
                repo = repo_name,
                pr = pr_number,
                "review lease lost before persistence; leaving the current result in place"
            );
            return Ok(ReviewRunOutcome::Superseded);
        };
        let publication = finish_review(review_id, check).await;
        if matches!(publication, Ok(ReviewRunOutcome::Superseded)) {
            return publication;
        }
        if repo_flags.auto_labels {
            let paths: Vec<String> = files
                .iter()
                .filter_map(|f| f["filename"].as_str().map(str::to_string))
                .collect();
            let labels = crate::bot::github_extra::suggest_labels(&paths, &[]);
            if let Err(e) = crate::bot::github_extra::apply_labels(
                client, &headers, repo_name, pr_number, &labels,
            )
            .await
            {
                tracing::warn!(error = %e, "auto-apply labels failed");
            }
        }
        return publication;
    }

    let sequence = maybe_sequence_diagram(
        repo_llm_enabled && !low_signal_only,
        pool,
        &pr_title,
        &files,
        &changed_paths,
    )
    .await;
    post_split_review_comments(
        client,
        &auth_header,
        repo_name,
        pr_number,
        &state,
        &findings,
        has_blocking,
        &pr_title,
        &files,
        &reviewers,
        &config,
        &runtime,
        agent_badge_owned.as_deref(),
        &related_prs,
        &issue_assessment_md,
        &blast_md,
        &dep_delta_md,
        sequence.as_deref(),
        progress.as_ref(),
        advisory_draft,
        title_fix_note.as_ref(),
    )
    .await?;

    // Inline findings / merge-blocking still need a Pull Request Review; keep
    // that body short so we do not spam a second full walkthrough per commit.
    // Skip the review entirely when there is nothing to attach and no block.
    // REQUEST_CHANGES only when Tier-1 blocking; LLM/soft findings stay COMMENT.
    if !review_comments.is_empty() || has_blocking {
        let sha_short = head_sha.get(..7).unwrap_or(head_sha);
        let review_event = crate::bot::concern::review_event(has_blocking, false, false);
        let summary = if has_blocking {
            format!(
                "Commit `{sha_short}`: please fix the items in the **Findings** list, \
                 then check the {} inline comment{}.",
                review_comments.len(),
                if review_comments.len() == 1 { "" } else { "s" }
            )
        } else if advisory_draft {
            format!(
                "Commit `{sha_short}`: advisory notes only (soft findings). \
                 Codasaurus is not requesting changes — {} inline comment{}.",
                review_comments.len(),
                if review_comments.len() == 1 { "" } else { "s" }
            )
        } else {
            format!(
                "Commit `{sha_short}`: a few optional notes on the Files tab \
                 ({} inline). Overview has the checklist.",
                review_comments.len()
            )
        };
        let review_body = serde_json::json!({
            "commit_id": head_sha,
            "body": format!("### Codasaurus\n\n{summary}"),
            "event": review_event,
            "comments": review_comments,
        });

        // Walkthrough already updated above; do not claim SHA so a retry can
        // re-post inline comments / REQUEST_CHANGES after transient GitHub errors.
        // The marker-based pre-check and post-failure reconciliation live in
        // `publish_pr_review`: an ambiguous failure must never post twice.
        publish_pr_review(
            client,
            &auth_header,
            repo_name,
            pr_number,
            head_sha,
            "findings",
            &review_body,
        )
        .await?;
    }

    let mut premerge_md = String::new();
    let mut premerge_blockers: Vec<String> = Vec::new();
    if repo_llm_enabled && !offline_mode && !config.pre_merge.checks.is_empty() {
        let diff = super::github::unified_diff_from_files(&files, 20, 20_000);
        let results = crate::bot::premerge::run_pre_merge_checks(
            pool,
            organization_id,
            repo_name,
            pr_number,
            &diff,
            &changed_paths,
            &config.pre_merge.checks,
            offline_mode,
        )
        .await;
        for r in &results {
            if r.status == "failed" && r.mode == "error" {
                premerge_blockers.push(format!("pre-merge check \"{}\" failed", r.name));
            }
        }
        premerge_md = crate::bot::premerge::premerge_markdown(&results);
        if !premerge_md.is_empty() {
            let _ = post_or_update_comment(
                client,
                &auth_header,
                repo_name,
                pr_number,
                &premerge_md,
                &state,
                "premerge",
            )
            .await;
        }
    }

    let readiness_md = if config.readiness.enabled {
        let mut report = crate::bot::readiness::evaluate(
            client,
            &headers,
            repo_name,
            pr_number,
            head_sha,
            pr,
            &findings.findings,
            gate_result.passed,
            &config.readiness,
        )
        .await;
        if !premerge_blockers.is_empty() {
            for b in &premerge_blockers {
                report.blockers.push(b.clone());
            }
            report.score = 0;
        }
        let md = report.markdown();
        let _ = post_or_update_comment(
            client,
            &auth_header,
            repo_name,
            pr_number,
            &format!("### Codasaurus readiness\n\n{md}"),
            &state,
            "readiness",
        )
        .await;
        md
    } else {
        String::new()
    };
    let summary_extra = match (readiness_md.is_empty(), premerge_md.is_empty()) {
        (true, true) => dep_delta_md.clone(),
        (true, false) => format!("{dep_delta_md}\n\n{premerge_md}"),
        (false, _) => format!("{dep_delta_md}\n\n{readiness_md}\n\n{premerge_md}"),
    };
    let effective_gate = crate::gates::GateResult {
        passed: gate_result.passed && premerge_blockers.is_empty(),
        failed_conditions: gate_result.failed_conditions.clone(),
    };
    let check_run_gate = Some((&effective_gate, block_on_gate_failure));

    let check = policy_pack
        .create_check_run
        .then(|| build_review_check(&findings.findings, &summary_extra, check_run_gate));
    let Some(review_id) = persist_review(
        repo_id,
        repo_name,
        pr_number,
        &pr_title,
        pr,
        head_sha,
        &findings,
        has_blocking || gate_blocks_review,
        &policy_snapshot,
        check.as_ref(),
        job_lease.as_deref(),
    )
    .await?
    else {
        tracing::warn!(
            repo = repo_name,
            pr = pr_number,
            "review lease lost before persistence; leaving the current result in place"
        );
        return Ok(ReviewRunOutcome::Superseded);
    };
    let publication = finish_review(review_id, check).await;
    if matches!(publication, Ok(ReviewRunOutcome::Superseded)) {
        return publication;
    }

    // Soft-apply suggested labels from paths + detectors (best-effort).
    if repo_flags.auto_labels {
        let paths: Vec<String> = files
            .iter()
            .filter_map(|f| f["filename"].as_str().map(str::to_string))
            .collect();
        let detectors: Vec<String> = findings
            .findings
            .iter()
            .map(|f| f.detector.clone())
            .collect();
        let labels = crate::bot::github_extra::suggest_labels(&paths, &detectors);
        if let Err(e) =
            crate::bot::github_extra::apply_labels(client, &headers, repo_name, pr_number, &labels)
                .await
        {
            tracing::warn!(error = %e, "auto-apply labels failed");
        }
    }

    if repo_llm_enabled && !low_signal_only {
        if let Some(llm_cfg) = crate::llm::LlmConfig::from_db_or_env(pool).await {
            if let Err(e) = generate_and_post_summary(
                client,
                &auth_header,
                repo_name,
                pr_number,
                &findings,
                &llm_cfg,
                &pr_title,
                &pr_body,
                &state,
                &review_ctx,
            )
            .await
            {
                tracing::warn!(error = %e, "failed to generate LLM summary");
            }

            // Phase 1: optional review_diff when PR is under size budget + cost gates.
            if crate::llm::should_run_auto_improve(
                has_blocking,
                &changed_paths,
                options.auto_review_diff,
                files.len(),
                runtime.auto_improve_max_files,
            ) {
                // Per-repo policy choke point: configured MCP servers are
                // available by default, while an explicit false disables them.
                let mcp_servers = if config.checks.mcp_tools {
                    match pool {
                        Some(pool) => crate::mcp::list_enabled_servers(pool).await,
                        None => Vec::new(),
                    }
                } else {
                    Vec::new()
                };

                if let Err(e) = maybe_post_auto_improve(
                    client,
                    &auth_header,
                    organization_id,
                    repo_name,
                    pr_number,
                    head_sha,
                    &files,
                    &llm_cfg,
                    &review_ctx,
                    &state,
                    runtime.auto_improve_max_diff_chars,
                    crate::bot::agent_mode::agent_llm_issue_cap(agent_signal.is_agent),
                    &mcp_servers,
                    pool,
                    config.checks.semantic_index,
                )
                .await
                {
                    tracing::warn!(error = %e, "auto review_diff failed");
                }
            }
        }
    }

    // Walkthrough already covers open/push; slash `describe` is the LLM path.
    publication
}

async fn confirm_review_target(
    token: &str,
    repo_name: &str,
    pr_number: i64,
    reviewed_head: &str,
    expected_repo_id: Option<i64>,
    claimed_state: Option<&ReviewState>,
) -> Result<bool> {
    let latest = super::github::fetch_pull_request(token, repo_name, pr_number).await?;
    let current = publication_target_is_current(&latest, reviewed_head, expected_repo_id)?;
    if !current {
        if let Some(state) = claimed_state {
            if let Err(error) = state
                .release_sha_claim(repo_name, pr_number, reviewed_head)
                .await
            {
                tracing::warn!(%error, "could not release the superseded review claim");
            }
        }
    }
    Ok(current)
}

fn publication_target_is_current(
    pull_request: &serde_json::Value,
    reviewed_head: &str,
    expected_repo_id: Option<i64>,
) -> Result<bool> {
    if let Some(expected_repo_id) = expected_repo_id {
        if pull_request["base"]["repo"]["id"].as_i64() != Some(expected_repo_id) {
            anyhow::bail!("GitHub repository identity changed before publishing the review");
        }
    }
    Ok(super::github::pull_request_head(pull_request)?.eq_ignore_ascii_case(reviewed_head))
}

/// Store the review result and its pending external check in one transaction.
#[allow(clippy::too_many_arguments)]
async fn persist_review(
    repo_id: Option<i64>,
    repo_name: &str,
    pr_number: i64,
    pr_title: &str,
    pr: &serde_json::Value,
    head_sha: &str,
    findings: &Findings,
    has_blocking: bool,
    policy_snapshot: &serde_json::Value,
    pending_check: Option<&ReviewCheck>,
    job_lease: Option<&str>,
) -> Result<Option<i64>> {
    let pending_check = pending_check.map(serde_json::to_value).transpose()?;
    save_review_to_db(
        repo_id,
        repo_name,
        pr_number,
        pr_title,
        pr["user"]["login"].as_str().unwrap_or(""),
        pr["base"]["ref"].as_str().unwrap_or(""),
        pr["head"]["ref"].as_str().unwrap_or(""),
        head_sha,
        findings,
        has_blocking,
        policy_snapshot,
        pending_check.as_ref(),
        job_lease,
    )
    .await
}

/// Create a pull-request review at most once for `(head_sha, kind)`.
///
/// GitHub's create-review endpoint is not idempotent: a timeout or 5xx leaves
/// an ambiguous result, and blindly retrying the POST would post a second
/// review. So we list by marker before the POST and again after any failed
/// POST, reconciling to the review an earlier attempt may have created.
/// Returns `true` only when this call actually created the review.
async fn publish_pr_review(
    client: &reqwest::Client,
    auth_header: &str,
    repo_name: &str,
    pr_number: i64,
    head_sha: &str,
    kind: &str,
    body: &serde_json::Value,
) -> Result<bool> {
    let marker = super::github::review_marker(head_sha, kind);
    if super::github::review_exists(
        client,
        auth_header,
        repo_name,
        pr_number,
        head_sha,
        Some(&marker),
    )
    .await?
    {
        tracing::info!(
            repo = repo_name,
            pr_number,
            sha = head_sha,
            %kind,
            "PR review already exists for commit; skipping duplicate POST"
        );
        return Ok(false);
    }

    let mut tagged = body.clone();
    tagged["body"] = serde_json::Value::String(super::github::with_review_marker(
        body["body"].as_str().unwrap_or(""),
        head_sha,
        kind,
    ));
    match post_pr_review(client, auth_header, repo_name, pr_number, &tagged).await {
        Ok(()) => Ok(true),
        Err(error) => {
            // Ambiguous failure: the create may have landed server-side. Re-list
            // by marker and reconcile instead of re-POSTing; surface the original
            // error only when no marked review exists.
            match super::github::review_exists(
                client,
                auth_header,
                repo_name,
                pr_number,
                head_sha,
                Some(&marker),
            )
            .await
            {
                Ok(true) => {
                    tracing::warn!(
                        repo = repo_name,
                        pr_number,
                        sha = head_sha,
                        %kind,
                        error = %error,
                        "reconciled PR review posted by an earlier attempt"
                    );
                    Ok(false)
                }
                Ok(false) => Err(error),
                Err(list_error) => Err(error.context(format!(
                    "also failed to reconcile PR reviews by marker: {list_error}"
                ))),
            }
        }
    }
}

/// POST a pull-request review once, with the shared headers.
///
/// No retries here on purpose: a 5xx or timeout is ambiguous, and retrying the
/// create would duplicate the review. [`publish_pr_review`] reconciles by marker.
async fn post_pr_review(
    client: &reqwest::Client,
    auth_header: &str,
    repo_name: &str,
    pr_number: i64,
    body: &serde_json::Value,
) -> Result<()> {
    let url = format!(
        "{}/repos/{repo_name}/pulls/{pr_number}/reviews",
        super::github::github_api_base(),
    );
    client
        .post(&url)
        .header("Authorization", auth_header)
        .header("Accept", "application/vnd.github+json")
        .header(
            "User-Agent",
            concat!("codasaurus/", env!("CARGO_PKG_VERSION")),
        )
        .json(body)
        .send()
        .await?
        .error_for_status()?;
    Ok(())
}

async fn load_prior_findings(
    pool: &crate::db::DbPool,
    organization_id: &str,
    repo_id: Option<i64>,
    pr_number: i64,
) -> Vec<crate::db::models::Finding> {
    let Some(repo_id) = repo_id else {
        return Vec::new();
    };
    crate::db::reviews::get_latest_completed_findings_for_pr(
        pool,
        organization_id,
        repo_id,
        pr_number,
    )
    .await
    .unwrap_or_default()
}

/// Prior findings and maintainer dismissals are context, not permanent bans.
fn prior_review_memory(
    prior: &[crate::db::models::Finding],
    dismissed: &[(String, String)],
) -> Option<String> {
    const MAX_PRIOR_FINDINGS: usize = 25;
    let mut sections = Vec::new();
    let lines: Vec<String> = prior
        .iter()
        .take(MAX_PRIOR_FINDINGS)
        .map(|finding| {
            format!(
                "- [{}] {}:{} {}",
                finding.detector,
                finding.file_path,
                finding.line_start.unwrap_or(0),
                finding.message
            )
        })
        .collect();
    if !lines.is_empty() {
        sections.push(format!(
            "Already reported on this PR by an earlier review. Don't repeat one \
             unless the new diff changed it; do say if a fix is wrong or incomplete:\n{}",
            lines.join("\n")
        ));
    }
    if !dismissed.is_empty() {
        let lines = dismissed
            .iter()
            .map(|(detector, message)| format!("- [{detector}] {message}"))
            .collect::<Vec<_>>()
            .join("\n");
        sections.push(format!(
            "Maintainers of this repo explicitly dismissed these findings. Treat them as \
             settled team preference and raise something of this shape only if this diff \
             makes it materially worse:\n{lines}"
        ));
    }
    (!sections.is_empty()).then(|| format!("Prior review memory:\n\n{}", sections.join("\n\n")))
}

fn finding_progress(
    prior: &[crate::db::models::Finding],
    findings: &detectors::Findings,
) -> Option<crate::bot::markdown::FindingProgress> {
    if prior.is_empty() && findings.is_empty() {
        return None;
    }
    let prior_rows: Vec<(String, String, String)> = prior
        .iter()
        .map(|finding| {
            let label = crate::bot::markdown::guide_label_parts(
                &finding.detector,
                &finding.message,
                &finding.file_path,
                finding.line_start,
            );
            (
                finding.fingerprint.clone().unwrap_or_default(),
                label,
                finding.severity.clone(),
            )
        })
        .collect();
    crate::bot::markdown::compute_finding_progress(&findings.findings, &prior_rows)
}

async fn maybe_sequence_diagram(
    llm_ok: bool,
    pool: Option<&crate::db::DbPool>,
    pr_title: &str,
    files: &[serde_json::Value],
    changed_paths: &[String],
) -> Option<String> {
    if !llm_ok || !crate::bot::markdown::should_attempt_sequence_diagram(changed_paths) {
        return None;
    }
    let llm_cfg = crate::llm::LlmConfig::from_db_or_env(pool).await?;
    let files_list = changed_paths
        .iter()
        .take(40)
        .cloned()
        .collect::<Vec<_>>()
        .join("\n");
    let diff = super::github::unified_diff_from_files(files, 20, 8_000);
    if diff.is_empty() {
        return None;
    }
    match crate::llm::sequence_diagram_for_diff(pr_title, &files_list, &diff, &llm_cfg).await {
        Ok(raw) => crate::bot::markdown::sanitize_sequence_mermaid(&raw).map(|(m, _)| m),
        Err(e) => {
            tracing::debug!(error = %e, "sequence diagram skipped");
            None
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn maybe_fix_pr_title(
    client: &reqwest::Client,
    headers: &reqwest::header::HeaderMap,
    repo_name: &str,
    pr_number: i64,
    pr_title: &mut String,
    commit_messages: &[String],
    changed_paths: &[String],
    guidelines: &[crate::context::guidelines::GuidelineFile],
    mode: crate::config::PrTitleFixMode,
) -> Option<crate::bot::markdown::TitleFixNote> {
    use crate::config::PrTitleFixMode;
    if matches!(mode, PrTitleFixMode::Off) {
        return None;
    }
    let want_conventional = crate::bot::title_fix::guidelines_want_conventional(guidelines);
    let proposed = crate::bot::title_fix::propose_pr_title(
        pr_title,
        commit_messages,
        changed_paths,
        want_conventional,
    )?;
    match mode {
        PrTitleFixMode::Off => None,
        PrTitleFixMode::Suggest => Some(crate::bot::markdown::TitleFixNote {
            proposed: proposed.title,
            applied: false,
        }),
        PrTitleFixMode::Auto => {
            if !proposed.auto_safe {
                return Some(crate::bot::markdown::TitleFixNote {
                    proposed: proposed.title,
                    applied: false,
                });
            }
            match crate::bot::github_extra::patch_pull_request(
                client,
                headers,
                repo_name,
                pr_number,
                Some(&proposed.title),
                None,
            )
            .await
            {
                Ok(true) => {
                    *pr_title = proposed.title.clone();
                    Some(crate::bot::markdown::TitleFixNote {
                        proposed: proposed.title,
                        applied: true,
                    })
                }
                Ok(false) | Err(_) => {
                    tracing::warn!(repo = repo_name, pr_number, "PR title auto-update failed");
                    Some(crate::bot::markdown::TitleFixNote {
                        proposed: proposed.title,
                        applied: false,
                    })
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn post_split_review_comments(
    client: &reqwest::Client,
    auth_header: &str,
    repo_name: &str,
    pr_number: i64,
    state: &Option<ReviewState>,
    findings: &detectors::Findings,
    has_blocking: bool,
    pr_title: &str,
    files: &[serde_json::Value],
    reviewers: &[String],
    config: &crate::config::Config,
    runtime: &crate::bot_runtime::BotRuntimeConfig,
    agent_badge: Option<&str>,
    related_prs: &[String],
    issue_assessment_md: &str,
    blast_md: &str,
    dep_delta_md: &str,
    sequence_mermaid: Option<&str>,
    progress: Option<&crate::bot::markdown::FindingProgress>,
    advisory_draft: bool,
    title_fix: Option<&crate::bot::markdown::TitleFixNote>,
) -> Result<()> {
    let overview = crate::bot::markdown::overview_comment_body(
        findings,
        has_blocking,
        pr_title,
        files,
        runtime,
        agent_badge,
        progress,
        advisory_draft,
        title_fix,
    );
    post_or_update_comment(
        client,
        auth_header,
        repo_name,
        pr_number,
        &overview,
        state,
        "walkthrough",
    )
    .await?;

    let extras = crate::bot::markdown::WalkthroughExtras {
        related_prs,
        issue_assessment_md,
        blast_md,
        dep_delta_md,
        sequence_mermaid,
        sequence_caption: None,
    };
    if let Some(ctx) = crate::bot::markdown::context_comment_body(&extras, runtime) {
        post_or_update_comment(
            client,
            auth_header,
            repo_name,
            pr_number,
            &ctx,
            state,
            "review_context",
        )
        .await?;
    } else if let Some(s) = state {
        // Clear stale context from a prior SHA when this run has nothing to show.
        if s.get_comment_id_async(repo_name, pr_number, "review_context")
            .await
            .ok()
            .flatten()
            .is_some()
        {
            let stub = crate::bot::markdown::context_comment_stub();
            let _ = post_or_update_comment(
                client,
                auth_header,
                repo_name,
                pr_number,
                &stub,
                state,
                "review_context",
            )
            .await;
        }
    }

    let checks = crate::bot::markdown::checks_comment_body(
        findings,
        has_blocking,
        pr_title,
        files,
        reviewers,
        config,
        runtime,
    );
    post_or_update_comment(
        client,
        auth_header,
        repo_name,
        pr_number,
        &checks,
        state,
        "review_checks",
    )
    .await?;
    Ok(())
}

/// Complete a claimed SHA so empty/excluded reviews do not strand leases.
async fn complete_sha_claim(
    state: &Option<ReviewState>,
    repo_name: &str,
    pr_number: i64,
    head_sha: &str,
) -> Result<()> {
    if let Some(state) = state {
        state
            .set_reviewed_sha_async(repo_name, pr_number, head_sha)
            .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::publication_target_is_current;

    /// Minimal local chat-completions endpoint: returns one fixed structured
    /// review so `maybe_post_auto_improve` reaches the auto-fix posting path.
    fn fake_llm_base_url(review: serde_json::Value) -> String {
        let app = axum::Router::new().fallback(move || {
            let content = review.to_string();
            async move {
                axum::Json(serde_json::json!({
                    "choices": [{"message": {"content": content}}]
                }))
            }
        });
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("fake LLM listener");
        listener
            .set_nonblocking(true)
            .expect("nonblocking fake LLM listener");
        let base = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("fake LLM runtime");
            runtime.block_on(async move {
                let listener = tokio::net::TcpListener::from_std(listener).unwrap();
                axum::serve(listener, app).await.unwrap();
            });
        });
        base
    }

    /// The main Tier-1 review is published for `head_sha` before auto-improve
    /// runs (`publish_pr_review` at pipeline.rs:1090). The auto-fix review is a
    /// different kind, so its idempotency check must not match the main review
    /// on `commit_id` alone. Regression: the auto-fix review used to be skipped.
    #[tokio::test]
    async fn auto_improve_posts_fix_review_despite_main_review_on_same_sha() -> anyhow::Result<()> {
        let _guard = crate::db::TEST_POOL_LOCK.lock().await;
        let fake = crate::github_api::test_support::fake();
        fake.reset();
        let client = reqwest::Client::new();
        let head_sha = "auto-fix-pipeline-head";
        let pr_number = 7717;

        // Gate is open: no blocking Tier-1 findings, auto_review_diff enabled.
        assert!(crate::llm::should_run_auto_improve(
            false,
            &["src/lib.rs".to_string()],
            true,
            1,
            200,
        ));

        // The real pipeline publishes the main review before auto-improve.
        let main_body = serde_json::json!({
            "commit_id": head_sha,
            "body": "### Codasaurus\n\nTier-1 findings",
            "event": "COMMENT",
        });
        assert!(
            super::publish_pr_review(
                &client,
                "Bearer test",
                "acme/repo",
                pr_number,
                head_sha,
                "findings",
                &main_body,
            )
            .await?
        );
        assert_eq!(fake.review_posts().len(), 1);

        let review = serde_json::json!({
            "verdict": "fix-before-ship",
            "issues": [{
                "severity": "warning",
                "category": "correctness",
                "file": "src/lib.rs",
                "line": 3,
                "description": "off-by-one loop bound includes terminal index",
                "suggestion": "use an exclusive bound",
                "confidence": "high",
                "rationale": "the loop bound includes the terminal index so it runs one extra time",
                "replacement": {"original": "let n = 0;", "replacement": "let n = 1;"}
            }],
            "summary": "One loop-bound nit."
        });
        let base_url = fake_llm_base_url(review);
        let llm_cfg = crate::llm::LlmConfig {
            api_key: String::new(),
            model: "test-model".into(),
            text_model: "test-model".into(),
            max_tokens: 512,
            temperature: 0.0,
            base_url: format!("{base_url}/v1"),
            embedding_model: String::new(),
        };
        let files = vec![serde_json::json!({
            "filename": "src/lib.rs",
            "patch": "@@ -1,3 +1,3 @@\n let x = 1;\n-let n = 0;\n+let n = 1;\n",
        })];

        super::maybe_post_auto_improve(
            &client,
            "Bearer test",
            crate::db::DEFAULT_ORGANIZATION_ID,
            "acme/repo",
            pr_number,
            head_sha,
            &files,
            &llm_cfg,
            &crate::llm::ReviewContext::default(),
            &None,
            20_000,
            10,
            &[],
            None,
            false,
        )
        .await?;

        let posts = fake.review_posts();
        assert_eq!(posts.len(), 2, "main review + auto-fix review: {posts:?}");
        assert_eq!(
            posts
                .iter()
                .filter(|post| post["body"]
                    .as_str()
                    .is_some_and(|body| body.contains("<!-- codasaurus:auto-fix -->")))
                .count(),
            1,
            "exactly one auto-fix review: {posts:?}"
        );

        // A retried auto-improve must not post a second auto-fix review.
        super::maybe_post_auto_improve(
            &client,
            "Bearer test",
            crate::db::DEFAULT_ORGANIZATION_ID,
            "acme/repo",
            pr_number,
            head_sha,
            &files,
            &llm_cfg,
            &crate::llm::ReviewContext::default(),
            &None,
            20_000,
            10,
            &[],
            None,
            false,
        )
        .await?;
        assert_eq!(fake.review_posts().len(), 2, "retry posted a duplicate");
        fake.reset();
        Ok(())
    }

    #[tokio::test]
    async fn github_check_checkpoint_survives_failed_publication_and_clears_with_the_claim(
    ) -> anyhow::Result<()> {
        use crate::db::{self, reviews};
        use crate::state::{ReviewState, ShaClaim};

        let url = db::test_database_url();
        let pool = db::create_pool(&url).await?;
        let repo = format!("acme/check-{}", uuid::Uuid::new_v4().simple());
        let repo_id = sqlx::query_scalar::<_, i64>(
            "INSERT INTO repos (full_name, owner, name, installation_id, organization_id)
             VALUES ($1, 'acme', 'checkpoint', 0, $2::text::uuid) RETURNING id",
        )
        .bind(&repo)
        .bind(db::DEFAULT_ORGANIZATION_ID)
        .fetch_one(pool.as_pg())
        .await?;
        let pr = 17;
        let sha = "review-head";
        let mut state = ReviewState::for_organization(&pool, db::DEFAULT_ORGANIZATION_ID);
        assert_eq!(
            state.claim_sha(&repo, pr, sha, false).await?,
            ShaClaim::Acquired
        );
        let review = db::models::ReviewCreate {
            repo_id,
            pr_number: pr,
            pr_title: None,
            pr_author: None,
            pr_base_branch: None,
            pr_head_branch: None,
            pr_head_sha: Some(sha.into()),
        };
        let check = super::build_review_check(&[], "Saved review", None);
        let payload = serde_json::to_value(&check)?;
        let invalid_payload = serde_json::json!("invalid");
        let policy = serde_json::json!({"version": 1});
        assert!(reviews::record_completed_review_with_check(
            &pool,
            &review,
            &policy,
            false,
            Some(&invalid_payload),
            None,
            |_| Vec::new(),
        )
        .await
        .is_err());
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM reviews WHERE repo_id = $1")
            .bind(repo_id)
            .fetch_one(pool.as_pg())
            .await?;
        assert_eq!(count, 0);

        let review_id = reviews::record_completed_review_with_check(
            &pool,
            &review,
            &policy,
            false,
            Some(&payload),
            None,
            |_| Vec::new(),
        )
        .await?
        .expect("unfenced review write stores a review");
        // The failure path releases its claim, but the review and payload stay durable.
        state.release_sha_claim(&repo, pr, sha).await?;
        let retry_pool = db::create_pool(&url).await?;
        state = ReviewState::for_organization(&retry_pool, db::DEFAULT_ORGANIZATION_ID);
        assert_eq!(
            reviews::pending_github_check(
                &retry_pool,
                db::DEFAULT_ORGANIZATION_ID,
                repo_id,
                pr,
                "other-head"
            )
            .await?,
            None
        );
        let pending = Some((review_id, payload));
        assert_eq!(
            reviews::pending_github_check(
                &retry_pool,
                db::DEFAULT_ORGANIZATION_ID,
                repo_id,
                pr,
                sha
            )
            .await?,
            pending
        );
        assert!(state
            .complete_sha(&repo, pr, sha, Some(review_id))
            .await
            .is_err());
        assert_eq!(
            reviews::pending_github_check(
                &retry_pool,
                db::DEFAULT_ORGANIZATION_ID,
                repo_id,
                pr,
                sha
            )
            .await?,
            pending
        );

        assert_eq!(
            state.claim_sha(&repo, pr, sha, false).await?,
            ShaClaim::Acquired
        );
        state.complete_sha(&repo, pr, sha, Some(review_id)).await?;
        assert_eq!(
            reviews::pending_github_check(
                &retry_pool,
                db::DEFAULT_ORGANIZATION_ID,
                repo_id,
                pr,
                sha
            )
            .await?,
            None
        );
        assert_eq!(
            state.claim_sha(&repo, pr, sha, false).await?,
            ShaClaim::Completed
        );
        assert!(db::repos::delete_repo(&pool, db::DEFAULT_ORGANIZATION_ID, repo_id).await?);
        Ok(())
    }

    #[test]
    fn publication_requires_the_reviewed_head_and_original_repository() {
        let latest =
            serde_json::json!({"head": {"sha": "review-head"}, "base": {"repo": {"id": 20}}});
        assert!(publication_target_is_current(&latest, "review-head", Some(20)).unwrap());
        assert!(!publication_target_is_current(&latest, "stale-head", Some(20)).unwrap());
        assert!(publication_target_is_current(&latest, "review-head", Some(21)).is_err());
        let incomplete = serde_json::json!({"base": {"repo": {"id": 20}}});
        assert!(publication_target_is_current(&incomplete, "review-head", Some(20)).is_err());
    }

    #[tokio::test]
    async fn review_publish_posts_once_and_reconciles_after_ambiguous_failure() {
        use std::sync::atomic::Ordering;

        let _guard = crate::db::TEST_POOL_LOCK.lock().await;
        let stub = crate::github_api::test_support::fake();
        stub.reset();
        let client = reqwest::Client::new();
        let body = serde_json::json!({
            "commit_id": "review-head",
            "body": "### Codasaurus\n\nplease fix the findings",
            "event": "COMMENT",
        });
        let publish = || {
            super::publish_pr_review(
                &client,
                "Bearer test",
                "acme/repo",
                7,
                "review-head",
                "findings",
                &body,
            )
        };
        let marker = crate::bot::review::github::review_marker("review-head", "findings");

        // Happy path: one create, carrying the deterministic marker.
        assert!(publish().await.unwrap());
        assert_eq!(stub.review_posts().len(), 1);
        let posts = stub.review_posts();
        let posted = &posts[0];
        assert!(posted["body"].as_str().is_some_and(|b| b.contains(&marker)));
        assert_eq!(posted["commit_id"].as_str(), Some("review-head"));

        // Ambiguous failure: the fake records the create then returns 502.
        // Reconciliation must find that review instead of posting a second one.
        stub.reset();
        stub.fail_next_post.store(true, Ordering::SeqCst);
        assert!(!publish().await.unwrap(), "failed POST must be reconciled");
        assert_eq!(
            stub.review_posts().len(),
            1,
            "create must not be blind-retried"
        );

        // Run the publish path again: the pre-check finds the marker and skips.
        assert!(!publish().await.unwrap(), "second attempt must skip");
        assert_eq!(stub.review_posts().len(), 1, "no duplicate review on rerun");

        // Marker wins even when GitHub reports a different commit id.
        stub.reviews.lock().unwrap()[0]["commit_id"] = serde_json::json!("normalised-sha");
        assert!(
            !publish().await.unwrap(),
            "marker must outrank SHA matching"
        );
        assert_eq!(stub.review_posts().len(), 1);
        stub.reset();
    }

    /// Signed webhook -> durable queue row -> review + findings through the real
    /// persistence path -> one publication to the fake GitHub -> the same review
    /// read back over the real HTTP API.
    ///
    /// The full worker/pipeline execution is driven by the sibling test
    /// `bot::worker::tests::claimed_job_runs_the_full_review_lifecycle`; the
    /// single GitHub base override makes every worker-side read reachable.
    #[tokio::test]
    async fn signed_webhook_queue_persist_publish_and_http_review_read() -> anyhow::Result<()> {
        use axum::body::Body;
        use axum::extract::connect_info::MockConnectInfo;
        use axum::http::{header, Request, StatusCode};
        use hmac::{Hmac, Mac};
        use http_body_util::BodyExt;
        use sha2::Sha256;
        use tower::ServiceExt;

        const WEBHOOK_SECRET: &str = "review-lifecycle-webhook-secret";

        let _guard = crate::db::TEST_POOL_LOCK.lock().await;
        let stub = crate::github_api::test_support::fake();
        stub.reset();

        let url = crate::db::test_database_url();
        let pool = crate::db::create_pool(&url).await?;
        let unique = uuid::Uuid::new_v4().simple();
        let email = format!("lifecycle-{unique}@example.test");
        crate::db::users::create_bootstrap_owner(&pool, &email, "password123").await?;
        let token = crate::db::sessions::create_session(&pool, &email).await?;

        let repo_name = format!("acme/lifecycle-{unique}");
        let github_id = (uuid::Uuid::new_v4().as_u128() & 0x7fff_ffff_ffff_ffff) as i64;
        let installation_id = (uuid::Uuid::new_v4().as_u128() & 0x7fff_ffff_ffff_ffff) as i64;
        let repo = crate::db::repos::create_repo(
            &pool,
            crate::db::DEFAULT_ORGANIZATION_ID,
            &crate::db::models::RepoCreate {
                github_id: Some(github_id),
                full_name: repo_name.clone(),
                owner: "acme".into(),
                name: format!("lifecycle-{unique}"),
                default_branch: Some("main".into()),
                installation_id,
                private: false,
            },
        )
        .await?;
        crate::db::installations::claim_for_organization(
            &pool,
            crate::db::DEFAULT_ORGANIZATION_ID,
            installation_id,
        )
        .await?;
        crate::db::repos::update_repo(
            &pool,
            crate::db::DEFAULT_ORGANIZATION_ID,
            repo.id,
            None,
            Some(true),
            None,
        )
        .await?;

        let pr_number = 4242;
        let head_sha = format!("lifecycle-head-{unique}");
        let delivery = format!("lifecycle-delivery-{unique}");
        let payload = serde_json::json!({
            "action": "opened",
            "repository": {"id": github_id, "full_name": repo_name},
            "installation": {"id": installation_id},
            "pull_request": {
                "number": pr_number,
                "title": "Review lifecycle",
                "head": {"sha": head_sha, "ref": "feature"},
                "base": {"sha": "base", "ref": "main", "repo": {"id": github_id}},
                "user": {"login": "dev"},
            },
        })
        .to_string();
        let mut mac = Hmac::<Sha256>::new_from_slice(WEBHOOK_SECRET.as_bytes()).unwrap();
        mac.update(payload.as_bytes());
        let signature = format!("sha256={}", hex::encode(mac.finalize().into_bytes()));

        let redis = crate::redis::StateStore::connect(
            &std::env::var("REDIS_URL").unwrap_or_else(|_| "redis://127.0.0.1:6379".into()),
        )
        .await
        .expect("connect redis test store");
        let bot_config = crate::bot::BotConfig {
            app_id: "123456".into(),
            private_key: String::new(),
            webhook_secret: WEBHOOK_SECRET.into(),
            host: "127.0.0.1".into(),
            port: 1,
        };
        let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(true);
        drop(shutdown_tx);
        let app = crate::serve::build_router_with_shutdown(
            pool.clone(),
            redis,
            Some(bot_config),
            shutdown_rx,
        )
        .layer(MockConnectInfo(
            "127.0.0.1:0".parse::<std::net::SocketAddr>().unwrap(),
        ));

        let request = Request::builder()
            .method("POST")
            .uri("/webhook")
            .header(header::CONTENT_TYPE, "application/json")
            .header("x-github-event", "pull_request")
            .header("x-github-delivery", &delivery)
            .header("x-hub-signature-256", &signature)
            .body(Body::from(payload))
            .unwrap();
        let response = app.clone().oneshot(request).await?;
        assert_eq!(response.status(), StatusCode::OK);
        let ack = response.into_body().collect().await?.to_bytes();
        let ack: serde_json::Value = serde_json::from_slice(&ack)?;
        assert!(ack["job_id"].as_i64().is_some(), "ack: {ack}");

        let (job_id, status): (i64, String) = sqlx::query_as(
            "SELECT id, status::text FROM review_jobs
              WHERE repo = $1 AND head_sha = $2 ORDER BY id DESC LIMIT 1",
        )
        .bind(&repo_name)
        .bind(&head_sha)
        .fetch_one(pool.as_pg())
        .await?;
        assert_eq!(ack["job_id"].as_i64(), Some(job_id));
        let recorded: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM webhook_deliveries WHERE delivery_id = $1)",
        )
        .bind(&delivery)
        .fetch_one(pool.as_pg())
        .await?;
        assert!(recorded, "delivery must be durably recorded");
        assert_eq!(status, "pending");

        // Real persistence path (the same one the pipeline uses) stores the
        // review and its findings in one transaction.
        let expected_repo_id = repo.github_id;
        let review = crate::db::models::ReviewCreate {
            repo_id: repo.id,
            pr_number,
            pr_title: Some("Review lifecycle".into()),
            pr_author: Some("dev".into()),
            pr_base_branch: Some("main".into()),
            pr_head_branch: Some("feature".into()),
            pr_head_sha: Some(head_sha.clone()),
        };
        let policy = serde_json::json!({"version": 1});
        let review_id = crate::db::reviews::record_completed_review_with_check(
            &pool,
            &review,
            &policy,
            true,
            None,
            None,
            |id| {
                vec![crate::db::models::FindingCreate {
                    review_id: id,
                    fingerprint: Some(format!("lifecycle-{unique}")),
                    file_path: "src/lib.rs".into(),
                    line_start: Some(1),
                    line_end: Some(1),
                    column_start: None,
                    column_end: None,
                    severity: "blocking".into(),
                    detector: "secrets".into(),
                    rule_id: None,
                    message: "lifecycle finding".into(),
                    suggested_fix: None,
                    code_snippet: None,
                    context: None,
                    category: None,
                    confidence: None,
                    judge_rationale: None,
                }]
            },
        )
        .await?
        .expect("review persisted");
        let finding_count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM findings WHERE review_id = $1")
                .bind(review_id)
                .fetch_one(pool.as_pg())
                .await?;
        assert_eq!(finding_count, 1);

        // Exactly one PR review (the published comment) reaches the fake GitHub.
        let review_body = serde_json::json!({
            "commit_id": head_sha,
            "body": "### Codasaurus\n\nlifecycle finding",
            "event": "COMMENT",
        });
        assert!(
            super::publish_pr_review(
                &reqwest::Client::new(),
                "Bearer test",
                &repo_name,
                pr_number,
                &head_sha,
                "findings",
                &review_body,
            )
            .await?
        );
        let posts = stub.review_posts();
        assert_eq!(posts.len(), 1, "one published PR comment");
        assert!(posts[0]["body"].as_str().is_some_and(|b| b.contains(
            &crate::bot::review::github::review_marker(&head_sha, "findings")
        )));
        assert_eq!(posts[0]["commit_id"].as_str(), Some(head_sha.as_str()));
        assert_eq!(expected_repo_id, Some(github_id));

        // The same review is visible through the real HTTP product surface.
        let cookie = format!("codasaurus_session={token}");
        let list = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri(format!("/api/reviews?repo_id={}&limit=20", repo.id))
                    .header(header::COOKIE, &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await?;
        assert_eq!(list.status(), StatusCode::OK);
        let list_bytes = list.into_body().collect().await?.to_bytes();
        let list: serde_json::Value = serde_json::from_slice(&list_bytes)?;
        // Scope to our review id: other tests may leave rows in the shared
        // bootstrap workspace, so an exact total is not a safe assertion.
        let listed = list["reviews"]
            .as_array()
            .expect("reviews array")
            .iter()
            .any(|row| row["id"].as_i64() == Some(review_id));
        assert!(listed, "the review must be visible in the list");

        let detail = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri(format!("/api/reviews/{review_id}"))
                    .header(header::COOKIE, &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await?;
        assert_eq!(detail.status(), StatusCode::OK);
        let detail_bytes = detail.into_body().collect().await?.to_bytes();
        let detail: serde_json::Value = serde_json::from_slice(&detail_bytes)?;
        assert_eq!(detail["review"]["id"].as_i64(), Some(review_id));
        assert_eq!(detail["summary"]["finding_count"].as_i64(), Some(1));
        assert_eq!(
            detail["findings"][0]["message"].as_str(),
            Some("lifecycle finding")
        );

        // Keep the queue tidy for the other DB-gated tests.
        let _ = sqlx::query("UPDATE review_jobs SET status = 'done' WHERE id = $1")
            .bind(job_id)
            .execute(pool.as_pg())
            .await;
        stub.reset();
        Ok(())
    }
}
