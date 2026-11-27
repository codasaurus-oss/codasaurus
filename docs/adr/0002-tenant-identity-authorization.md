# ADR 0002: Tenant identity and authorization boundary

- Status: accepted
- Date: 2026-11-27

## Context

The current schema and role checks are instance-global. Cloud operation requires isolation between
organizations, while a self-hosted instance must use the same ownership model so behavior does not
fork. ZITADEL can authenticate subjects and manage identity lifecycle, but Codasaurus alone knows
repository ownership and review capabilities.

## Decision

ZITADEL is the authentication authority. Codasaurus is the authorization authority for organizations,
memberships, teams, repositories and product actions.

- Every tenant-owned row carries a non-null `organization_id` after migration backfill.
- Every authenticated command resolves `(subject, active organization, capability, resource)`.
- Queries begin from tenant context; global object lookup followed by a late ownership check is
  forbidden.
- Initial roles are versioned presets. Custom roles wait for measured need.
- Platform/operator access is a separate grant and cannot be conferred by a tenant owner.
- Background jobs, caches, object keys, audit events and integration credentials carry tenant context.
- PostgreSQL RLS is added only after application ownership is complete, using an application role that
  neither owns protected tables nor has `BYPASSRLS`.

The migration uses expand/backfill/contract: create organizations/memberships, add nullable ownership,
create the bootstrap organization, backfill, switch all reads/writes, enforce constraints, then add
RLS. Cross-tenant negative tests are release blockers.

## Consequences

Self-hosted installations still have an organization boundary. Identity-provider groups may inform
membership provisioning later, but do not replace local authorization. Resource IDs alone are never
authorization. Historical audit attribution survives member removal.

## References

- [AWS SaaS Lens design principles](https://docs.aws.amazon.com/wellarchitected/latest/saas-lens/general-design-principles.html)
- [PostgreSQL row security](https://www.postgresql.org/docs/current/ddl-rowsecurity.html)
