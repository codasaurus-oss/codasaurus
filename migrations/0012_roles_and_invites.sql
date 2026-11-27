ALTER TABLE users DROP CONSTRAINT IF EXISTS users_role_check;
UPDATE users SET role = 'owner' WHERE role = 'admin';
UPDATE users SET role = 'viewer' WHERE role NOT IN ('owner', 'maintainer', 'viewer');
ALTER TABLE users ALTER COLUMN role SET DEFAULT 'owner';
ALTER TABLE users ADD CONSTRAINT users_role_check CHECK (role IN ('owner', 'maintainer', 'viewer'));
CREATE TABLE IF NOT EXISTS invites (
  id BIGSERIAL PRIMARY KEY, token_hash TEXT UNIQUE NOT NULL, email TEXT,
  role TEXT NOT NULL CHECK (role IN ('owner', 'maintainer', 'viewer')),
  created_by TEXT NOT NULL, expires_at TIMESTAMPTZ NOT NULL,
  accepted_at TIMESTAMPTZ, created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
CREATE INDEX IF NOT EXISTS idx_invites_pending ON invites(expires_at ASC) WHERE accepted_at IS NULL;
INSERT INTO schema_version(version) VALUES (12) ON CONFLICT DO NOTHING;
