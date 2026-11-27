ALTER TABLE dismissed_findings ADD COLUMN IF NOT EXISTS repo_full_name TEXT;
ALTER TABLE learned_rules ADD COLUMN IF NOT EXISTS repo_full_name TEXT;
CREATE INDEX IF NOT EXISTS idx_dismissed_repo ON dismissed_findings(repo_full_name);
CREATE INDEX IF NOT EXISTS idx_learned_repo ON learned_rules(repo_full_name);
INSERT INTO schema_version(version) VALUES (14) ON CONFLICT DO NOTHING;
