use crate::db::{db_execute, db_fetch_all, db_scalar, DbPool};
use crate::util::block_on;
use anyhow::Result;

use crate::detectors::{is_excluded_prepared, prepare_exclude_patterns, Finding, PreparedExclude};

/// Learning scope keys that apply to `repo_full_name`, broadest first:
/// workspace-wide (`""`), GitHub owner (`"owner/"`), repo (`"owner/repo"`).
///
/// The org key keeps a trailing slash so it can never collide with a real
/// `owner/repo` value. Before this tier existed the only shared scope was
/// instance-wide, so a rule learned in one GitHub org silently suppressed
/// findings in every other org installed on the same instance.
pub fn scope_chain(repo_full_name: Option<&str>) -> Vec<String> {
    let mut chain = vec![String::new()];
    let Some(repo) = repo_full_name.filter(|r| !r.is_empty()) else {
        return chain;
    };
    if let Some((owner, _)) = repo.split_once('/') {
        if !owner.is_empty() {
            chain.push(format!("{owner}/"));
        }
    }
    chain.push(repo.to_string());
    chain
}

/// Precompile a rule's repo-root prefix and shared exclude-glob forms.
/// Empty patterns impose no file restriction.
fn prepare_path_pattern(pattern: &str) -> Vec<PreparedExclude> {
    let trimmed = pattern.trim_end_matches('/');
    if trimmed.is_empty() {
        return Vec::new();
    }
    prepare_exclude_patterns(&[pattern.to_string(), format!("{trimmed}/")])
}

fn path_matches_prepared(path: &str, prepared: &[PreparedExclude]) -> bool {
    let Some(first) = prepared.first() else {
        return true;
    };
    let trimmed = first.pattern.trim_end_matches('/');
    path == trimmed
        || path
            .strip_prefix(trimmed)
            .is_some_and(|rest| rest.starts_with('/'))
        || is_excluded_prepared(path, prepared)
}

#[cfg(test)]
fn path_matches_pattern(path: &str, pattern: &str) -> bool {
    path_matches_prepared(path, &prepare_path_pattern(pattern))
}

/// Persistent store for feedback learning (shared Postgres pool).
#[derive(Clone)]
pub struct LearningStore {
    pool: DbPool,
    organization_id: String,
}

impl LearningStore {
    pub fn for_organization(pool: &DbPool, organization_id: &str) -> Self {
        Self {
            pool: pool.clone(),
            organization_id: organization_id.to_owned(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn dismiss_fingerprint_for_repo(
        &self,
        fingerprint: &str,
        detector: &str,
        file: &str,
        message: &str,
        repo_full_name: Option<&str>,
        pr_number: Option<i64>,
        dismissed_by: Option<&str>,
        is_maintainer: bool,
    ) -> Result<()> {
        let repo = repo_full_name.unwrap_or("").to_string();
        let by = dismissed_by.map(str::to_string);
        db_execute!(
            &self.pool,
            "INSERT INTO dismissed_findings (organization_id, fingerprint, detector, file, line, message, repo_full_name, pr_number, dismissed_by, is_maintainer)
             VALUES (?::text::uuid, ?, ?, ?, 0, ?, ?, ?, ?, ?)
             ON CONFLICT(organization_id, repo_full_name, fingerprint) DO UPDATE SET
               detector = excluded.detector,
               file = excluded.file,
               message = excluded.message,
               pr_number = COALESCE(excluded.pr_number, dismissed_findings.pr_number),
               dismissed_by = COALESCE(excluded.dismissed_by, dismissed_findings.dismissed_by),
               is_maintainer = dismissed_findings.is_maintainer OR excluded.is_maintainer",
            &self.organization_id,
            fingerprint,
            detector,
            file,
            message,
            &repo,
            &pr_number,
            &by,
            is_maintainer
        )?;
        crate::metrics::record_dismissal();
        if let Err(error) = crate::learning::mine::promote_dismissal_to_rule(
            self,
            detector,
            file,
            message,
            repo_full_name,
        )
        .await
        {
            tracing::warn!(error = %error, detector, "learned-rule promotion failed");
        }
        Ok(())
    }

    pub async fn un_dismiss_fingerprint(
        &self,
        fingerprint: &str,
        repo_full_name: Option<&str>,
    ) -> Result<bool> {
        let repo = repo_full_name.unwrap_or("");
        Ok(db_execute!(
            &self.pool,
            "DELETE FROM dismissed_findings WHERE organization_id = ?::text::uuid AND fingerprint = ? AND repo_full_name = ?",
            &self.organization_id,
            fingerprint,
            repo
        )? > 0)
    }

    /// Distinct PRs in **this repo alone** that dismissed `detector`.
    ///
    /// Deliberately not scope-chained. This count is the non-maintainer half of
    /// the auto-promotion guard in [`crate::learning::mine`], so widening it to
    /// the org would let dismissals spread across many repos clear a bar that is
    /// documented as "within the same repo" — and a rule promoted that way then
    /// suppresses findings for a repo that never dismissed anything.
    pub async fn count_distinct_prs_for_detector(
        &self,
        detector: &str,
        repo_full_name: Option<&str>,
    ) -> Result<i64> {
        let repo = repo_full_name.unwrap_or("");
        Ok(db_scalar!(
            &self.pool,
            i64,
            "SELECT COUNT(DISTINCT pr_number) FROM dismissed_findings
             WHERE organization_id = ?::text::uuid AND detector = ? AND pr_number IS NOT NULL
               AND repo_full_name = ?",
            &self.organization_id,
            detector,
            repo
        )?)
    }

    pub async fn count_maintainer_dismissals_for_detector(
        &self,
        detector: &str,
        repo_full_name: Option<&str>,
    ) -> Result<i64> {
        let scopes = scope_chain(repo_full_name);
        Ok(db_scalar!(
            &self.pool,
            i64,
            "SELECT COUNT(*) FROM dismissed_findings
             WHERE organization_id = ?::text::uuid AND detector = ? AND is_maintainer = TRUE
               AND repo_full_name = ANY(?)",
            &self.organization_id,
            detector,
            &scopes
        )?)
    }

    pub async fn add_rule_async(&self, rule: &crate::learning::LearnedRule) -> Result<()> {
        let repo = rule.repo_full_name.clone();
        db_execute!(
            &self.pool,
            "INSERT INTO learned_rules (organization_id, id, detector, file_pattern, message_pattern, action, reason, repo_full_name, status, source_count)
             VALUES (?::text::uuid, ?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(organization_id, id) DO UPDATE SET
               detector = excluded.detector,
               file_pattern = excluded.file_pattern,
               message_pattern = excluded.message_pattern,
               action = excluded.action,
               reason = excluded.reason,
               repo_full_name = COALESCE(excluded.repo_full_name, learned_rules.repo_full_name),
               status = excluded.status,
               source_count = excluded.source_count",
            &self.organization_id,
            &rule.id,
            &rule.detector,
            &rule.file_pattern,
            &rule.message_pattern,
            rule.action.as_str(),
            &rule.reason,
            &repo,
            &rule.status,
            rule.source_count
        )?;
        Ok(())
    }

    /// Move a suggested rule into active use.
    pub async fn approve_rule(&self, id: &str) -> Result<bool> {
        let n = db_execute!(
            &self.pool,
            "UPDATE learned_rules SET status = 'approved', approved_at = NOW()
             WHERE organization_id = ?::text::uuid AND id = ? AND status = 'suggested'",
            &self.organization_id,
            id
        )?;
        Ok(n > 0)
    }

    /// Retire a rule that no longer matches team behavior.
    pub async fn archive_rule(&self, id: &str) -> Result<bool> {
        let n = db_execute!(
            &self.pool,
            "UPDATE learned_rules SET status = 'archived', archived_at = NOW()
             WHERE organization_id = ?::text::uuid AND id = ? AND status IN ('suggested', 'approved')",
            &self.organization_id,
            id
        )?;
        Ok(n > 0)
    }

    /// Return the highest-precedence approved rule matching `file`.
    /// Path matching stays in Rust so decay and suppression use identical semantics.
    pub async fn find_approved_rule_for_detector(
        &self,
        detector: &str,
        file: &str,
        repo_full_name: Option<&str>,
    ) -> Result<Option<String>> {
        let scopes = scope_chain(repo_full_name);
        let candidates: Vec<(String, Option<String>)> = db_fetch_all!(
            &self.pool,
            (String, Option<String>),
            "SELECT id, file_pattern FROM learned_rules
             WHERE organization_id = ?::text::uuid AND detector = ? AND status = 'approved'
               AND COALESCE(repo_full_name, '') = ANY(?)
             ORDER BY length(COALESCE(repo_full_name, '')) DESC, source_count DESC, id",
            &self.organization_id,
            detector,
            &scopes
        )?;
        Ok(candidates
            .into_iter()
            .map(|(id, pattern)| (id, pattern.map(|pattern| prepare_path_pattern(&pattern))))
            .find(|(_, pattern)| {
                pattern
                    .as_deref()
                    .is_none_or(|prepared| path_matches_prepared(file, prepared))
            })
            .map(|(id, _)| id))
    }

    pub async fn list_rules(&self) -> Result<Vec<crate::learning::LearnedRule>> {
        #[derive(sqlx::FromRow)]
        struct Row {
            id: String,
            detector: String,
            file_pattern: Option<String>,
            message_pattern: Option<String>,
            action: String,
            reason: String,
            created_at: chrono::DateTime<chrono::Utc>,
            repo_full_name: Option<String>,
            status: String,
            source_count: i32,
            match_count: i64,
            last_matched_at: Option<chrono::DateTime<chrono::Utc>>,
        }
        let rows: Vec<Row> = db_fetch_all!(
            &self.pool,
            Row,
            "SELECT id, detector, file_pattern, message_pattern, action, reason, created_at, repo_full_name, status, source_count,
                    match_count, last_matched_at
             FROM learned_rules WHERE organization_id = ?::text::uuid
             ORDER BY created_at DESC LIMIT 200",
            &self.organization_id
        )?;
        Ok(rows
            .into_iter()
            .map(|r| crate::learning::LearnedRule {
                id: r.id,
                detector: r.detector,
                file_pattern: r.file_pattern,
                message_pattern: r.message_pattern,
                action: crate::learning::RuleAction::from_static_str(&r.action)
                    .unwrap_or(crate::learning::RuleAction::Ignore),
                reason: r.reason,
                created_at: r.created_at,
                repo_full_name: r.repo_full_name,
                status: r.status,
                source_count: r.source_count as i64,
                match_count: r.match_count,
                last_matched_at: r.last_matched_at,
            })
            .collect())
    }

    pub async fn delete_rule(&self, id: &str) -> Result<bool> {
        let n = db_execute!(
            &self.pool,
            "DELETE FROM learned_rules WHERE organization_id = ?::text::uuid AND id = ?",
            &self.organization_id,
            id
        )?;
        Ok(n > 0)
    }

    /// Recent maintainer dismissals in scope, newest distinct detector/message first.
    /// Non-maintainer reactions must not steer the model.
    pub async fn recent_maintainer_dismissals(
        &self,
        repo_full_name: Option<&str>,
        limit: i64,
    ) -> Result<Vec<(String, String)>> {
        let scopes = scope_chain(repo_full_name);
        Ok(db_fetch_all!(
            &self.pool,
            (String, String),
            "SELECT detector, message FROM (
                SELECT DISTINCT ON (detector, message) detector, message, dismissed_at
                  FROM dismissed_findings
                 WHERE organization_id = ?::text::uuid AND is_maintainer = TRUE
                   AND message <> ''
                   AND repo_full_name = ANY(?)
                 ORDER BY detector, message, dismissed_at DESC
             ) recent
             ORDER BY dismissed_at DESC
             LIMIT ?",
            &self.organization_id,
            &scopes,
            limit
        )?)
    }

    #[cfg(test)]
    pub fn clear_for_test(&self) -> Result<()> {
        block_on(async {
            db_execute!(
                &self.pool,
                "DELETE FROM dismissed_findings WHERE organization_id = ?::text::uuid",
                &self.organization_id
            )?;
            db_execute!(
                &self.pool,
                "DELETE FROM learned_rules WHERE organization_id = ?::text::uuid",
                &self.organization_id
            )?;
            Ok::<_, sqlx::Error>(())
        })?;
        Ok(())
    }

    pub fn filter_findings(
        &self,
        findings: &[Finding],
        repo: Option<&str>,
    ) -> Result<Vec<Finding>> {
        block_on(self.filter_findings_async(findings, repo))
    }

    pub async fn filter_findings_async(
        &self,
        findings: &[Finding],
        repo: Option<&str>,
    ) -> Result<Vec<Finding>> {
        if findings.is_empty() {
            return Ok(Vec::new());
        }

        let scopes = scope_chain(repo);
        // Fingerprints are SHA-256 hex and cost real CPU; compute once and reuse
        // for the lookup, the prefix check, and the final filter.
        let fingerprints: Vec<String> = findings.iter().map(|f| f.fingerprint()).collect();

        struct Rule {
            id: String,
            file_pattern: Option<Vec<PreparedExclude>>,
            message_pattern: Option<String>,
            action: String,
        }
        const MIN_PREFIX_LEN: i64 = 12;
        let max_prefix_len = Finding::FINGERPRINT_LEN as i64 - 1;

        let (dismissed_rows, rule_rows, prefix_rows) = tokio::join!(
            async {
                db_fetch_all!(
                    &self.pool,
                    (String,),
                    "SELECT fingerprint FROM dismissed_findings
                     WHERE organization_id = ?::text::uuid AND fingerprint = ANY(?) AND repo_full_name = ANY(?)",
                    &self.organization_id,
                    &fingerprints,
                    &scopes
                )
            },
            async {
                db_fetch_all!(
                    &self.pool,
                    (String, String, Option<String>, Option<String>, String),
                    "SELECT id, detector, file_pattern, message_pattern, action FROM learned_rules
                     WHERE organization_id = ?::text::uuid AND status = 'approved'
                       AND COALESCE(repo_full_name, '') = ANY(?)
                     ORDER BY length(COALESCE(repo_full_name, '')) DESC, source_count DESC, id",
                    &self.organization_id,
                    &scopes
                )
            },
            async {
                db_fetch_all!(
                    &self.pool,
                    (String,),
                    "SELECT fingerprint FROM dismissed_findings
                     WHERE organization_id = ?::text::uuid AND length(fingerprint) BETWEEN ? AND ?
                       AND repo_full_name = ANY(?)",
                    &self.organization_id,
                    MIN_PREFIX_LEN,
                    max_prefix_len,
                    &scopes
                )
            },
        );

        let dismissed_set: std::collections::HashSet<String> = dismissed_rows?
            .into_iter()
            .map(|(fingerprint,)| fingerprint)
            .collect();
        let mut rules_by_detector: std::collections::HashMap<String, Vec<Rule>> =
            std::collections::HashMap::new();
        for (id, detector, file_pattern, message_pattern, action) in rule_rows? {
            rules_by_detector.entry(detector).or_default().push(Rule {
                id,
                file_pattern: file_pattern.map(|pattern: String| prepare_path_pattern(&pattern)),
                message_pattern,
                action,
            });
        }

        let mut prefixes_by_len: std::collections::HashMap<
            usize,
            std::collections::HashSet<String>,
        > = std::collections::HashMap::new();
        for (fingerprint,) in prefix_rows? {
            prefixes_by_len
                .entry(fingerprint.len())
                .or_default()
                .insert(fingerprint);
        }

        // Which rules actually fired this review. Recorded so a rule that stopped
        // matching months ago is visible as dead weight instead of quietly
        // suppressing findings nobody has dismissed since.
        let mut hits_by_rule: std::collections::HashMap<&str, i64> =
            std::collections::HashMap::new();

        let kept: Vec<Finding> = findings
            .iter()
            .zip(fingerprints.iter())
            .filter_map(|(f, fp)| {
                if dismissed_set.contains(fp) {
                    return None;
                }
                // Prefix-of-fingerprint only; bidirectional match collided on short strings.
                if prefixes_by_len
                    .iter()
                    .any(|(&len, set)| fp.is_char_boundary(len) && set.contains(&fp[..len]))
                {
                    return None;
                }

                let mut matching = rules_by_detector
                    .get(&f.detector)
                    .into_iter()
                    .flatten()
                    .filter(|rule| {
                        rule.file_pattern
                            .as_deref()
                            .is_none_or(|prepared| path_matches_prepared(&f.file, prepared))
                            && rule
                                .message_pattern
                                .as_deref()
                                .is_none_or(|pat| f.message.contains(pat))
                    })
                    .peekable();

                // `ignore` wins over every other action, at any scope, and is checked
                // first because it is also the cheapest exit.
                //
                // Precedence deliberately does not apply: `always_warn` rules come
                // from unauthenticated mined PR comments, so a repo-scoped one
                // must never un-suppress an org-wide maintainer dismissal.
                if let Some(rule) = matching.clone().find(|r| r.action == "ignore") {
                    *hits_by_rule.entry(rule.id.as_str()).or_default() += 1;
                    return None;
                }

                // No ignore matched, so at most one severity adjustment applies: the
                // highest-precedence match. Applying *every* match instead let two
                // `downgrade` rules drop one finding two severities, in whatever order
                // the DB happened to return them.
                let mut out = f.clone();
                let applied = matching.peek().copied();
                if let Some(rule) = applied {
                    *hits_by_rule.entry(rule.id.as_str()).or_default() += 1;
                }
                match applied.map(|r| r.action.as_str()) {
                    Some("downgrade") => {
                        out.severity = match out.severity {
                            "blocking" => "warning",
                            "warning" => "info",
                            other => other,
                        };
                    }
                    Some("always_warn") => {
                        if out.severity == "info" {
                            out.severity = "warning";
                        }
                    }
                    // An action we don't recognise is a data problem, not a verdict.
                    // This arm used to `return None`, so one bad row — a typo, a rule
                    // written by a newer build — silently suppressed real findings.
                    Some(_) | None => {}
                }
                Some(out)
            })
            .collect();

        if !hits_by_rule.is_empty() {
            let ids: Vec<String> = hits_by_rule.keys().map(|s| s.to_string()).collect();
            let counts: Vec<i64> = ids.iter().map(|id| hits_by_rule[id.as_str()]).collect();
            // One statement per review, but `match_count` counts *findings* acted on,
            // which is what makes a rule's breadth legible when pruning. Telemetry must
            // never cost a review its findings, so a failure here is logged and dropped.
            if let Err(e) = db_execute!(
                &self.pool,
                "UPDATE learned_rules AS r
                    SET match_count = r.match_count + h.n, last_matched_at = now()
                  FROM UNNEST(?::text[], ?::bigint[]) AS h(id, n)
                  WHERE r.id = h.id AND r.organization_id = ?::text::uuid",
                &ids,
                &counts,
                &self.organization_id
            ) {
                tracing::warn!(error = %e, rules = ids.len(), "recording learned-rule hits failed");
            }
        }

        Ok(kept)
    }
}

#[cfg(test)]
mod scope_tests {
    use super::{path_matches_pattern, scope_chain};

    #[test]
    fn chain_is_global_org_repo() {
        assert_eq!(scope_chain(Some("acme/api")), ["", "acme/", "acme/api"]);
    }

    #[test]
    fn no_repo_is_global_only() {
        assert_eq!(scope_chain(None), [""]);
        assert_eq!(scope_chain(Some("")), [""]);
    }

    #[test]
    fn org_key_cannot_collide_with_a_repo_full_name() {
        // "acme/" is not a legal repo full name, so one org's scope never
        // matches another org's repo rows.
        let acme = scope_chain(Some("acme/api"));
        let other = scope_chain(Some("globex/api"));
        assert!(!acme.contains(&"globex/".to_string()));
        assert!(!other.contains(&"acme/api".to_string()));
    }

    #[test]
    fn file_pattern_is_anchored_and_segment_aware() {
        assert!(path_matches_pattern("src/api/auth.rs", "src/api"));
        assert!(path_matches_pattern("src/api/auth.rs", "src/api/"));
        assert!(path_matches_pattern("src/api/auth.rs", "src/api/auth.rs"));
        // The case plain `contains` got wrong: a *partial* segment. A rule for
        // `src/api` must not reach into a sibling directory sharing its prefix.
        assert!(!path_matches_pattern("src/api-v2/auth.rs", "src/api"));
        assert!(!path_matches_pattern("src/apikeys.rs", "src/api"));
        // Whole-segment containment below the root is kept on purpose: hand-written
        // rules like a bare `migrations` or `node_modules` rely on it.
        assert!(path_matches_pattern("vendor/src/api/auth.rs", "src/api"));
        assert!(path_matches_pattern("db/migrations/001.sql", "migrations"));
        // Hand-written suffix globs.
        assert!(path_matches_pattern(
            "web/ui/types.generated.ts",
            "*.generated.ts"
        ));
        assert!(!path_matches_pattern("web/ui/types.ts", "*.generated.ts"));
    }

    #[test]
    fn scope_chain_is_ordered_by_length() {
        // Both rule queries rank precedence with `length(repo_full_name) DESC` to
        // get repo > org > global without depending on the DB's collation. That is
        // only equivalent to specificity because each scope is strictly longer.
        let chain = scope_chain(Some("acme/api"));
        assert_eq!(chain, vec!["", "acme/", "acme/api"]);
        assert!(chain.windows(2).all(|w| w[0].len() < w[1].len()));
    }
}
