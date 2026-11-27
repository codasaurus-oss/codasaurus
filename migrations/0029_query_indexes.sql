-- These single-column indexes are strict left-prefix duplicates of the
-- covering list indexes below and add write cost without improving plans.
DROP INDEX IF EXISTS idx_reviews_status;
DROP INDEX IF EXISTS idx_reviews_repo_status;
CREATE INDEX IF NOT EXISTS idx_reviews_status_created ON reviews(status, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_reviews_repo_status_created ON reviews(repo_id, status, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_dismissed_scope_maintainer
  ON dismissed_findings(detector, is_maintainer, COALESCE(repo_full_name, ''));
CREATE INDEX IF NOT EXISTS idx_learned_scope_approved
  ON learned_rules(detector, status, COALESCE(repo_full_name, ''));
INSERT INTO schema_version(version) VALUES (29) ON CONFLICT DO NOTHING;
