use crate::detectors::Finding;
use crate::parser::ParsedFile;
use crate::registry;

/// Flags scoped/internal-looking dependencies (`@company/foo`) that also resolve
/// on the public npm registry — the classic dependency-confusion attack surface:
/// an attacker publishes a public package under your private scope name and it
/// gets pulled instead of your internal one.
pub fn detect(parsed_files: &[ParsedFile]) -> Vec<Finding> {
    detect_with_lookup(parsed_files, |dep| registry::check_package("npm", dep))
}

fn detect_with_lookup(
    parsed_files: &[ParsedFile],
    mut lookup: impl FnMut(&str) -> anyhow::Result<Option<bool>>,
) -> Vec<Finding> {
    let mut findings = Vec::new();

    for file in parsed_files {
        if !file.path.to_lowercase().ends_with("package.json") {
            continue;
        }
        if crate::detectors::is_test_or_fixture_path(&file.path) {
            continue;
        }

        for dep in crate::dep_parser::extract_npm_deps(&file.raw_content) {
            if !dep.starts_with('@') {
                continue;
            }
            match lookup(&dep) {
                Ok(Some(true)) => {
                    findings.push(Finding {
                        detector: "dependency-confusion".to_string(),
                        severity: "warning",
                        file: file.path.clone(),
                        line: 0,
                        column: 0,
                        message: format!(
                            "Scoped dependency `{dep}` resolves on the public npm registry. If `{dep}` is meant to be an internal/private package, this could be a dependency-confusion attack — the public package may be malicious and could shadow your private one."
                        ),
                        suggestion: Some(format!(
                            "Verify `{dep}` on https://www.npmjs.com/package/{dep} is the package you expect, and pin installs to your private registry (npm scope config or a lockfile with an explicit registry)."
                        )),
                        evidence: Some(dep.clone()),
                        codemod: None,
                        confidence: None,
                        judge_rationale: None,
                        reachability: None,
                    });
                }
                // Ok(Some(false)): definitely absent from the public registry — safe.
                // Ok(None): unclassified/unknown registry response; absence is treated as
                // genuinely safe for dependency-confusion (no public squatter confirmed).
                Ok(Some(false)) | Ok(None) => {}
                Err(e) => {
                    tracing::warn!(error = %e, dep, "dependency-confusion registry lookup failed");
                    findings.push(Finding {
                        detector: "dependency-confusion".to_string(),
                        severity: "info",
                        file: file.path.clone(),
                        line: 0,
                        column: 0,
                        message: format!(
                            "Scoped dependency `{dep}` could not be verified against the public npm registry — dependency-confusion check skipped."
                        ),
                        suggestion: Some(format!(
                            "Could not verify `{dep}` on npm. Run `npm view {dep}` manually to confirm whether it resolves on the public registry."
                        )),
                        evidence: Some(dep.clone()),
                        codemod: None,
                        confidence: None,
                        judge_rationale: None,
                        reachability: None,
                    });
                }
            }
        }
    }

    findings
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::parse_file;

    #[test]
    fn flags_scoped_dep_that_exists_publicly() {
        let file = parse_file(
            "package.json",
            r#"{"dependencies": {"@types/node": "^20.0.0"}}"#,
        )
        .unwrap();
        let findings = detect_with_lookup(&[file], |dep| {
            if dep == "@types/node" {
                Ok(Some(true))
            } else {
                Ok(Some(false))
            }
        });
        assert!(
            findings.iter().any(|f| f.message.contains("@types/node")),
            "expected a dependency-confusion finding for a publicly-resolving scoped package"
        );
    }

    #[test]
    fn ignores_unscoped_deps() {
        let file = parse_file("package.json", r#"{"dependencies": {"lodash": "^4.0.0"}}"#).unwrap();
        assert!(
            detect_with_lookup(&[file], |_| { panic!("unscoped package reached registry") })
                .is_empty()
        );
    }

    #[test]
    fn lookup_error_emits_unverified_info() {
        let file = parse_file(
            "package.json",
            r#"{"dependencies": {"@acme/internal": "^1.0.0"}}"#,
        )
        .unwrap();
        let findings = detect_with_lookup(&[file], |_| anyhow::bail!("registry timeout"));
        assert_eq!(findings.len(), 1, "{findings:?}");
        let finding = &findings[0];
        assert_eq!(finding.detector, "dependency-confusion");
        assert_eq!(finding.severity, "info");
        assert!(
            finding
                .message
                .contains("could not be verified against the public npm registry"),
            "{}",
            finding.message
        );
        assert!(
            finding.message.contains("@acme/internal"),
            "{}",
            finding.message
        );
    }

    #[test]
    fn lookup_not_found_is_safe_no_finding() {
        // Ok(None): genuinely absent / unclassified absence — no public squatter confirmed.
        let file = parse_file(
            "package.json",
            r#"{"dependencies": {"@acme/internal": "^1.0.0"}}"#,
        )
        .unwrap();
        let findings = detect_with_lookup(&[file], |_| Ok(None));
        assert!(
            findings.is_empty(),
            "Ok(None) should be safe for dependency-confusion: {findings:?}"
        );
    }

    #[test]
    fn lookup_definitely_absent_is_safe_no_finding() {
        let file = parse_file(
            "package.json",
            r#"{"dependencies": {"@acme/internal": "^1.0.0"}}"#,
        )
        .unwrap();
        let findings = detect_with_lookup(&[file], |_| Ok(Some(false)));
        assert!(
            findings.is_empty(),
            "Ok(Some(false)) should be safe for dependency-confusion: {findings:?}"
        );
    }

    #[test]
    fn healthy_lookup_with_conflict_still_warns() {
        let file = parse_file(
            "package.json",
            r#"{"dependencies": {"@acme/internal": "^1.0.0"}}"#,
        )
        .unwrap();
        let findings = detect_with_lookup(&[file], |_| Ok(Some(true)));
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert_eq!(findings[0].severity, "warning");
        assert_eq!(findings[0].detector, "dependency-confusion");
        assert!(findings[0].message.contains("@acme/internal"));
    }
}
