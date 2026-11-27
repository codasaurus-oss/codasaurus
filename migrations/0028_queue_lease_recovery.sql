UPDATE review_jobs SET leased_until = COALESCE(updated_at, NOW())
WHERE status = 'running' AND leased_until IS NULL;
DROP INDEX IF EXISTS idx_review_jobs_ready;
CREATE INDEX idx_review_jobs_ready ON review_jobs(queue_name, priority, run_at, id)
WHERE status IN ('pending', 'failed');
INSERT INTO schema_version(version) VALUES (28) ON CONFLICT DO NOTHING;
