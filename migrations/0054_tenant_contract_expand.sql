-- Expand-only step of the tenant contract. No writer is changed yet.
ALTER TABLE review_github_checks
    ADD COLUMN organization_id UUID REFERENCES organizations(id);

-- One-time state for a verified installation claim.
CREATE TABLE installation_claim_tokens (
    token           TEXT PRIMARY KEY,
    organization_id UUID NOT NULL REFERENCES organizations(id),
    requested_by    BIGINT NOT NULL REFERENCES users(id),
    expires_at      TIMESTAMPTZ NOT NULL,
    consumed_at     TIMESTAMPTZ,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
CREATE INDEX idx_installation_claim_tokens_org
    ON installation_claim_tokens (organization_id, created_at DESC);

-- Global tombstone for installations nobody claimed. Prevents a late provider
-- event from reviving a removed installation without inventing a fake owner.
CREATE TABLE installation_tombstones (
    installation_id BIGINT PRIMARY KEY,
    status          TEXT NOT NULL CHECK (status IN ('suspended', 'removed')),
    recorded_at     TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

-- Tenant settings split from the platform-only app_config.
CREATE TABLE organization_config (
    organization_id UUID NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
    key             TEXT NOT NULL,
    value           TEXT NOT NULL,
    PRIMARY KEY (organization_id, key)
);
