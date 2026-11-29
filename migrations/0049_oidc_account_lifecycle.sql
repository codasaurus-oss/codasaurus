-- Keep provider events independently of enrollment. A termination can arrive
-- before the first sign-in, or out of order with later changes.
CREATE TABLE oidc_account_lifecycle (
    issuer TEXT NOT NULL,
    subject TEXT NOT NULL,
    sequence BIGINT NOT NULL CHECK (sequence > 0),
    status TEXT NOT NULL CHECK (status IN ('active', 'inactive', 'removed')),
    PRIMARY KEY (issuer, subject)
);

ALTER TABLE sessions
    ADD COLUMN oidc_issuer TEXT,
    ADD COLUMN oidc_subject TEXT,
    ADD CONSTRAINT sessions_oidc_identity_fkey
        FOREIGN KEY (oidc_issuer, oidc_subject)
        REFERENCES oidc_identities (issuer, subject) MATCH FULL ON DELETE CASCADE;

CREATE INDEX idx_sessions_oidc_identity ON sessions (oidc_issuer, oidc_subject)
    WHERE oidc_issuer IS NOT NULL;
