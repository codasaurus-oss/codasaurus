ALTER TABLE review_comments
    DROP CONSTRAINT legacy_bootstrap_organization,
    DROP CONSTRAINT review_comments_pkey,
    ADD PRIMARY KEY (organization_id, repo_pr);

ALTER TABLE reviewed_commits
    DROP CONSTRAINT legacy_bootstrap_organization,
    DROP CONSTRAINT reviewed_commits_pkey,
    ADD PRIMARY KEY (organization_id, repo_pr);
