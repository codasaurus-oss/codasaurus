ALTER TABLE repo_symbols
    DROP CONSTRAINT legacy_bootstrap_organization,
    ALTER COLUMN organization_id DROP DEFAULT,
    DROP CONSTRAINT repo_symbols_pkey,
    ADD PRIMARY KEY (organization_id, repo_full_name, file_path, symbol_name, line);

ALTER TABLE repo_edges
    DROP CONSTRAINT legacy_bootstrap_organization,
    ALTER COLUMN organization_id DROP DEFAULT,
    DROP CONSTRAINT repo_edges_pkey,
    ADD PRIMARY KEY (organization_id, repo_full_name, from_symbol, to_symbol, edge_kind);

ALTER TABLE index_status
    DROP CONSTRAINT legacy_bootstrap_organization,
    ALTER COLUMN organization_id DROP DEFAULT,
    DROP CONSTRAINT index_status_pkey,
    ADD PRIMARY KEY (organization_id, repo_full_name);

DROP INDEX idx_repo_symbols_lookup;
DROP INDEX idx_repo_symbols_name;
DROP INDEX idx_repo_edges_lookup;
DROP INDEX idx_repo_edges_target;
CREATE INDEX idx_repo_edges_workspace_target
    ON repo_edges (organization_id, repo_full_name, to_symbol, from_symbol);

-- Installations without pgvector never created this optional table.
DO $$
DECLARE
    embeddings REGCLASS := to_regclass(format('%I.repo_symbol_embeddings', current_schema()));
    legacy_key NAME;
BEGIN
    IF embeddings IS NULL THEN
        RETURN;
    END IF;
    SELECT conname INTO STRICT legacy_key
    FROM pg_constraint
    WHERE conrelid = embeddings AND contype = 'u'
      AND pg_get_constraintdef(oid) = 'UNIQUE (repo_full_name, file_path, symbol_name, line)';

    EXECUTE format(
        'ALTER TABLE %s
            DROP CONSTRAINT legacy_bootstrap_organization,
            ALTER COLUMN organization_id DROP DEFAULT,
            DROP CONSTRAINT %I,
            ADD UNIQUE (organization_id, repo_full_name, file_path, symbol_name, line)',
        embeddings, legacy_key
    );
END $$;
