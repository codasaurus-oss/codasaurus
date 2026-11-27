CREATE TABLE IF NOT EXISTS repo_symbols (
  repo_full_name TEXT NOT NULL, file_path TEXT NOT NULL, symbol_name TEXT NOT NULL,
  kind TEXT NOT NULL, signature TEXT, line INTEGER,
  PRIMARY KEY(repo_full_name, file_path, symbol_name, line)
);
CREATE INDEX IF NOT EXISTS idx_repo_symbols_lookup ON repo_symbols(repo_full_name, file_path);
CREATE INDEX IF NOT EXISTS idx_repo_symbols_name ON repo_symbols(repo_full_name, symbol_name);
CREATE TABLE IF NOT EXISTS repo_edges (
  repo_full_name TEXT NOT NULL, from_symbol TEXT NOT NULL, to_symbol TEXT NOT NULL, edge_kind TEXT NOT NULL,
  PRIMARY KEY(repo_full_name, from_symbol, to_symbol, edge_kind)
);
CREATE INDEX IF NOT EXISTS idx_repo_edges_lookup ON repo_edges(repo_full_name, from_symbol);
CREATE INDEX IF NOT EXISTS idx_repo_edges_target ON repo_edges(repo_full_name, to_symbol);
CREATE TABLE IF NOT EXISTS index_status (
  repo_full_name TEXT PRIMARY KEY, status TEXT NOT NULL, built_at TIMESTAMPTZ, error TEXT
);
INSERT INTO schema_version(version) VALUES (19) ON CONFLICT DO NOTHING;
