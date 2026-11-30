-- Contract step: every tenant-owned writer must supply its own organization.
-- The bootstrap CHECK and column DEFAULT are removed; the organization foreign
-- keys and composite repository/review keys carry the invariant instead.
DO $$
DECLARE
    tenant_table TEXT;
    -- Tables whose legacy_bootstrap_organization CHECK survived 0047-0053.
    still_checked TEXT[] := ARRAY[
        'agent_events', 'dismissals', 'finding_baseline', 'findings',
        'mcp_oauth_states', 'mcp_oauth_tokens', 'pr_diff_lines',
        'pre_merge_check_runs', 'quality_gates', 'repos', 'review_jobs',
        'reviews', 'webhook_deliveries'
    ];
    -- All tenant-owned tables from 0033:78-89 plus the optional embeddings one.
    owned TEXT[] := ARRAY[
        'agent_events', 'audit_log', 'dismissals', 'dismissed_findings',
        'finding_baseline', 'findings', 'index_status', 'invites',
        'learned_rules', 'mcp_oauth_states', 'mcp_oauth_tokens',
        'pr_diff_lines', 'pre_merge_check_runs', 'quality_gates',
        'repo_edges', 'repo_symbols', 'repos', 'review_comments',
        'review_jobs', 'reviewed_commits', 'reviews', 'webhook_deliveries',
        'repo_symbol_embeddings'
    ];
BEGIN
    FOREACH tenant_table IN ARRAY still_checked LOOP
        IF to_regclass(format('%I.%I', current_schema(), tenant_table)) IS NULL THEN
            CONTINUE;
        END IF;
        EXECUTE format(
            'ALTER TABLE %I DROP CONSTRAINT IF EXISTS legacy_bootstrap_organization',
            tenant_table
        );
    END LOOP;

    FOREACH tenant_table IN ARRAY owned LOOP
        IF to_regclass(format('%I.%I', current_schema(), tenant_table)) IS NULL THEN
            CONTINUE;
        END IF;
        EXECUTE format(
            'ALTER TABLE %I ALTER COLUMN organization_id DROP DEFAULT',
            tenant_table
        );
    END LOOP;
END $$;
