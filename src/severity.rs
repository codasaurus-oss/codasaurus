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

/// Higher = MORE SEVERE: blocking 3, warning 2, info 1, unknown 1 (the historical lowest-tier
/// fallback). Sort with `std::cmp::Reverse(severity_rank(..))` to put blocking first.
pub(crate) fn severity_rank(severity: &str) -> u8 {
    match severity {
        "blocking" => 3,
        "warning" => 2,
        _ => 1,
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

    #[test]
    fn severity_rank_maps_higher_to_more_severe() {
        assert_eq!(severity_rank("blocking"), 3);
        assert_eq!(severity_rank("warning"), 2);
        assert_eq!(severity_rank("info"), 1);
        assert_eq!(severity_rank("unknown"), 1);

        let mut tiers = vec!["info", "blocking", "warning"];
        tiers.sort_by_key(|s| std::cmp::Reverse(severity_rank(s)));
        assert_eq!(tiers, vec!["blocking", "warning", "info"]);
    }
}
