CREATE INDEX IF NOT EXISTS idx_dismissed_findings_scope
  ON dismissed_findings((COALESCE(repo_full_name, '')), detector);
CREATE INDEX IF NOT EXISTS idx_learned_rules_scope
  ON learned_rules((COALESCE(repo_full_name, '')), status, detector);
INSERT INTO schema_version(version) VALUES (24) ON CONFLICT DO NOTHING;
