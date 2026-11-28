CREATE TABLE review_policy_revisions (
    organization_id UUID NOT NULL REFERENCES organizations (id) ON DELETE CASCADE,
    fingerprint TEXT NOT NULL CHECK (fingerprint ~ '^[0-9a-f]{64}$'),
    policy JSONB NOT NULL CHECK (jsonb_typeof(policy) = 'object'),
    PRIMARY KEY (organization_id, fingerprint)
);

-- Historical reviews have no recorded revision. Current settings cannot reconstruct it.
ALTER TABLE reviews
    ADD COLUMN policy_revision TEXT,
    ADD CONSTRAINT reviews_organization_policy_revision_fkey
        FOREIGN KEY (organization_id, policy_revision)
        REFERENCES review_policy_revisions (organization_id, fingerprint);
