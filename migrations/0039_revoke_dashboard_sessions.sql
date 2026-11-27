-- Dashboard sessions currently authorize the default organization only.
-- Delete their server-side tokens when that membership is removed.
CREATE FUNCTION revoke_dashboard_membership_sessions() RETURNS trigger
LANGUAGE plpgsql
SET search_path FROM CURRENT
AS $$
BEGIN
    DELETE FROM sessions AS s USING users AS u
    WHERE u.id = OLD.user_id AND s.email = u.email;
    RETURN OLD;
END;
$$;

CREATE TRIGGER dashboard_membership_revokes_sessions
AFTER DELETE ON organization_memberships
FOR EACH ROW
WHEN (OLD.organization_id = '00000000-0000-4000-8000-000000000001')
EXECUTE FUNCTION revoke_dashboard_membership_sessions();
