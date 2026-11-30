use crate::detectors::Finding;
use crate::parser::ParsedFile;
use crate::registry;
use std::collections::HashSet;

static COPYLEFT_KEYWORDS: &[&str] = &[
    "GPL",
    "GPL-2",
    "GPL-3",
    "AGPL",
    "LGPL",
    "MPL",
    "EUPL",
    "CC-BY-NC",
    "Proprietary",
    "GNU",
];

pub fn detect(parsed_files: &[ParsedFile]) -> Vec<Finding> {
    detect_with_lookup(parsed_files, |registry, dep| {
        registry::get_metadata(registry, dep)
    })
}

fn detect_with_lookup(
    parsed_files: &[ParsedFile],
    mut lookup: impl FnMut(&str, &str) -> anyhow::Result<Option<registry::Metadata>>,
) -> Vec<Finding> {
    let mut findings = Vec::new();
    let mut checked = HashSet::new();

    for file in parsed_files {
        let Some((registry, deps)) = registry_for(file) else {
            continue;
        };
        for dep in deps {
            if !checked.insert((registry, dep.clone())) {
                continue;
            }
            check_dep(&mut findings, file, registry, &dep, &mut lookup);
        }
    }

    findings
}

fn registry_for(file: &ParsedFile) -> Option<(&'static str, Vec<String>)> {
    let path = file.path.to_lowercase();
    if path.ends_with("package.json") {
        Some((
            "npm",
            crate::dep_parser::extract_npm_deps(&file.raw_content),
        ))
    } else if path.ends_with("requirements.txt")
        || path.ends_with("setup.py")
        || path.ends_with("setup.cfg")
    {
        Some((
            "pypi",
            crate::dep_parser::extract_requirements_deps(&file.raw_content),
        ))
    } else if path.ends_with("pyproject.toml") {
        Some((
            "pypi",
            crate::dep_parser::extract_pyproject_deps(&file.raw_content),
        ))
    } else if path.ends_with("cargo.toml") {
        Some((
            "crates.io",
            crate::dep_parser::extract_cargo_deps(&file.raw_content),
        ))
    } else {
        None
    }
}

fn check_dep(
    findings: &mut Vec<Finding>,
    file: &ParsedFile,
    registry: &str,
    dep: &str,
    lookup: &mut impl FnMut(&str, &str) -> anyhow::Result<Option<registry::Metadata>>,
) {
    match lookup(registry, dep) {
        Ok(Some(meta)) => {
            if let Some(license) = meta.license {
                if is_copyleft(&license) {
                    findings.push(Finding {
                        detector: "license-drift".to_string(),
                        severity: "warning",
                        file: file.path.clone(),
                        line: 0,
                        column: 0,
                        message: format!(
                            "Dependency `{dep}` declares a copyleft-style license (`{license}`). Review before merging."
                        ),
                        suggestion: Some(
                            "Verify the license is compatible with your project policy."
                                .to_string(),
                        ),
                        evidence: Some(license),
                        codemod: None,
                        confidence: None,
                        judge_rationale: None,
                        reachability: None,
                    });
                }
            } else {
                // Package exists in registry but no license metadata was declared.
                // Absence of metadata is not the same as "license matches policy".
                tracing::warn!(
                    dep,
                    registry,
                    "license metadata missing; license-drift check unverified"
                );
                findings.push(Finding {
                    detector: "license-drift".to_string(),
                    severity: "info",
                    file: file.path.clone(),
                    line: 0,
                    column: 0,
                    message: format!(
                        "Dependency `{dep}` has no license metadata on {registry} — license-drift check skipped."
                    ),
                    suggestion: Some(format!(
                        "Could not verify the license for `{dep}`. Check the package on {registry} manually to confirm it is compatible with your project policy."
                    )),
                    evidence: None,
                    codemod: None,
                    confidence: None,
                    judge_rationale: None,
                    reachability: None,
                });
            }
        }
        // Ok(None): registry responded definitively — package not found / no metadata record.
        // No copyleft license can be flagged; checked and clean for this detector.
        Ok(None) => {}
        Err(e) => {
            tracing::warn!(error = %e, dep, registry, "license metadata lookup failed");
            findings.push(Finding {
                detector: "license-drift".to_string(),
                severity: "info",
                file: file.path.clone(),
                line: 0,
                column: 0,
                message: format!(
                    "Dependency `{dep}` could not be verified on {registry} — license-drift check skipped."
                ),
                suggestion: Some(format!(
                    "Could not verify the license for `{dep}` on {registry}. Check the package manually to confirm it is compatible with your project policy."
                )),
                evidence: None,
                codemod: None,
                confidence: None,
                judge_rationale: None,
                reachability: None,
            });
        }
    }
}

fn is_copyleft(license: &str) -> bool {
    let upper = license.to_ascii_uppercase();
    COPYLEFT_KEYWORDS.iter().any(|kw| upper.contains(kw))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::parse_file;

    #[test]
    fn copyleft_detection() {
        assert!(is_copyleft("GPL-3.0"));
        assert!(is_copyleft("GNU General Public License v2.0"));
        assert!(is_copyleft("AGPL-3.0"));
        assert!(!is_copyleft("MIT"));
        assert!(!is_copyleft("Apache-2.0"));
    }

    fn npm_file() -> ParsedFile {
        parse_file(
            "package.json",
            r#"{"dependencies": {"left-pad": "^1.3.0"}}"#,
        )
        .unwrap()
    }

    #[test]
    fn lookup_error_emits_unverified_info() {
        let findings = detect_with_lookup(&[npm_file()], |_, _| anyhow::bail!("registry timeout"));
        assert_eq!(findings.len(), 1, "{findings:?}");
        let finding = &findings[0];
        assert_eq!(finding.detector, "license-drift");
        assert_eq!(finding.severity, "info");
        assert!(
            finding.message.contains("could not be verified"),
            "{}",
            finding.message
        );
        assert!(finding.message.contains("left-pad"), "{}", finding.message);
    }

    #[test]
    fn lookup_not_found_is_clean_no_finding() {
        // Ok(None): registry responded definitively (package not found / no metadata record).
        // Checked and clean for license-drift — no copyleft license to flag.
        let findings = detect_with_lookup(&[npm_file()], |_, _| Ok(None));
        assert!(
            findings.is_empty(),
            "Ok(None) should be clean for license-drift: {findings:?}"
        );
    }

    #[test]
    fn healthy_lookup_with_copyleft_still_warns() {
        let findings = detect_with_lookup(&[npm_file()], |_, _| {
            Ok(Some(registry::Metadata {
                license: Some("GPL-3.0".to_string()),
            }))
        });
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert_eq!(findings[0].severity, "warning");
        assert_eq!(findings[0].detector, "license-drift");
        assert!(findings[0].message.contains("GPL-3.0"));
    }

    #[test]
    fn missing_license_metadata_emits_unverified_info() {
        // Package exists but no license declared — absence of metadata is not "license matches".
        let findings = detect_with_lookup(&[npm_file()], |_, _| {
            Ok(Some(registry::Metadata { license: None }))
        });
        assert_eq!(findings.len(), 1, "{findings:?}");
        let finding = &findings[0];
        assert_eq!(finding.detector, "license-drift");
        assert_eq!(finding.severity, "info");
        assert!(
            finding.message.contains("no license metadata"),
            "{}",
            finding.message
        );
    }

    #[test]
    fn clean_license_no_finding() {
        let findings = detect_with_lookup(&[npm_file()], |_, _| {
            Ok(Some(registry::Metadata {
                license: Some("MIT".to_string()),
            }))
        });
        assert!(findings.is_empty(), "{findings:?}");
    }
}
