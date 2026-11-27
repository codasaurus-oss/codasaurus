-- Preserve global surrogate IDs while enforcing same-organization ownership
-- at each edge of the repository -> review -> finding chain.
ALTER TABLE repos ADD CONSTRAINT repos_organization_and_id_key UNIQUE (organization_id, id);
ALTER TABLE reviews ADD CONSTRAINT reviews_organization_and_id_key UNIQUE (organization_id, id);

ALTER TABLE reviews
    DROP CONSTRAINT reviews_repo_id_fkey,
    ADD CONSTRAINT reviews_organization_repo_fkey FOREIGN KEY (organization_id, repo_id)
        REFERENCES repos (organization_id, id);

ALTER TABLE findings
    DROP CONSTRAINT findings_review_id_fkey,
    ADD CONSTRAINT findings_organization_review_fkey FOREIGN KEY (organization_id, review_id)
        REFERENCES reviews (organization_id, id) ON DELETE CASCADE;
