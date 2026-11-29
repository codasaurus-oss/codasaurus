-- The audit reader already scopes all rows by organization. Roster mutations
-- now write their audit entries in the same transaction with explicit ownership.
ALTER TABLE audit_log DROP CONSTRAINT legacy_bootstrap_organization;
