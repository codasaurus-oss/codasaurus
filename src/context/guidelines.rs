use std::path::PathBuf;

use crate::context::rules::{parse_guidelines_md, ExtractedRule};

/// A discovered contribution guideline file.
#[derive(Debug, Clone)]
pub struct GuidelineFile {
    pub path: PathBuf,
    /// Label describing the source ("CONTRIBUTING.md", "AGENTS.md", "config", etc.)
    pub source: String,
    pub content: String,
    pub rules: Vec<ExtractedRule>,
}

impl GuidelineFile {
    /// Build a guideline file from in-memory content (GitHub Contents API / tests).
    pub fn from_content(path: impl Into<PathBuf>, source: &str, content: String) -> Option<Self> {
        if content.trim().is_empty() {
            return None;
        }
        let rules = parse_guidelines_md(&content);
        Some(Self {
            path: path.into(),
            source: source.to_string(),
            content,
            rules,
        })
    }
}
