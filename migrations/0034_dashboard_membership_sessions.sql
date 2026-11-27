-- Reconcile changes made by legacy writers since the organization expansion.
-- Block user writes until the backfill and its compatibility trigger commit.
LOCK TABLE users IN SHARE ROW EXCLUSIVE MODE;

INSERT INTO organization_memberships (organization_id, user_id, role, capabilities, created_at)
SELECT '00000000-0000-4000-8000-000000000001', id, role, capabilities, created_at
FROM users
ON CONFLICT (organization_id, user_id) DO UPDATE
SET role = EXCLUDED.role, capabilities = EXCLUDED.capabilities;

-- Legacy bootstrap, invite and role-management paths still write users.
-- Mirror only the default organization in the same transaction as those writes.
CREATE FUNCTION sync_dashboard_membership() RETURNS trigger
LANGUAGE plpgsql
SET search_path FROM CURRENT
AS $$
DECLARE
    bootstrap_id CONSTANT UUID := '00000000-0000-4000-8000-000000000001';
BEGIN
    IF TG_OP = 'INSERT' THEN
        INSERT INTO organization_memberships
            (organization_id, user_id, role, capabilities, created_at)
        VALUES (bootstrap_id, NEW.id, NEW.role, NEW.capabilities, NEW.created_at);
    ELSIF (OLD.role, OLD.capabilities) IS DISTINCT FROM (NEW.role, NEW.capabilities) THEN
        UPDATE organization_memberships
        SET role = NEW.role, capabilities = NEW.capabilities
        WHERE organization_id = bootstrap_id AND user_id = NEW.id;
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER users_sync_dashboard_membership
AFTER INSERT OR UPDATE OF role, capabilities ON users
FOR EACH ROW EXECUTE FUNCTION sync_dashboard_membership();

CREATE VIEW dashboard_session_memberships AS
SELECT s.token, s.expires_at, u.email, u.auth_provider, u.is_bootstrap, m.role
FROM sessions AS s
JOIN users AS u ON u.email = s.email
JOIN organization_memberships AS m
    ON m.user_id = u.id AND m.organization_id = '00000000-0000-4000-8000-000000000001';
