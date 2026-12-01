-- An orgless sign-in has no workspace yet. The membership view's INNER JOIN
-- keeps such a session invisible to the protected-route middleware until
-- onboarding binds it to an organization.
ALTER TABLE sessions ALTER COLUMN organization_id DROP NOT NULL;
