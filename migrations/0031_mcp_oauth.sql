CREATE TABLE IF NOT EXISTS mcp_oauth_states (
  state TEXT PRIMARY KEY, owner_id BIGINT NOT NULL, server_id TEXT NOT NULL,
  code_verifier TEXT NOT NULL, created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
CREATE TABLE IF NOT EXISTS mcp_oauth_tokens (
  server_id TEXT NOT NULL, owner_id BIGINT NOT NULL, access_token TEXT NOT NULL,
  refresh_token TEXT, expires_at TIMESTAMPTZ, updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
  PRIMARY KEY(server_id, owner_id)
);
INSERT INTO schema_version(version) VALUES (31) ON CONFLICT DO NOTHING;
