-- Expand the single-organization schema while legacy queries remain active.
-- A later cutover must switch those queries before lifting the bootstrap check.
CREATE TABLE organizations (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    slug TEXT NOT NULL UNIQUE CHECK (slug ~ '^[a-z0-9]+(-[a-z0-9]+)*$'),
    name TEXT NOT NULL CHECK (btrim(name) <> ''),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

INSERT INTO organizations (id, slug, name)
VALUES ('00000000-0000-4000-8000-000000000001', 'default', 'Default organization');

CREATE TABLE organization_memberships (
    organization_id UUID NOT NULL REFERENCES organizations(id),
    user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    role TEXT NOT NULL CHECK (role IN ('owner', 'maintainer', 'viewer')),
    capabilities TEXT NOT NULL DEFAULT '[]',
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (organization_id, user_id)
);

CREATE INDEX idx_organization_memberships_user
    ON organization_memberships (user_id, organization_id);

-- Snapshot existing assignments. The authorization cutover must reconcile
-- assignments changed by legacy writers since this migration ran.
INSERT INTO organization_memberships (organization_id, user_id, role, capabilities, created_at)
SELECT '00000000-0000-4000-8000-000000000001', id, role, capabilities, created_at
FROM users;

CREATE TABLE teams (
    organization_id UUID NOT NULL REFERENCES organizations(id),
    id UUID NOT NULL DEFAULT gen_random_uuid(),
    slug TEXT NOT NULL CHECK (slug ~ '^[a-z0-9]+(-[a-z0-9]+)*$'),
    name TEXT NOT NULL CHECK (btrim(name) <> ''),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (organization_id, id),
    UNIQUE (organization_id, slug)
);

CREATE TABLE team_memberships (
    organization_id UUID NOT NULL,
    team_id UUID NOT NULL,
    user_id BIGINT NOT NULL,
    PRIMARY KEY (organization_id, team_id, user_id),
    FOREIGN KEY (organization_id, team_id)
        REFERENCES teams (organization_id, id) ON DELETE CASCADE,
    FOREIGN KEY (organization_id, user_id)
        REFERENCES organization_memberships (organization_id, user_id) ON DELETE CASCADE
);

CREATE INDEX idx_team_memberships_member
    ON team_memberships (organization_id, user_id);

-- GitHub installation IDs identify one installation globally. Current repos
-- and jobs may carry sentinel values, so backfill only valid provider IDs.
CREATE TABLE github_installations (
    id BIGINT PRIMARY KEY CHECK (id > 0),
    organization_id UUID NOT NULL REFERENCES organizations(id),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

INSERT INTO github_installations (id, organization_id)
SELECT installation_id, '00000000-0000-4000-8000-000000000001'
FROM (
    SELECT installation_id FROM repos WHERE installation_id > 0
    UNION
    SELECT installation_id FROM review_jobs WHERE installation_id > 0
) AS existing_installations;

-- PostgreSQL's constant default backfills old tuples without a row rewrite.
-- Keep platform config, identities and sessions outside this list. Tenant
-- settings currently stored in app_config need a per-key cutover.
DO $$
DECLARE
    bootstrap_id CONSTANT UUID := '00000000-0000-4000-8000-000000000001';
    owned_table TEXT;
    owned_tables TEXT[] := ARRAY[
        'agent_events', 'audit_log', 'dismissals', 'dismissed_findings',
        'finding_baseline', 'findings', 'index_status', 'invites',
        'learned_rules', 'mcp_oauth_states', 'mcp_oauth_tokens',
        'pr_diff_lines', 'pre_merge_check_runs', 'quality_gates',
        'repo_edges', 'repo_symbols', 'repos', 'review_comments',
        'review_jobs', 'reviewed_commits', 'reviews', 'webhook_deliveries'
    ];
BEGIN
    IF to_regclass(format('%I.repo_symbol_embeddings', current_schema())) IS NOT NULL THEN
        owned_tables := array_append(owned_tables, 'repo_symbol_embeddings');
    END IF;

    FOREACH owned_table IN ARRAY owned_tables LOOP
        EXECUTE format(
            'ALTER TABLE %I ADD COLUMN organization_id UUID NOT NULL DEFAULT %L
                 REFERENCES organizations(id),
             ADD CONSTRAINT legacy_bootstrap_organization CHECK (organization_id = %L)',
            owned_table, bootstrap_id, bootstrap_id
        );
    END LOOP;
END $$;
