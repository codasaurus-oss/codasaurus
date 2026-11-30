-- Attributes every existing checkpoint to the organization that owns its review.
UPDATE review_github_checks c
SET organization_id = r.organization_id
FROM reviews r
WHERE c.review_id = r.id AND c.organization_id IS NULL;
