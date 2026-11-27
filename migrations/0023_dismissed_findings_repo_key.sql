UPDATE dismissed_findings SET repo_full_name = '' WHERE repo_full_name IS NULL;
ALTER TABLE dismissed_findings ALTER COLUMN repo_full_name SET DEFAULT '';
ALTER TABLE dismissed_findings ALTER COLUMN repo_full_name SET NOT NULL;
DELETE FROM dismissed_findings a USING dismissed_findings b
WHERE a.fingerprint = b.fingerprint AND a.repo_full_name = b.repo_full_name AND a.ctid < b.ctid;
ALTER TABLE dismissed_findings DROP CONSTRAINT IF EXISTS dismissed_findings_pkey;
ALTER TABLE dismissed_findings ADD PRIMARY KEY(repo_full_name, fingerprint);
INSERT INTO schema_version(version) VALUES (23) ON CONFLICT DO NOTHING;
