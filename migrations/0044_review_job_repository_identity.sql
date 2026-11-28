ALTER TABLE review_jobs
    ADD COLUMN repository_id BIGINT,
    ADD CONSTRAINT review_jobs_organization_repository_fkey
        FOREIGN KEY (organization_id, repository_id)
        REFERENCES repos (organization_id, id) ON DELETE CASCADE;

-- Old jobs retain their name-based key. A name alone cannot prove which
-- repository an old delivery referred to.
DROP INDEX idx_review_jobs_repo_pr_sha;
CREATE UNIQUE INDEX idx_review_jobs_repo_pr_sha ON review_jobs (
    organization_id,
    (COALESCE('id:' || repository_id::text, 'name:' || repo)),
    pr_number,
    head_sha
);

CREATE INDEX idx_review_jobs_repository_id
    ON review_jobs (repository_id) WHERE repository_id IS NOT NULL;
