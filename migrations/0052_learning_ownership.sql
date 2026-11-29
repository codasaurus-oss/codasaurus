ALTER TABLE dismissed_findings
    DROP CONSTRAINT legacy_bootstrap_organization,
    ALTER COLUMN organization_id DROP DEFAULT,
    DROP CONSTRAINT dismissed_findings_pkey,
    ADD PRIMARY KEY (organization_id, repo_full_name, fingerprint);

ALTER TABLE learned_rules
    DROP CONSTRAINT legacy_bootstrap_organization,
    ALTER COLUMN organization_id DROP DEFAULT,
    DROP CONSTRAINT learned_rules_pkey,
    ADD PRIMARY KEY (organization_id, id);

DROP INDEX idx_dismissed_detector;
DROP INDEX idx_dismissed_repo;
DROP INDEX idx_dismissed_detector_pr;
DROP INDEX idx_dismissed_findings_scope;
DROP INDEX idx_dismissed_scope_maintainer;
CREATE INDEX idx_dismissed_workspace_scope
    ON dismissed_findings (organization_id, repo_full_name, detector);
CREATE INDEX idx_dismissed_workspace_recent
    ON dismissed_findings (organization_id, dismissed_at DESC);

DROP INDEX idx_learned_detector;
DROP INDEX idx_learned_repo;
DROP INDEX idx_learned_rules_scope;
DROP INDEX idx_learned_scope_approved;
CREATE INDEX idx_learned_workspace_recent
    ON learned_rules (organization_id, created_at DESC);
CREATE INDEX idx_learned_workspace_approved_scope
    ON learned_rules (organization_id, (COALESCE(repo_full_name, '')), detector)
    WHERE status = 'approved';
