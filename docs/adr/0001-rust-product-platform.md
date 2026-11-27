# ADR 0001: Keep Rust as the Codasaurus product platform

- Status: accepted
- Date: 2026-11-27
- Owners: Codasaurus maintainers
- Review trigger: material evidence that this architecture blocks product delivery or target SLOs

## Context

Codasaurus is intended to become a commercial pull-request review product: a hosted SaaS that can
also be deployed by customers without creating a second product. Its core workload is not ordinary
CRUD. It verifies webhooks, leases durable jobs, checks out untrusted repositories, orchestrates
bounded scanners, assembles review evidence, calls models through LiteLLM, and publishes idempotent
GitHub results. The existing Rust implementation already encodes these domain and security rules.

A full rewrite in Django would improve access to a conventional admin and CRUD ecosystem, but would
recreate the riskiest review, queue, scanner, and authorization behavior before it creates customer
value. Django's advantages can be obtained through a product-native operations console, explicit API
contracts, and disciplined migrations without replacing the review platform.

The business needs fast iteration, but it also needs predictable unit economics, tenant isolation,
safe execution of hostile inputs, an operable hosted service, and a credible self-hosted package.

## Decision

Rust remains the authoritative implementation for the Codasaurus API, tenant policy, review engine,
queue workers, scanner orchestration, evidence, usage accounting, and audit trail. React remains the
customer and operator interface. ZITADEL remains the identity authority and LiteLLM the sole model
gateway.

The repository starts as a modular product, not a premature microservice estate. The same Rust
codebase may run distinct process roles:

```text
React SPA
   |
Rust API/control plane ---- PostgreSQL (authoritative state)
   |        |               Redis (ephemeral coordination)
   |        +---- object storage (reports, SBOMs, exports)
   |
durable review queue
   |
Rust review workers ---- isolated scanner runners
   |                         |
LiteLLM gateway          pinned third-party tools
```

API, review worker, and scanner-runner roles are separated operationally when their scaling,
privilege, or failure-isolation profiles differ. A role becomes an independently versioned network
service only after measurements demonstrate that an in-repository/process boundary is insufficient.

Hosted and self-hosted deployments use the same application images, migration stream, APIs, role
model, review profiles, and user journey. Hosted-only billing, tax, abuse, and support-access code is
an optional boundary around the shared product, not a fork of review behavior.

## Business architecture

Codasaurus is optimized for a repeatable business rather than bespoke customer projects:

- one automated onboarding flow and one tenant control plane;
- plans and entitlements expressed as capabilities and quotas, never code forks;
- usage metering for seats, active repositories, scanner time, model spend, storage, and retention;
- a customer-facing owner console and a separate, audited `/ops` console for Codasaurus operators;
- support bundles and time-bound support access instead of direct production database access;
- tenant-aware product analytics covering activation, time to first review, adoption, quality,
  retention, cost-to-serve, and expansion signals;
- enterprise requirements (SSO, audit export, retention, regional or isolated execution) built as
  generally available configuration and plan capabilities.

Self-hosted customers receive the same review and governance product. Billing can be disabled, but
identity, tenancy, policy, audit, upgrades, backup/restore, and diagnostics cannot be removed.

## Data and tenant isolation

PostgreSQL is the system of record. Every tenant-owned record carries an `organization_id`, and
repository functions require an explicit tenant context. Authorization is applied before lookup so
resource identifiers cannot cross tenant boundaries. Cross-tenant negative tests are mandatory.

PostgreSQL row-level security is a planned defense-in-depth layer after tenant ownership is complete
and a deployment role that cannot bypass policies is proven. It does not replace application
authorization; table owners and roles with `BYPASSRLS` can bypass policies.

Migrations are forward-only, individually versioned, transaction-safe where PostgreSQL permits, and
tested from every supported release. Destructive changes use expand/backfill/contract deployment
steps. Redis never becomes the only copy of review, identity, entitlement, or audit state.

## Scale and reliability model

Scale the constrained role, not the entire product:

| Pressure | Response |
| --- | --- |
| Browser/API traffic | stateless API replicas, caching and rate limits |
| Webhook bursts | fast verified persistence, backpressure, queue-age alerts |
| Review volume | review-worker replicas and fair per-tenant concurrency |
| Expensive tools | scanner pools by tool/resource/egress profile |
| Model latency or cost | LiteLLM routing, budgets, concurrency limits and fallbacks |
| Large evidence | object storage with retention and metadata in PostgreSQL |
| Database load | measured indexes/query fixes, replicas or partitioning only when justified |

Jobs are idempotent by installation, repository, pull request, head SHA, and review profile version.
Claims use leases; retries are bounded; poison jobs become visible dead letters; superseded commits
are cancelled safely. One scanner or model failure cannot erase other findings or produce a false
clean result.

OpenTelemetry traces correlate webhook receipt, queue claim, checkout, each scanner, LiteLLM call,
validation, and GitHub publication. Logs, metrics, traces, audit events, and cost signals carry safe
tenant and correlation identifiers. Service-level objectives and capacity decisions come from these
signals rather than speculative infrastructure.

## Security and release standard

Untrusted repositories, scanner output, model output, MCP output, and user-supplied URLs remain
outside the trust boundary. Scanner runners use read-only inputs, non-root containers, bounded CPU,
memory, time, output and concurrency, and deny egress unless a declared capability needs it.

Releases follow the NIST Secure Software Development Framework as the operating baseline. Published
images are immutable and digest-pinned, include SBOMs, are vulnerability and license checked, and
carry build provenance using SLSA attestations where the build platform supports it. Secrets never
enter images, telemetry, support bundles, or model context.

## Product launch gates

Launch progresses by evidence, not dates:

1. **Internal alpha:** scripted install-to-first-review journey; deterministic review correctness;
   queue recovery; migration and backup/restore tests; no unresolved critical security finding.
2. **Design-partner alpha:** real organizations complete onboarding without operator database work;
   tenant-isolation tests pass; support diagnostics and feature/usage telemetry are usable.
3. **Closed beta:** plans and entitlements, billing sandbox, quotas, deletion/export, incident
   response, status communication, documented support and measured review quality/unit economics.
4. **Public beta:** capacity and abuse tests, public security/privacy terms, upgrade compatibility,
   on-call runbooks, recovery exercises, and provisional SLOs met over a representative window.
5. **General availability:** paid checkout and invoicing, support commitments, operational error
   budgets, dependency/supply-chain evidence, and a rollback-tested release process.

Initial targets are provisional until beta telemetry establishes realistic baselines: 99.9% monthly
availability for webhook acceptance and authenticated API, webhook persistence under two seconds at
P95, visible deterministic progress within one minute at P95 for a normal pull request, and no known
cross-tenant access path. End-to-end review latency is reported by profile and repository size rather
than hidden behind a single misleading target.

## Consequences

The team avoids a high-risk rewrite and can invest directly in activation, review quality,
commercial operations, and reliability. Rust boundaries must become clearer, migrations and API
contracts must be treated as product assets, and the React operations console must replace the hope
that a framework admin will solve operations.

The deployment is allowed to split process roles without splitting repositories or duplicating
domain logic. This preserves low operational overhead early while retaining a credible scale path.

## Rejected alternatives

- **Rewrite the full backend in Django:** rejected because it delays product validation and
  reimplements concurrency, isolation, scanner, and review semantics without a demonstrated payoff.
- **Django control plane plus Rust review service now:** rejected for the launch phase because it
  creates distributed identity, authorization, transaction, API, and deployment boundaries before
  the business has proven they pay for themselves.
- **Microservices per domain:** rejected until independent scale, ownership, compliance, or blast
  radius requirements are measured.

Django may be introduced later for a narrowly owned hosted-business workflow only if metrics show a
persistent delivery bottleneck, the service owns its data and API contract, and it does not duplicate
tenant authorization, review state, usage truth, or audit ownership.

## Standards and references

- [AWS SaaS Lens design principles](https://docs.aws.amazon.com/wellarchitected/latest/saas-lens/general-design-principles.html)
- [OpenTelemetry signals](https://opentelemetry.io/docs/concepts/signals/)
- [PostgreSQL row security policies](https://www.postgresql.org/docs/current/ddl-rowsecurity.html)
- [NIST Secure Software Development Framework](https://csrc.nist.gov/pubs/sp/800/218/final)
- [SLSA specification](https://slsa.dev/spec/v1.2/)
