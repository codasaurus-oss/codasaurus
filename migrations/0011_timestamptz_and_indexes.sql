-- Convert legacy text timestamps when upgrading an installation. Fresh schemas
-- already use timestamptz, so each conversion is guarded by the catalog.
DO $$
DECLARE
  item record;
BEGIN
  FOR item IN SELECT * FROM (VALUES
    ('schema_version','applied_at'), ('app_config','updated_at'),
    ('repos','created_at'), ('repos','updated_at'), ('reviews','started_at'),
    ('reviews','completed_at'), ('reviews','created_at'),
    ('findings','created_at'), ('dismissals','created_at'), ('audit_log','created_at'),
    ('users','created_at'), ('sessions','created_at'), ('sessions','expires_at'),
    ('webhook_deliveries','received_at'), ('review_comments','created_at'),
    ('reviewed_commits','created_at'), ('dismissed_findings','dismissed_at'),
    ('learned_rules','created_at'), ('review_jobs','created_at'),
    ('review_jobs','updated_at'), ('agent_events','ts')
  ) AS v(table_name, column_name) LOOP
    IF EXISTS (SELECT 1 FROM information_schema.columns c
      WHERE c.table_schema = current_schema() AND c.table_name = item.table_name
        AND c.column_name = item.column_name AND c.data_type = 'text') THEN
      EXECUTE format('ALTER TABLE %I ALTER COLUMN %I DROP DEFAULT', item.table_name, item.column_name);
      EXECUTE format('ALTER TABLE %I ALTER COLUMN %I TYPE TIMESTAMPTZ USING NULLIF(%I, '''')::timestamptz', item.table_name, item.column_name, item.column_name);
      IF item.column_name NOT IN ('started_at', 'completed_at') THEN
        EXECUTE format('ALTER TABLE %I ALTER COLUMN %I SET DEFAULT NOW()', item.table_name, item.column_name);
      END IF;
    END IF;
  END LOOP;
END $$;
DROP INDEX IF EXISTS idx_reviews_repo;
DROP INDEX IF EXISTS idx_findings_fingerprint;
DROP INDEX IF EXISTS idx_findings_file;
DROP INDEX IF EXISTS idx_dismissed_fingerprint;
DROP INDEX IF EXISTS idx_review_jobs_status_created;
DROP INDEX IF EXISTS idx_review_jobs_status_updated;
DROP INDEX IF EXISTS idx_repos_active;
CREATE INDEX IF NOT EXISTS idx_repos_active ON repos(active) WHERE active = TRUE;
CREATE INDEX IF NOT EXISTS idx_review_jobs_pending_created ON review_jobs(created_at ASC) WHERE status = 'pending';
CREATE INDEX IF NOT EXISTS idx_review_jobs_running_updated ON review_jobs(updated_at ASC) WHERE status = 'running';
CREATE INDEX IF NOT EXISTS idx_review_jobs_finished_updated ON review_jobs(updated_at ASC) WHERE status IN ('done', 'failed');
CREATE INDEX IF NOT EXISTS idx_reviewed_commits_in_progress ON reviewed_commits(created_at ASC) WHERE status = 'in_progress';
ALTER TABLE findings DROP CONSTRAINT IF EXISTS findings_review_id_fkey;
ALTER TABLE findings ADD CONSTRAINT findings_review_id_fkey FOREIGN KEY (review_id) REFERENCES reviews(id) ON DELETE CASCADE;
INSERT INTO schema_version(version) VALUES (11) ON CONFLICT DO NOTHING;
