CREATE TABLE organization_review_defaults (
    organization_id UUID PRIMARY KEY REFERENCES organizations (id) ON DELETE CASCADE,
    strictness TEXT CHECK (strictness IN ('lenient', 'balanced', 'strict', 'nitpick')),
    revision BIGINT NOT NULL DEFAULT 1 CHECK (revision > 0)
);

-- Preserve the former parser's aliases and balanced fallback, including blank stored values.
WITH legacy_profile AS (
    SELECT lower(regexp_replace(value, '^[[:space:]]+|[[:space:]]+$', '', 'g')) AS profile
    FROM app_config
    WHERE key = 'review_strictness'
)
INSERT INTO organization_review_defaults (organization_id, strictness)
SELECT '00000000-0000-4000-8000-000000000001',
       CASE
           WHEN profile IN ('lenient', 'quiet', 'minimal') THEN 'lenient'
           WHEN profile = 'strict' THEN 'strict'
           WHEN profile IN ('nitpick', 'pedantic', 'noisy') THEN 'nitpick'
           ELSE 'balanced'
       END
FROM legacy_profile;

DELETE FROM app_config WHERE key = 'review_strictness';
