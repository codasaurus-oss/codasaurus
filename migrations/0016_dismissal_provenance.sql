ALTER TABLE dismissed_findings ADD COLUMN IF NOT EXISTS pr_number BIGINT;
ALTER TABLE dismissed_findings ADD COLUMN IF NOT EXISTS dismissed_by TEXT;
ALTER TABLE dismissed_findings ADD COLUMN IF NOT EXISTS is_maintainer BOOLEAN NOT NULL DEFAULT FALSE;
CREATE INDEX IF NOT EXISTS idx_dismissed_detector_pr ON dismissed_findings(detector, pr_number);
INSERT INTO schema_version(version) VALUES (16) ON CONFLICT DO NOTHING;
