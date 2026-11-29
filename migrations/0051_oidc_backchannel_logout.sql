ALTER TABLE sessions
    ADD COLUMN oidc_session_id TEXT,
    ADD COLUMN oidc_token_issued_at BIGINT,
    ADD CONSTRAINT sessions_oidc_logout_attribution CHECK (
        (oidc_session_id IS NULL OR oidc_token_issued_at IS NOT NULL)
        AND (oidc_token_issued_at IS NULL OR (oidc_issuer IS NOT NULL AND oidc_token_issued_at > 0))
    );

CREATE INDEX idx_sessions_oidc_sid ON sessions (oidc_issuer, oidc_session_id)
    WHERE oidc_session_id IS NOT NULL;

CREATE TABLE oidc_logout_watermarks (
    issuer TEXT NOT NULL,
    selector TEXT NOT NULL CHECK (selector IN ('sid', 'sub')),
    identifier TEXT NOT NULL,
    revoked_through BIGINT NOT NULL CHECK (revoked_through > 0),
    PRIMARY KEY (issuer, selector, identifier)
);
