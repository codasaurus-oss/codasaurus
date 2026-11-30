use crate::detectors::Finding;
use crate::graph::CodeGraph;
use crate::parser::ParsedFile;
use std::collections::HashMap;

/// Cap files scanned when building word→import edges (O(files × lines × words)).
const MAX_WORD_EDGE_FILES: usize = 64;
/// Cap BFS blast-radius checks per review.
const MAX_BFS_SYMBOLS: usize = 40;
/// Stop expanding BFS once we already know the radius is "large".
const BLAST_EARLY_STOP: usize = 24;
/// Skip full BFS when direct out-degree already exceeds this.
const HIGH_DEGREE_SKIP: usize = 16;

/// Build a per-review code graph (never share across concurrent reviews).
fn build_graph(files: &[ParsedFile]) -> CodeGraph {
    let mut graph = CodeGraph::new();

    for file in files {
        let path = &file.path;

        for (import, package) in crate::detectors::external_imports(file) {
            graph.add_symbol(&package, path, crate::graph::SymbolKind::Import);
            graph.add_symbol(
                &format!("{}::{}", path, import.name),
                path,
                crate::graph::SymbolKind::Variable,
            );
            graph.add_edge(
                &format!("{}::{}", path, import.name),
                &package,
                crate::graph::EdgeKind::Imports,
            );
        }
    }

    let mut seen_edges: std::collections::HashSet<(String, String)> =
        std::collections::HashSet::new();

    let mut word_to_imports: HashMap<&str, Vec<(&str, &str)>> = HashMap::new();
    for file in files.iter().take(MAX_WORD_EDGE_FILES) {
        for import in &file.imports {
            let import_name = import.name.as_str();
            if import_name.len() >= 3
                && import_name.chars().all(|c| c.is_alphanumeric() || c == '_')
            {
                word_to_imports
                    .entry(import_name)
                    .or_default()
                    .push((import_name, file.path.as_str()));
            }
        }
    }

    for file_a in files.iter().take(MAX_WORD_EDGE_FILES) {
        let a_path = file_a.path.as_str();
        for line in &file_a.lines {
            let trimmed = line.content.trim();
            if trimmed.is_empty() || trimmed.starts_with("//") || trimmed.starts_with('#') {
                continue;
            }
            for word in trimmed.split(|c: char| !c.is_alphanumeric() && c != '_') {
                if word.len() < 3 {
                    continue;
                }
                if let Some(matches) = word_to_imports.get(word) {
                    for &(import_name, file_b_path) in matches {
                        if file_b_path == a_path {
                            continue;
                        }
                        let from_sym = format!("{a_path}::{word}");
                        let to_sym = format!("{file_b_path}::{import_name}");
                        let edge_key = (from_sym.clone(), to_sym.clone());
                        if seen_edges.insert(edge_key) {
                            graph.add_symbol(&from_sym, a_path, crate::graph::SymbolKind::Variable);
                            graph.add_symbol(
                                &to_sym,
                                file_b_path,
                                crate::graph::SymbolKind::Variable,
                            );
                            graph.add_edge(&from_sym, &to_sym, crate::graph::EdgeKind::Calls);
                        }
                    }
                }
            }
        }
    }

    graph
}

/// Prefer file-local symbols (path::name) over bare package imports for BFS.
fn is_file_local_symbol(sym: &str) -> bool {
    sym.contains('/') || sym.contains('\\') || sym.contains('.')
}

pub fn detect(parsed_files: &[ParsedFile]) -> Vec<Finding> {
    let mut findings = Vec::new();
    if parsed_files.is_empty() {
        return findings;
    }
    let graph = build_graph(parsed_files);

    let mut bfs_done = 0usize;
    'outer: for (file_path, symbols) in &graph.file_to_nodes {
        for sym in symbols {
            if bfs_done >= MAX_BFS_SYMBOLS {
                break 'outer;
            }
            // Package-name import nodes fan out widely; skip unless file-local.
            if !is_file_local_symbol(sym) {
                continue;
            }

            let degree = graph.out_degree(sym);
            if degree > HIGH_DEGREE_SKIP {
                // Already large enough to surface without a full BFS.
                findings.push(Finding {
                    detector: "graph".to_string(),
                    severity: "info",
                    file: file_path.clone(),
                    line: 0,
                    column: 0,
                    message: format!(
                        "Symbol `{sym}` has a large blast radius ({degree}+ direct dependents)"
                    ),
                    suggestion: Some(
                        "Review callers before changing this symbol; consider feature flags."
                            .into(),
                    ),
                    evidence: None,
                    codemod: None,
                    confidence: None,
                    judge_rationale: None,
                    reachability: None,
                });
                bfs_done += 1;
                continue;
            }

            let affected = graph.blast_radius_capped(sym, 3, BLAST_EARLY_STOP);
            bfs_done += 1;
            if affected.len() > 5 {
                findings.push(Finding {
                    detector: "graph".to_string(),
                    severity: "info",
                    file: file_path.clone(),
                    line: 0,
                    column: 0,
                    message: format!(
                        "Symbol `{sym}` has a large blast radius ({} dependents)",
                        affected.len()
                    ),
                    suggestion: Some(
                        "Review callers before changing this symbol; consider feature flags."
                            .into(),
                    ),
                    evidence: None,
                    codemod: None,
                    confidence: None,
                    judge_rationale: None,
                    reachability: None,
                });
            }
        }
    }

    findings
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::{Import, SourceLine};

    fn file(path: &str, content: &str, imports: &[&str]) -> ParsedFile {
        ParsedFile {
            path: path.into(),
            language: "javascript".into(),
            raw_content: content.into(),
            lines: vec![SourceLine {
                number: 1,
                content: content.into(),
            }],
            imports: imports
                .iter()
                .map(|name| Import {
                    name: (*name).into(),
                    line: 1,
                    column: 0,
                })
                .collect(),
        }
    }

    #[test]
    fn flags_symbol_with_wide_blast_radius() {
        let mut files = vec![file(
            "src/a.js",
            "export const sharedHelper = build();",
            &[],
        )];
        for i in 0..6 {
            files.push(file(
                &format!("src/consumer{i}.js"),
                "import { sharedHelper } from \"./a.js\";",
                &["sharedHelper"],
            ));
        }

        let findings = detect(&files);
        assert!(
            findings.iter().any(|f| f.detector == "graph"
                && f.severity == "info"
                && f.message.contains("blast radius")
                && f.message.contains("src/a.js::sharedHelper")),
            "{findings:?}"
        );
    }

    #[test]
    fn ignores_narrow_change_and_empty_input() {
        let files = [
            file(
                "src/a.js",
                "export const formatDate = (d) => d.toISOString();",
                &["date-fns"],
            ),
            file(
                "src/b.js",
                "import { formatDate } from \"./a.js\";",
                &["formatDate"],
            ),
        ];

        let findings = detect(&files);
        assert!(findings.is_empty(), "{findings:?}");
        assert!(detect(&[]).is_empty());
    }
}
