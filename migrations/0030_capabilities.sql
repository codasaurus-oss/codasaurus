ALTER TABLE users ADD COLUMN IF NOT EXISTS capabilities TEXT NOT NULL DEFAULT '[]';
ALTER TABLE invites ADD COLUMN IF NOT EXISTS capabilities TEXT NOT NULL DEFAULT '[]';
UPDATE users SET capabilities = CASE role
  WHEN 'viewer' THEN '["repos:read","reviews:read"]'
  WHEN 'maintainer' THEN '["repos:read","repos:write","reviews:read","reviews:write","settings:read","mcp:write","tickets:write"]'
  ELSE '["*"]' END WHERE capabilities = '[]';
UPDATE invites SET capabilities = CASE role
  WHEN 'viewer' THEN '["repos:read","reviews:read"]'
  WHEN 'maintainer' THEN '["repos:read","repos:write","reviews:read","reviews:write","settings:read","mcp:write","tickets:write"]'
  ELSE '["*"]' END WHERE capabilities = '[]';
INSERT INTO schema_version(version) VALUES (30) ON CONFLICT DO NOTHING;
