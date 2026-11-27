//! Tier-1, deterministic review detectors.
//!
//! Detectors consume parsed files and return findings. They should not depend
//! on HTTP handlers or mutate durable application state; provider lookups are
//! isolated behind the registry boundary.

use crate::config::Config;
use crate::learning::store::LearningStore;
use crate::parser::ParsedFile;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

pub(crate) mod dependency_confusion;
pub(crate) mod dependency_vulns;
pub(crate) mod graph;
pub(crate) mod guidelines;
pub(crate) mod hallucinated_imports;
pub(crate) mod iac;
pub(crate) mod license_drift;
pub(crate) mod lockfile_drift;
pub(crate) mod phantom_deps;
pub(crate) mod risky_patterns;
pub(crate) mod sarif;
pub(crate) mod secret_verify;
pub(crate) mod security;
pub(crate) mod slop;
pub(crate) mod stale_api;
pub(crate) mod style;
pub(crate) mod test_coverage;
pub(crate) mod vulnerabilities;

/// Cached LearningStore — opened once and reused against the shared Postgres pool.
static LEARNING_STORE: LazyLock<Mutex<Option<LearningStore>>> = LazyLock::new(|| Mutex::new(None));

/// A detector's canonical name and whether it is security-class.
pub struct DetectorInfo {
    pub name: &'static str,
    /// Security-class detectors never auto-suppress from crowd/unauthenticated
    /// signals — they require an authenticated maintainer dismissal.
    pub security: bool,
}

/// Every detector name the detectors actually emit, with its class.
///
/// Single source of truth. The feedback miner used to keep a private copy that
/// had drifted: it listed `slop` (emitted name is `slop-detection`) and `policy`
/// (never existed), and was missing eight real detectors — so mined feedback for
/// those silently did nothing.
pub const DETECTOR_REGISTRY: &[DetectorInfo] = &[
    DetectorInfo {
        name: "boilerplate",
        security: false,
    },
    DetectorInfo {
        name: "dependency-confusion",
        security: true,
    },
    DetectorInfo {
        name: "dependency-vulns",
        security: true,
    },
    DetectorInfo {
        name: "graph",
        security: false,
    },
    DetectorInfo {
        name: "guidelines",
        security: false,
    },
    DetectorInfo {
        name: "hallucinated-imports",
        security: true,
    },
    DetectorInfo {
        name: "iac",
        security: true,
    },
    DetectorInfo {
        name: "license-drift",
        security: false,
    },
    DetectorInfo {
        name: "lockfile-drift",
        security: true,
    },
    DetectorInfo {
        name: "over-engineering",
        security: false,
    },
    DetectorInfo {
        name: "phantom-deps",
        security: true,
    },
    DetectorInfo {
        name: "risky-patterns",
        security: true,
    },
    DetectorInfo {
        name: "secrets",
        security: true,
    },
    DetectorInfo {
        name: "slop-detection",
        security: false,
    },
    DetectorInfo {
        name: "stale-api",
        security: false,
    },
    DetectorInfo {
        name: "test-coverage",
        security: false,
    },
    DetectorInfo {
        name: "todo-leaks",
        security: false,
    },
    DetectorInfo {
        name: "vulnerabilities",
        security: true,
    },
];

/// A single finding from a detector
#[derive(Debug, Clone, Serialize)]
pub struct Finding {
    /// Detector name (e.g. "hallucinated-imports")
    pub detector: String,

    /// Severity: "blocking", "warning", "info"
    pub severity: &'static str,

    /// File path
    pub file: String,

    /// Line number (0 if N/A)
    pub line: usize,

    /// Column number (0 if N/A)
    pub column: usize,

    /// Human-readable message
    pub message: String,

    /// Suggested fix
    pub suggestion: Option<String>,

    /// Evidence / context snippet
    pub evidence: Option<String>,

    /// Auto-fix codemod suggestion — a code snippet to replace the issue
    #[serde(default)]
    pub codemod: Option<String>,

    /// Confidence 0-5 that the finding is a real problem (5 = certain).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<u8>,

    /// Judge rationale when an LLM judge scored this finding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub judge_rationale: Option<String>,

    /// OSV reachability: "reachable" (imported in changed code),
    /// "imported" (in repo source), or "manifest_only" (lockfile only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reachability: Option<String>,
}

impl Finding {
    /// Length of a full fingerprint: SHA-256 as hex.
    ///
    /// The dismissal prefix lookup keys off this, so it must move with the hash.
    pub const FINGERPRINT_LEN: usize = 64;

    /// Stable fingerprint for deduplication and dismissal tracking.
    pub fn fingerprint(&self) -> String {
        let mut hasher = Sha256::new();
        hasher.update(self.detector.as_bytes());
        hasher.update(self.file.as_bytes());
        hasher.update(self.line.to_le_bytes());
        hasher.update(self.message.as_bytes());
        hex::encode(hasher.finalize())
    }
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct Findings {
    pub findings: Vec<Finding>,
}

impl Findings {
    pub fn new() -> Self {
        Self {
            findings: Vec::new(),
        }
    }

    pub fn extend(&mut self, findings: Vec<Finding>) {
        // Drift guard: the miner and the security classifier key off
        // DETECTOR_REGISTRY, so a detector emitting an unregistered name would
        // silently opt out of both. Detector unit tests run this in debug.
        debug_assert!(
            findings
                .iter()
                .all(|f| DETECTOR_REGISTRY.iter().any(|d| d.name == f.detector)),
            "detector emitted a name missing from DETECTOR_REGISTRY"
        );
        self.findings.extend(findings);
    }

    pub fn is_empty(&self) -> bool {
        self.findings.is_empty()
    }

    pub fn has_blocking(&self) -> bool {
        self.findings.iter().any(|f| f.severity == "blocking")
    }

    pub fn count_by_severity(&self) -> HashMap<&'static str, usize> {
        let mut counts = HashMap::new();
        for f in &self.findings {
            *counts.entry(f.severity).or_insert(0) += 1;
        }
        counts
    }
}

pub fn run_all(parsed_files: &[ParsedFile], config: &Config, repo: Option<&str>) -> Findings {
    let mut all = Findings::new();

    std::thread::scope(|s| {
        let mut handles = Vec::new();

        if config.checks.hallucinated_imports {
            handles.push(s.spawn(|| hallucinated_imports::detect(parsed_files)));
        }

        if config.checks.phantom_deps {
            handles.push(s.spawn(|| phantom_deps::detect(parsed_files)));
        }

        if config.checks.lockfile_drift {
            handles.push(s.spawn(|| lockfile_drift::detect(parsed_files)));
        }

        if config.checks.license_drift {
            handles.push(s.spawn(|| license_drift::detect(parsed_files)));
        }

        if config.checks.secrets {
            handles.push(s.spawn(|| security::detect_secrets(parsed_files)));
        }

        if config.checks.todo_leaks {
            handles.push(s.spawn(|| security::detect_todos(parsed_files)));
        }

        if config.checks.over_engineering {
            handles.push(s.spawn(|| style::detect_over_engineering(parsed_files)));
        }

        if config.checks.boilerplate {
            handles.push(s.spawn(|| style::detect_boilerplate(parsed_files)));
        }

        if config.checks.vulnerabilities {
            let reachability = config.reachability.enabled;
            handles.push(s.spawn(move || vulnerabilities::detect(parsed_files, reachability)));
        }

        if config.checks.stale_api {
            handles.push(s.spawn(|| stale_api::detect(parsed_files)));
        }

        if config.checks.risky_patterns {
            handles.push(s.spawn(|| risky_patterns::detect(parsed_files)));
        }

        if config.checks.graph {
            handles.push(s.spawn(|| graph::detect(parsed_files)));
        }

        if config.checks.iac {
            handles.push(s.spawn(|| iac::detect(parsed_files)));
        }

        if config.checks.test_coverage {
            handles.push(s.spawn(|| test_coverage::detect(parsed_files)));
        }

        if config.checks.dependency_confusion {
            handles.push(s.spawn(|| dependency_confusion::detect(parsed_files)));
        }

        for handle in handles {
            match handle.join() {
                Ok(findings) => all.extend(findings),
                Err(payload) => std::panic::resume_unwind(payload),
            }
        }
    });

    // Guidelines run via detect_remote on the bot path (GitHub Contents), not local git.

    // Prefer shared app DB pool so dismissals stick across replicas.
    let store = match LEARNING_STORE.lock() {
        Ok(mut guard) => {
            if guard.is_none() {
                if let Some(pool) = crate::bot::CONFIG_POOL.get() {
                    *guard = Some(LearningStore::from_pool(pool));
                }
            }
            guard.clone()
        }
        Err(e) => {
            eprintln!(
                "Warning: LEARNING_STORE mutex poisoned: {e}; returning all unfiltered findings"
            );
            None
        }
    };

    if let Some(store) = store {
        match store.filter_findings(&all.findings, repo) {
            Ok(filtered) => return Findings { findings: filtered },
            Err(e) => {
                eprintln!("Warning: learning store filter_findings failed: {e}; returning all unfiltered findings");
            }
        }
    }

    all
}

/// Precomputed exclude pattern (lowercased + directory path variants).
#[derive(Debug, Clone)]
pub struct PreparedExclude {
    /// Trimmed lowercase pattern as configured (e.g. `dist/`, `*.lock`).
    pub pattern: String,
    /// For directory patterns: `/{dir}/` for contains checks.
    pub dir_contains: Option<String>,
    /// For directory patterns: `/{dir}` for ends-with checks.
    pub dir_ends: Option<String>,
}

/// Check if a file path matches any of the exclusion patterns.
/// Supports glob-style wildcards (`*.lock`), directory prefixes (`dist/`),
/// and direct filename/path matches.
pub fn is_excluded(path: &str, patterns: &[String]) -> bool {
    let prepared = prepare_exclude_patterns(patterns);
    is_excluded_prepared(path, &prepared)
}

/// Lowercase/trim exclusion patterns once for hot loops (many files per PR).
/// Precomputes `/{dir}/` and `/{dir}` forms so matching does not allocate per path.
pub fn prepare_exclude_patterns(patterns: &[String]) -> Vec<PreparedExclude> {
    patterns
        .iter()
        .filter_map(|p| {
            let pattern = p.trim().to_lowercase();
            if pattern.is_empty() {
                return None;
            }
            let (dir_contains, dir_ends) = if pattern.ends_with('/') {
                let dir = &pattern[..pattern.len() - 1];
                (Some(format!("/{dir}/")), Some(format!("/{dir}")))
            } else {
                (None, None)
            };
            Some(PreparedExclude {
                pattern,
                dir_contains,
                dir_ends,
            })
        })
        .collect()
}

/// Like [`is_excluded`] but expects patterns from [`prepare_exclude_patterns`].
pub fn is_excluded_prepared(path: &str, patterns: &[PreparedExclude]) -> bool {
    let path_lower = path.to_lowercase();
    patterns.iter().any(|p| {
        if path_lower.ends_with(&p.pattern) {
            return true;
        }
        if let Some(ext) = p.pattern.strip_prefix('*') {
            if path_lower.ends_with(ext) {
                return true;
            }
        }
        if let (Some(ref contains), Some(ref ends)) = (&p.dir_contains, &p.dir_ends) {
            if path_lower.starts_with(&p.pattern) {
                return true;
            }
            if path_lower.contains(contains) {
                return true;
            }
            if path_lower.ends_with(ends) {
                return true;
            }
        }
        false
    })
}

/// Golden detector regression fixtures intentionally contain secrets/todos.
pub fn is_golden_fixture_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase().replace('\\', "/");
    lower.contains("/fixtures/golden/")
        || lower.starts_with("golden/")
        || (lower.contains("/golden/") && lower.contains("/input."))
}

/// Integration tests and golden fixtures use workspace crates and intentional samples.
pub fn is_test_or_fixture_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase().replace('\\', "/");
    is_golden_fixture_path(path)
        || lower.starts_with("tests/")
        || lower.contains("/tests/")
        || lower.contains("_test.")
        || lower.contains(".spec.")
        || lower.contains("_spec.")
}

pub(crate) fn registry_for_language(language: &str) -> Option<&'static str> {
    match language {
        "javascript" | "typescript" | "tsx" | "jsx" => Some("npm"),
        "python" => Some("pypi"),
        "rust" => Some("crates.io"),
        "go" => Some("go"),
        _ => None,
    }
}

/// Extract the registry package or module name from an import statement.
pub(crate) fn extract_package_name(import: &str, language: &str) -> Option<String> {
    let trimmed = import.trim();
    if trimmed.is_empty() {
        return None;
    }

    let trimmed = trimmed.strip_prefix("use ").unwrap_or(trimmed).trim();
    let trimmed = trimmed.strip_prefix("::").unwrap_or(trimmed);
    if trimmed.starts_with('.') || trimmed.starts_with('/') {
        return None;
    }

    if language == "go" {
        return Some(trimmed.to_string());
    }
    if language == "python" {
        return trimmed
            .split('.')
            .next()
            .filter(|name| !name.is_empty())
            .map(str::to_string);
    }

    // Rust relative paths reference items within the current crate.
    if trimmed.starts_with("self::")
        || trimmed.starts_with("crate::")
        || trimmed.starts_with("super::")
    {
        return None;
    }

    if trimmed.starts_with('@') {
        let mut parts = trimmed.splitn(3, '/');
        let scope = parts.next()?;
        if let Some(package) = parts.next() {
            return Some(format!("{scope}/{package}"));
        }
    }

    if trimmed.contains("::") {
        return trimmed.split("::").next().map(str::to_string);
    }

    trimmed.split('/').next().map(str::to_string)
}

pub(crate) fn external_imports(
    file: &ParsedFile,
) -> impl Iterator<Item = (&crate::parser::Import, String)> + '_ {
    file.imports.iter().filter_map(|import| {
        let package = extract_package_name(&import.name, &file.language)?;
        Some((import, package))
    })
}
