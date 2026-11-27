CREATE TABLE IF NOT EXISTS finding_baseline (
  repo_full_name TEXT NOT NULL, fingerprint TEXT NOT NULL,
  first_seen_at TIMESTAMPTZ NOT NULL DEFAULT NOW(), last_seen_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
  resolved_at TIMESTAMPTZ, PRIMARY KEY(repo_full_name, fingerprint)
);
CREATE INDEX IF NOT EXISTS idx_finding_baseline_repo ON finding_baseline(repo_full_name);
CREATE TABLE IF NOT EXISTS pr_diff_lines (
  repo_full_name TEXT NOT NULL, pr_number BIGINT NOT NULL, file_path TEXT NOT NULL, line INTEGER NOT NULL,
  PRIMARY KEY(repo_full_name, pr_number, file_path, line)
);
CREATE INDEX IF NOT EXISTS idx_pr_diff_lines_lookup ON pr_diff_lines(repo_full_name, pr_number, file_path);
CREATE TABLE IF NOT EXISTS quality_gates (
  repo_full_name TEXT PRIMARY KEY, gate_json TEXT NOT NULL, updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
INSERT INTO schema_version(version) VALUES (17) ON CONFLICT DO NOTHING;
