DELETE FROM findings a USING findings b
WHERE a.fingerprint IS NOT NULL AND a.fingerprint = b.fingerprint
  AND a.review_id = b.review_id AND a.id < b.id;
ALTER TABLE findings DROP CONSTRAINT IF EXISTS findings_fingerprint_key;
CREATE UNIQUE INDEX IF NOT EXISTS idx_findings_review_fingerprint ON findings(review_id, fingerprint);
INSERT INTO schema_version(version) VALUES (26) ON CONFLICT DO NOTHING;
