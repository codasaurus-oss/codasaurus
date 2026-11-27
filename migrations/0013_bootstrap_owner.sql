ALTER TABLE users ADD COLUMN IF NOT EXISTS is_bootstrap BOOLEAN NOT NULL DEFAULT FALSE;
UPDATE users SET is_bootstrap = TRUE
WHERE id = (SELECT id FROM users WHERE role IN ('owner', 'admin') ORDER BY created_at, id LIMIT 1)
  AND NOT EXISTS (SELECT 1 FROM users WHERE is_bootstrap = TRUE);
INSERT INTO schema_version(version) VALUES (13) ON CONFLICT DO NOTHING;
