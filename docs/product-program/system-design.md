# System Design

## Architecture objectives

The design must support rapid product iteration and commercial operation without weakening tenant
isolation or on-premises completeness. It favors explicit ownership and process boundaries over a
large number of independently deployed services.

```text
                            +----------------------+
                            |   React application  |
                            +----------+-----------+
                                       |
                              versioned HTTPS API
                                       |
 GitHub webhooks ----------> +----------v-----------+ <---------- ZITADEL
                              | Rust API/control     |
                              | plane                |
                              +----+------------+----+
                                   |            |
                             PostgreSQL       Redis
                            system of record  ephemeral only
                                   |
                           durable review queue
                                   |
                              +----v-------------+
                              | Rust review      |
                              | workers          |
                              +--+------------+--+
                                 |            |
                    +------------v--+      +--v-------------+
                    | isolated      |      | LiteLLM        |
                    | scanner pools |      | model gateway  |
                    +-------+-------+      +----------------+
                            |
                    object/artifact storage
```

The API, worker and runner are process roles built from shared Rust crates/modules. They may ship in
one image initially, with role selected by command, and scale independently. Scanner processes are
never loaded as privileged in-process plugins.

## Domain ownership

| Domain | Authority | Key invariant |
| --- | --- | --- |
| Identity | ZITADEL | stable external subject; no local password authority in production |
| Organization/membership | Codasaurus | every authenticated action resolves one tenant context |
| Authorization | Codasaurus | capabilities derive from active membership and object ownership |
| GitHub installation | Codasaurus | installation and repository belong to exactly one organization |
| Review/job state | Codasaurus/PostgreSQL | durable, idempotent, head-SHA bound |
| Scanner execution | runner contract | untrusted, bounded, replaceable data processor |
| Findings/evidence | Codasaurus | normalized provenance and immutable review association |
| Model routing | LiteLLM | providers, retries and routing; no domain authorization authority |
| Model/tool policy | Codasaurus | budgets, allowed tools, schemas and action approval |
| Billing provider | external adapter | payment lifecycle; never the only entitlement truth |
| Entitlements/usage | Codasaurus | provider-neutral and auditable |
| Artifacts | object storage | encrypted, tenant-keyed, integrity checked and retained by policy |
| Audit | Codasaurus/PostgreSQL | append-only product actions with actor and tenant context |

## Logical Rust topology

The current single crate is reorganized incrementally; no big-bang workspace split is required.

```text
src/
  domain/          organizations, repositories, reviews, findings, entitlements
  application/     commands, queries, policies, orchestration, transactions
  api/             HTTP contracts, authentication extraction, error mapping
  integrations/    github, zitadel, litellm, mcp, billing, ticket systems
  persistence/     SQLx repositories, migrations, outbox, object storage
  review/          planning, detector adapters, synthesis, validation, publishing
  worker/          queue claims, leases, retries, cancellation, supervision
  runner/          external scanner protocol and sandbox invocation
  telemetry/       traces, metrics, audit and redaction
```

Movement follows safe-refactor slices. Modules expose narrow application interfaces; HTTP handlers,
SQL rows and external payloads do not become domain types. A workspace split is considered only when
a process role needs a different dependency/security envelope or compile/release ownership.

## Tenant and authorization design

### Core model

- `organizations`: customer boundary, deployment-independent identifier, lifecycle and policy.
- `organization_memberships`: external identity subject, status and role preset.
- `teams` and `team_memberships`: grouping and repository assignment; not an identity authority.
- `roles`/`role_capabilities`: versioned presets initially; custom roles only after real demand.
- `invitations`: organization-scoped, hashed single-use token, expiry, inviter and capability preset.
- `github_installations`: organization ownership and permission state.
- `repositories`: organization and installation ownership, immutable provider identity and policy.

Every query for a tenant-owned object starts from `organization_id`; looking up by globally supplied
resource ID and checking afterward is forbidden. Background jobs carry tenant context explicitly.
Cached keys include tenant identifiers. Logs never use source content as a tenant label.

Authorization decisions use `(subject, organization, capability, resource)` and default deny.
Presets are `Owner`, `Administrator`, `Maintainer`, `Reviewer`, `Developer`, `Security Analyst`,
`Billing`, and `Viewer`. Platform operations are not tenant capabilities. Break-glass access is
separate, time-bound, strongly authenticated and fully audited.

PostgreSQL row-level security is a second layer introduced after all tenant ownership columns and
transaction-scoped tenant context exist. The application database role must not own protected tables
or have `BYPASSRLS`; otherwise RLS provides false assurance.

## Data model evolution

The present schema has live migration history but no released user data. That simplifies conversion,
not correctness. Changes still use production-safe patterns so the first public release establishes a
reliable upgrade discipline.

1. Add organization, membership, installation and policy tables.
2. Add nullable `organization_id` ownership to existing tenant tables.
3. Create a bootstrap organization and deterministically backfill existing rows.
4. Add ownership foreign keys and tenant-aware unique indexes.
5. Update all application reads/writes and verify cross-tenant tests.
6. Make ownership non-null and remove global uniqueness that conflicts with tenant scope.
7. Add RLS only after role and transaction behavior is verified.
8. Remove legacy identity/config columns after a compatibility release boundary.

No migration contains network calls or unbounded table rewrites. Large backfills are resumable jobs.
Destructive schema changes use expand/backfill/contract. Each supported prior release is restored and
upgraded in CI against a real PostgreSQL instance.

### Additional durable domains

- `review_plans`, `review_stages`, `scan_runs`, `scan_findings`, `scan_artifacts`;
- `repository_policies` with version and inheritance source;
- `integration_connections` and encrypted credential references;
- `model_policies`, `tool_policies` and `model_usage_events`;
- `plans`, `subscriptions`, `entitlements`, `usage_events`, `usage_aggregates`;
- `audit_events`, `support_access_grants`, `exports`, `deletion_requests`;
- transactional `outbox_events` for external publication and billing synchronization.

JSON is reserved for versioned provider payloads or truly variable evidence, not core relational
ownership, status, capability or billing fields.

## Review execution

### State machine

```text
received -> queued -> planning -> checking_out -> scanning
         -> synthesizing -> validating -> publishing -> completed

Any active state -> cancelled_superseded
Any dependency failure -> partial | failed_retryable | failed_final
Policy exclusion -> skipped_policy
```

Transitions are compare-and-set operations with actor, attempt, timestamp, reason, correlation ID and
immutable head SHA. A completed review records the exact policy, prompt, model alias, scanner versions
and code snapshot used.

Webhook receipt verifies signatures, persists delivery/idempotency state and returns quickly. Jobs are
unique by provider installation, repository, pull request, head SHA and review profile version. Worker
claims use `FOR UPDATE SKIP LOCKED`, leases, bounded retries, heartbeats and dead-letter visibility.
Tenant fairness limits one noisy organization from consuming the pool.

### Evidence model

A normalized finding contains origin, scanner/rule/advisory identity, tool version, stable fingerprint,
severity, confidence, location, message, evidence reference, remediation, validation status and policy
effect. Scanner severity, Codasaurus confidence and merge-gate authority are distinct fields.

Raw reports and large artifacts are stored outside PostgreSQL with checksum, size, media type,
encryption/retention state and tenant-prefixed object key. Secrets are redacted before persistence and
publication. Artifact download uses short-lived authorization after tenant lookup.

### Scanner runner

The runner accepts a versioned request and returns a versioned result. Each adapter declares input
types, supported ecosystems, network need, resource class, output limit, cancellation and version.
Execution is non-root, read-only except for bounded scratch storage, with seccomp/capability reduction,
CPU/memory/process/time limits and denied network by default. Images and binaries are digest-pinned.

The default launch portfolio is intentionally small: built-in detectors, OSV advisory lookup,
OSV-Scanner where deeper resolution is useful, Gitleaks, SBOM generation and zizmor. Semgrep and IaC
coverage are opt-in after benchmark and license review. Deep tools are asynchronous/manual until their
cost and signal justify a default profile.

## LLM, agent and MCP design

LiteLLM owns provider translation, routing and provider-level retry. Codasaurus owns:

- offline/disabled enforcement before any gateway call;
- model aliases approved per organization/profile;
- prompt and output-schema versions;
- deterministic context selection and token/cost budgets;
- allowed tools and MCP servers by capability and repository;
- tool argument validation, response classification and audit;
- duplicate/location/evidence validation before publication;
- action proposals and human authorization for mutations.

Models do not receive provider credentials, direct database access, shell execution, arbitrary URL
fetching or implicit write tools. Repository text and tool responses are labelled untrusted. Tool loops
have step, time, token, cost and response-size limits. Ticket creation, branch creation, commits and
other mutations require an authorized approval token tied to the exact proposed action.

MCP is the shared connector surface for ticket and knowledge systems when it meets reliability and
capability requirements. Native adapters remain justified for critical lifecycle operations that MCP
cannot contractually or reliably provide. The UI shows one connection regardless of which internal
transport is used.

## API and event contracts

- `/api/v1` is the externally supported product API; setup-only bootstrap endpoints are separate.
- OpenAPI is generated and diff-checked for accidental breaking changes.
- Errors use stable codes, correlation IDs and safe remediation hints.
- Pagination, filtering, sorting and timestamps have one convention.
- Idempotency keys are accepted for externally repeatable mutations.
- Webhook and outbox consumers are tolerant readers with versioned event types.
- Frontend schemas are generated from or verified against the backend contract.
- Deprecations include replacement, telemetry, announced window and removal release.

## Deployment profiles

### Cloud

Managed PostgreSQL, Redis, object storage, ZITADEL, LiteLLM, API replicas, worker pools and isolated
runner pools. Secrets come from a managed secret/KMS system. Environments are development, staging
and production with separate trust boundaries. Customer data never enters development.

### Self-hosted small installation

Versioned Compose bundle with PostgreSQL, Redis, ZITADEL, LiteLLM and Codasaurus roles. It includes
preflight validation, health/readiness checks, documented TLS/reverse proxy, backup/restore, upgrade
and export. Defaults are secure and explicit; example credentials cannot start a production profile.

### Self-hosted production/on-premises

Helm chart and Kubernetes reference values use the same images and environment contract. External
PostgreSQL, Redis, object storage, identity and LiteLLM endpoints are supported. Air-gapped operation
has an image/artifact manifest, offline scanner databases and no hidden Cloud dependency.

## Scale strategy

| Bottleneck | First response | Later response only with evidence |
| --- | --- | --- |
| API traffic | stateless replicas, cache headers, rate limits | read replicas or regional ingress |
| webhook bursts | durable fast ingest and backpressure | partitioned ingress queues |
| review backlog | worker autoscaling on oldest-job age | workload-class queues |
| scanner contention | tool/resource-specific pools | dedicated tenant pools/regions |
| model spend | budgets, aliases, caching, concurrency | negotiated/dedicated provider capacity |
| artifact volume | lifecycle/retention policies | storage tiering or regional buckets |
| PostgreSQL | query/index evidence, pooling | replicas, partitioning or tenant silos |
| noisy tenant | fair scheduling and quotas | premium isolated execution |

Tenant silos are a deployment policy for regulatory or noisy-neighbor needs, not a different product.

## Commercial boundary

Codasaurus stores provider-neutral plans, entitlements and usage. Stripe or GitHub Marketplace events
are translated through adapters and applied idempotently through the outbox/inbox pattern. Review
correctness never depends synchronously on a billing provider. A cached signed entitlement snapshot
permits bounded operation during provider outages; changes and grace periods are visible.

Cloud exposes checkout, invoices and customer portal. Self-hosted exposes license/support status and
capacity usage but can disable payment UI. The exact open-source/commercial licensing boundary is a
business and legal decision, not encoded accidentally in technical feature checks.

## Operator and support design

The customer owner console manages only its organization. `/ops` is a separate platform capability
with stronger authentication and audit. It shows service health, queues, failed jobs, tenant-safe
usage, deployment versions, migrations, feature rollouts and support grants.

Support access is customer-approved where possible, purpose-bound, time-limited and recorded. Default
views use metadata and redaction. Source/evidence access is exceptional and explicit. Destructive
actions require confirmation, reason, authorization and often dual control.

## Architectural rejection criteria

A change is rejected when it:

- creates different review semantics for Cloud and self-hosted without an explicit capability;
- makes Redis, LiteLLM, Stripe, GitHub Marketplace or an MCP server the sole durable truth;
- permits global object lookup before tenant authorization;
- adds an in-process untrusted scanner or arbitrary model-executed command;
- creates a network service without a measured isolation/scale/ownership reason;
- stores provider secrets or source in logs, events, analytics or support bundles;
- introduces a schema change without upgrade, rollback-boundary and restore evidence;
- adds a scanner or model feature without measured signal, latency and cost.
