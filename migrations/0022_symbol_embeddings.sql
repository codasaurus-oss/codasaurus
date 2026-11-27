DO $$
BEGIN
  CREATE EXTENSION IF NOT EXISTS vector;
EXCEPTION WHEN OTHERS THEN
  RAISE NOTICE 'pgvector unavailable; semantic embeddings disabled';
END $$;
DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_type WHERE typname = 'vector') THEN
    CREATE TABLE IF NOT EXISTS repo_symbol_embeddings (
      id BIGSERIAL PRIMARY KEY, repo_full_name TEXT NOT NULL, file_path TEXT NOT NULL,
      symbol_name TEXT NOT NULL, line INTEGER NOT NULL, content_hash TEXT NOT NULL,
      embedding vector(1536) NOT NULL, model TEXT NOT NULL,
      created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
      UNIQUE(repo_full_name, file_path, symbol_name, line)
    );
    CREATE INDEX IF NOT EXISTS idx_repo_symbol_embeddings_ivfflat
      ON repo_symbol_embeddings USING ivfflat (embedding vector_cosine_ops) WITH (lists = 100);
  END IF;
END $$;
INSERT INTO schema_version(version) VALUES (22) ON CONFLICT DO NOTHING;
