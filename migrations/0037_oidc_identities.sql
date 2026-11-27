-- A verified issuer and subject identify a single account. Existing accounts
-- cannot be backfilled from email because historical subjects were not stored.
CREATE TABLE oidc_identities (
    issuer TEXT NOT NULL CHECK (btrim(issuer) <> ''),
    subject TEXT NOT NULL CHECK (btrim(subject) <> ''),
    user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (issuer, subject),
    UNIQUE (user_id, issuer)
);
