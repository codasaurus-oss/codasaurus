//! Populated v32 upgrade and tenant schema constraints on real PostgreSQL.

mod common;

use codasaurus::db::migrations::FILE_MIGRATOR;
use sqlx::{Connection, PgConnection, PgTransaction};

const BOOTSTRAP_ID: &str = "00000000-0000-4000-8000-000000000001";

/// Tenant-owned tables that carried the bootstrap ownership contract.
const TENANT_TABLES: [&str; 23] = [
    "agent_events",
    "audit_log",
    "dismissals",
    "dismissed_findings",
    "finding_baseline",
    "findings",
    "index_status",
    "invites",
    "learned_rules",
    "mcp_oauth_states",
    "mcp_oauth_tokens",
    "pr_diff_lines",
    "pre_merge_check_runs",
    "quality_gates",
    "repo_edges",
    "repo_symbols",
    "repos",
    "review_comments",
    "review_jobs",
    "reviewed_commits",
    "reviews",
    "webhook_deliveries",
    "repo_symbol_embeddings",
];

#[tokio::test]
async fn organization_expansion_preserves_v32_data_and_legacy_writers() -> anyhow::Result<()> {
    let mut connection = PgConnection::connect(&common::database_url()).await?;
    let mut tx = connection.begin().await?;
    let schema = format!("organization_test_{}", uuid::Uuid::new_v4().simple());
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&mut *tx)
        .await?;
    sqlx::query(&format!("SET LOCAL search_path TO {schema}, public"))
        .execute(&mut *tx)
        .await?;

    for migration in FILE_MIGRATOR
        .iter()
        .filter(|migration| migration.version <= 32)
    {
        sqlx::raw_sql(&migration.sql).execute(&mut *tx).await?;
    }
    sqlx::raw_sql(
        "INSERT INTO users (email, role, capabilities)
         VALUES ('viewer@example.test', 'viewer', '[\"repos:read\"]');
         INSERT INTO repos (full_name, owner, name, installation_id)
         VALUES ('example/repo', 'example', 'repo', 123), ('example/local', 'example', 'local', 0);
         INSERT INTO reviews (repo_id, pr_number)
         SELECT id, 1 FROM repos WHERE full_name = 'example/repo';
         INSERT INTO findings (review_id, file_path, severity, detector, message)
         SELECT id, 'src/main.rs', 'info', 'fixture', 'preserve this finding' FROM reviews;
         INSERT INTO dismissed_findings (fingerprint, detector, file, line, message)
         VALUES ('legacy-fingerprint', 'fixture', 'src/main.rs', 1, 'dismissed finding');
         INSERT INTO learned_rules (id, detector) VALUES ('legacy-rule', 'fixture');
         INSERT INTO repo_symbols (repo_full_name, file_path, symbol_name, kind, line)
         VALUES ('example/repo', 'src/main.rs', 'main', 'function', 1);",
    )
    .execute(&mut *tx)
    .await?;

    let expansion = FILE_MIGRATOR
        .iter()
        .find(|migration| migration.version == 33)
        .unwrap();
    sqlx::raw_sql(&expansion.sql).execute(&mut *tx).await?;
    let finding: (String, String) =
        sqlx::query_as("SELECT organization_id::text, message FROM findings")
            .fetch_one(&mut *tx)
            .await?;
    assert_eq!(
        finding,
        (BOOTSTRAP_ID.into(), "preserve this finding".into())
    );
    let membership: (String, String, String) = sqlx::query_as(
        "SELECT organization_id::text, role, capabilities FROM organization_memberships",
    )
    .fetch_one(&mut *tx)
    .await?;
    assert_eq!(
        membership,
        (
            BOOTSTRAP_ID.into(),
            "viewer".into(),
            "[\"repos:read\"]".into()
        )
    );
    let installations: Vec<i64> = sqlx::query_scalar("SELECT id FROM github_installations")
        .fetch_all(&mut *tx)
        .await?;
    assert_eq!(installations, [123]);

    let owner: String = sqlx::query_scalar(
        "INSERT INTO review_jobs (repo, pr_number, head_sha)
         VALUES ('example/repo', 1, 'after-upgrade') RETURNING organization_id::text",
    )
    .fetch_one(&mut *tx)
    .await?;
    assert_eq!(owner, BOOTSTRAP_ID);

    sqlx::raw_sql(
        "INSERT INTO organizations (slug, name) VALUES ('second', 'Second');
         INSERT INTO teams (organization_id, slug, name)
         SELECT id, 'engineering', 'Engineering' FROM organizations;",
    )
    .execute(&mut *tx)
    .await?;

    rejects(
        &mut tx,
        "INSERT INTO team_memberships (organization_id, team_id, user_id)
         SELECT teams.organization_id, teams.id, users.id
         FROM teams JOIN organizations ON organizations.id = teams.organization_id CROSS JOIN users
         WHERE organizations.slug = 'second'",
        "23503",
    )
    .await?;

    let joined = sqlx::query(
        "INSERT INTO team_memberships (organization_id, team_id, user_id)
         SELECT teams.organization_id, teams.id, members.user_id FROM teams
         JOIN organization_memberships AS members USING (organization_id)",
    )
    .execute(&mut *tx)
    .await?;
    assert_eq!(joined.rows_affected(), 1);

    // Simulate a role changed by an old binary after version 33 was applied.
    sqlx::query("UPDATE users SET role = 'maintainer' WHERE email = 'viewer@example.test'")
        .execute(&mut *tx)
        .await?;
    let sessions = FILE_MIGRATOR
        .iter()
        .find(|migration| migration.version == 34)
        .unwrap();
    sqlx::raw_sql(&sessions.sql).execute(&mut *tx).await?;
    sqlx::raw_sql(
        "INSERT INTO sessions (token, email, expires_at)
         VALUES ('existing-session', 'viewer@example.test', NOW() + INTERVAL '1 day');
         INSERT INTO users (email, role) VALUES ('new@example.test', 'owner');
         INSERT INTO sessions (token, email, expires_at)
         VALUES ('new-session', 'new@example.test', NOW() + INTERVAL '1 day');",
    )
    .execute(&mut *tx)
    .await?;

    let roles: Vec<String> =
        sqlx::query_scalar("SELECT role FROM dashboard_session_memberships ORDER BY token")
            .fetch_all(&mut *tx)
            .await?;
    assert_eq!(roles, ["maintainer", "owner"]);

    sqlx::raw_sql(
        "UPDATE users SET role = 'viewer' WHERE email = 'new@example.test';
         DELETE FROM organization_memberships
         WHERE user_id = (SELECT id FROM users WHERE email = 'viewer@example.test');
         UPDATE users SET role = 'owner' WHERE email = 'viewer@example.test';",
    )
    .execute(&mut *tx)
    .await?;
    let roles: Vec<String> = sqlx::query_scalar("SELECT role FROM dashboard_session_memberships")
        .fetch_all(&mut *tx)
        .await?;
    assert_eq!(roles, ["viewer"]);

    sqlx::query("INSERT INTO app_config (key, value) VALUES ('review_strictness', 'quiet')")
        .execute(&mut *tx)
        .await?;
    for migration in FILE_MIGRATOR
        .iter()
        .filter(|migration| (35..=58).contains(&migration.version))
    {
        sqlx::raw_sql(&migration.sql).execute(&mut *tx).await?;
    }

    // 0058 lifts the bootstrap contract: a second-org row now inserts, and the
    // composite repository key still rejects a cross-org repository.
    let second_id: String =
        sqlx::query_scalar("SELECT id::text FROM organizations WHERE slug = 'second'")
            .fetch_one(&mut *tx)
            .await?;
    let second_job_owner: String = sqlx::query_scalar(
        "INSERT INTO review_jobs (repo, pr_number, head_sha, organization_id)
         SELECT 'example/repo', 2, 'second-org', id FROM organizations WHERE slug = 'second'
         RETURNING organization_id::text",
    )
    .fetch_one(&mut *tx)
    .await?;
    assert_eq!(second_job_owner, second_id);
    rejects(
        &mut tx,
        "INSERT INTO review_jobs (repo, pr_number, head_sha, organization_id, repository_id)
         SELECT 'example/repo', 3, 'cross-tenant', o.id, r.id
         FROM organizations o CROSS JOIN repos r
         WHERE o.slug = 'second' AND r.full_name = 'example/repo'",
        "23503",
    )
    .await?;

    let tenant_tables: Vec<String> = TENANT_TABLES
        .iter()
        .map(|table| (*table).to_string())
        .collect();
    let present: Vec<String> = sqlx::query_scalar(
        "SELECT table_name::text FROM information_schema.tables
         WHERE table_schema = current_schema() AND table_name = ANY($1)",
    )
    .bind(tenant_tables.clone())
    .fetch_all(&mut *tx)
    .await?;
    for table in TENANT_TABLES {
        // Installations without pgvector never create the embeddings table.
        if table == "repo_symbol_embeddings" {
            continue;
        }
        assert!(
            present.iter().any(|name| name == table),
            "{table} missing from the migrated schema"
        );
    }
    let legacy_checks: Vec<String> = sqlx::query_scalar(
        "SELECT table_name::text FROM information_schema.table_constraints
         WHERE table_schema = current_schema()
           AND constraint_name = 'legacy_bootstrap_organization'
           AND table_name = ANY($1)",
    )
    .bind(tenant_tables.clone())
    .fetch_all(&mut *tx)
    .await?;
    assert!(
        legacy_checks.is_empty(),
        "legacy bootstrap CHECK survives on {legacy_checks:?}"
    );
    let defaulted: Vec<String> = sqlx::query_scalar(
        "SELECT table_name::text FROM information_schema.columns
         WHERE table_schema = current_schema()
           AND column_name = 'organization_id' AND column_default IS NOT NULL
           AND table_name = ANY($1)",
    )
    .bind(tenant_tables)
    .fetch_all(&mut *tx)
    .await?;
    assert!(
        defaulted.is_empty(),
        "bootstrap column DEFAULT survives on {defaulted:?}"
    );
    let history: (Option<String>, String) = sqlx::query_as(
        "SELECT r.policy_revision, f.message FROM reviews r JOIN findings f ON f.review_id = r.id",
    )
    .fetch_one(&mut *tx)
    .await?;
    assert_eq!(history, (None, "preserve this finding".into()));
    let learning_owners: (String, String) = sqlx::query_as(
        "SELECT d.organization_id::text, r.organization_id::text
         FROM dismissed_findings d CROSS JOIN learned_rules r
         WHERE d.fingerprint = 'legacy-fingerprint' AND r.id = 'legacy-rule'",
    )
    .fetch_one(&mut *tx)
    .await?;
    assert_eq!(learning_owners, (BOOTSTRAP_ID.into(), BOOTSTRAP_ID.into()));
    let symbol_owner: String = sqlx::query_scalar(
        "SELECT organization_id::text FROM repo_symbols WHERE symbol_name = 'main'",
    )
    .fetch_one(&mut *tx)
    .await?;
    assert_eq!(symbol_owner, BOOTSTRAP_ID);
    let has_embeddings: bool = sqlx::query_scalar(
        "SELECT to_regclass(format('%I.repo_symbol_embeddings', current_schema())) IS NOT NULL",
    )
    .fetch_one(&mut *tx)
    .await?;
    if has_embeddings {
        let inserted = sqlx::query(
            "INSERT INTO repo_symbol_embeddings
                (organization_id, repo_full_name, file_path, symbol_name, line, content_hash, embedding, model)
             SELECT id, 'example/repo', 'src/main.rs', 'main', 1, 'hash',
                    array_fill(1::real, ARRAY[1536])::vector, 'fixture'
             FROM organizations WHERE slug IN ('default', 'second')",
        )
        .execute(&mut *tx)
        .await?;
        assert_eq!(inserted.rows_affected(), 2);
    }
    let pending_checks: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM review_github_checks")
        .fetch_one(&mut *tx)
        .await?;
    assert_eq!(pending_checks, 0);
    let legacy_job_repository: Option<i64> = sqlx::query_scalar(
        "SELECT repository_id FROM review_jobs WHERE head_sha = 'after-upgrade'",
    )
    .fetch_one(&mut *tx)
    .await?;
    assert_eq!(legacy_job_repository, None);
    let defaults: (String, String, i64) = sqlx::query_as(
        "SELECT organization_id::text, strictness, revision FROM organization_review_defaults",
    )
    .fetch_one(&mut *tx)
    .await?;
    assert_eq!(defaults, (BOOTSTRAP_ID.into(), "lenient".into(), 1));
    let legacy_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM app_config WHERE key = 'review_strictness'")
            .fetch_one(&mut *tx)
            .await?;
    assert_eq!(legacy_count, 0);

    // 0058 dropped the legacy checks; the organization edges still reject it.
    rejects(
        &mut tx,
        "INSERT INTO reviews (organization_id, repo_id, pr_number)
         SELECT o.id, r.id, 2 FROM organizations o CROSS JOIN repos r
         WHERE o.slug = 'second' AND r.full_name = 'example/repo'",
        "23503",
    )
    .await?;
    rejects(
        &mut tx,
        "INSERT INTO findings (organization_id, review_id, file_path, severity, detector, message)
         SELECT o.id, r.id, 'src/main.rs', 'info', 'fixture', 'wrong organization'
         FROM organizations o CROSS JOIN reviews r WHERE o.slug = 'second'",
        "23503",
    )
    .await?;

    tx.rollback().await?;
    Ok(())
}

async fn rejects(tx: &mut PgTransaction<'_>, statement: &str, code: &str) -> anyhow::Result<()> {
    let mut savepoint = tx.begin().await?;
    let error = sqlx::query(statement)
        .execute(&mut *savepoint)
        .await
        .unwrap_err();
    assert_eq!(
        error
            .as_database_error()
            .and_then(|error| error.code())
            .as_deref(),
        Some(code)
    );
    savepoint.rollback().await?;
    Ok(())
}
