-- Contract step: a checkpoint is owned by the same organization as its review.
ALTER TABLE review_github_checks ALTER COLUMN organization_id SET NOT NULL;

ALTER TABLE review_github_checks DROP CONSTRAINT IF EXISTS review_github_checks_pkey;
ALTER TABLE review_github_checks
    ADD PRIMARY KEY (organization_id, review_id),
    ADD CONSTRAINT review_github_checks_organization_review_fkey
        FOREIGN KEY (organization_id, review_id)
        REFERENCES reviews (organization_id, id) ON DELETE CASCADE;
