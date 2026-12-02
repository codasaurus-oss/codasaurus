-- GitHub OAuth sign-in reuses a workspace by its upstream organization id.
-- Existing organizations have no GitHub identity, so the column stays nullable.
ALTER TABLE organizations ADD COLUMN github_org_id BIGINT UNIQUE;
