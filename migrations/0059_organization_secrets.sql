-- Tenant-scoped BYOK storage; values are encrypted at rest, never stored plain.
CREATE TABLE IF NOT EXISTS organization_secrets (
    organization_id uuid NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
    key text NOT NULL,
    value_enc text NOT NULL,
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (organization_id, key)
);
