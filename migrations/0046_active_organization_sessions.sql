ALTER TABLE sessions
    ADD COLUMN organization_id UUID NOT NULL
        DEFAULT '00000000-0000-4000-8000-000000000001'
        REFERENCES organizations(id);

CREATE INDEX idx_sessions_organization_email ON sessions (organization_id, email);

CREATE OR REPLACE VIEW dashboard_session_memberships AS
SELECT s.token, s.expires_at, u.email, u.auth_provider, u.is_bootstrap, m.role,
       m.organization_id, m.capabilities
FROM sessions AS s
JOIN users AS u ON u.email = s.email
JOIN organization_memberships AS m
    ON m.user_id = u.id AND m.organization_id = s.organization_id;

CREATE OR REPLACE FUNCTION revoke_dashboard_membership_sessions() RETURNS trigger
LANGUAGE plpgsql
SET search_path FROM CURRENT
AS $$
BEGIN
    DELETE FROM sessions AS s USING users AS u
    WHERE u.id = OLD.user_id AND s.email = u.email
      AND s.organization_id = OLD.organization_id;
    RETURN OLD;
END;
$$;

DROP TRIGGER dashboard_membership_revokes_sessions ON organization_memberships;
CREATE TRIGGER dashboard_membership_revokes_sessions
AFTER DELETE ON organization_memberships
FOR EACH ROW EXECUTE FUNCTION revoke_dashboard_membership_sessions();
