-- Expose the organization selected by the membership join to dashboard callers.
CREATE OR REPLACE VIEW dashboard_session_memberships AS
SELECT s.token, s.expires_at, u.email, u.auth_provider, u.is_bootstrap, m.role, m.organization_id
FROM sessions AS s
JOIN users AS u ON u.email = s.email
JOIN organization_memberships AS m
    ON m.user_id = u.id AND m.organization_id = '00000000-0000-4000-8000-000000000001';
