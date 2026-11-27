CREATE TABLE IF NOT EXISTS pre_merge_check_runs (
  repo_full_name TEXT NOT NULL, pr_number INTEGER NOT NULL, check_name TEXT NOT NULL,
  mode TEXT NOT NULL, status TEXT NOT NULL, reasoning TEXT,
  evaluated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
  PRIMARY KEY(repo_full_name, pr_number, check_name)
);
INSERT INTO schema_version(version) VALUES (20) ON CONFLICT DO NOTHING;
