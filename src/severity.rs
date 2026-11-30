//! Canonical severity tiers shared by review boundaries and rendering.

/// Parse a severity label from an external producer into the canonical tiers.
/// `critical` folds into `blocking` because llm/schema.rs defines it as
/// "merge-blocking production risk" and provenance.rs already rewrites Tier-1
/// `blocking` into `critical` for display — the same tier, not a fourth.
/// Unknown values return `None` so callers keep their own historical behaviour.
pub(crate) fn parse_external_severity(raw: &str) -> Option<&'static str> {
    match raw.to_ascii_lowercase().as_str() {
        "critical" | "blocking" => Some("blocking"),
        "warning" => Some("warning"),
        "info" => Some("info"),
        other => {
            tracing::warn!(severity = other, "unknown external severity");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_external_severity_maps_critical_to_blocking_and_normalizes_case() {
        assert_eq!(parse_external_severity("critical"), Some("blocking"));
        assert_eq!(parse_external_severity("CRITICAL"), Some("blocking"));
        assert_eq!(parse_external_severity("Critical"), Some("blocking"));
        assert_eq!(parse_external_severity("blocking"), Some("blocking"));
        assert_eq!(parse_external_severity("warning"), Some("warning"));
        assert_eq!(parse_external_severity("info"), Some("info"));
        assert_eq!(parse_external_severity("nonsense"), None);
    }
}
