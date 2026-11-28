ALTER TABLE review_jobs
    DROP CONSTRAINT review_jobs_status_check,
    ADD CONSTRAINT review_jobs_status_check
        CHECK (status IN ('pending', 'running', 'done', 'failed', 'dead', 'superseded'));

DROP INDEX idx_review_jobs_finished_updated;
CREATE INDEX idx_review_jobs_finished_updated
    ON review_jobs (updated_at) WHERE status IN ('done', 'failed', 'superseded');
