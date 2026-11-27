CREATE INDEX IF NOT EXISTS idx_invites_email_pending ON invites(lower(email)) WHERE accepted_at IS NULL;
INSERT INTO schema_version(version) VALUES (15) ON CONFLICT DO NOTHING;
