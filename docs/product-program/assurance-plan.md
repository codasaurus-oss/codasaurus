# Assurance Plan

## Purpose

This plan defines the evidence required to claim that Codasaurus is safe, reliable, supportable and
ready for commercial Cloud and on-premises use. It follows risk, not raw test count. Tests that only
mirror implementation are removed; tests that protect contracts, boundaries and failure behavior are
kept or strengthened.

## Test architecture

| Layer | Purpose | Examples |
| --- | --- | --- |
| Pure/domain | invariants and deterministic algorithms | fingerprints, policy inheritance, state transitions |
| Contract | stable adapter/API behavior | scanner protocol, LiteLLM schemas, GitHub/billing/MCP payloads |
| Database | SQL, transactions and migrations | claims/leases, tenant queries, RLS, upgrade paths |
| Component | one service role with real dependencies | API+PostgreSQL, worker+queue, runner sandbox |
| Security negative | prove fail-closed boundaries | auth, tenant escape, SSRF, webhook, prompt/tool injection |
| Browser journey | customer-visible workflows | signup, install, first review, settings, billing, offboarding |
| System E2E | full stack and external fakes/sandboxes | webhook to GitHub result, restore/upgrade, outage recovery |
| Benchmark/load | quality, latency, resource and cost | detector corpus, scanner workloads, queue bursts |

Tests use a dedicated database and isolated organizations. Destructive fixtures never target a shared
or production database. External contracts use deterministic local fakes plus a small scheduled
sandbox suite against real provider test environments.

## Critical end-to-end journeys

### E2E-01 — Cloud activation

1. Start production-like stack.
2. Sign up through ZITADEL.
3. Create organization and invite a member.
4. Install a fake/sandbox GitHub App and select repository.
5. Configure default branch/profile and optional LiteLLM alias.
6. Deliver signed pull-request webhook twice.
7. Observe deterministic result, optional AI result and GitHub publication once.
8. Triage/suppress a finding and verify audit/usage.
9. Upgrade plan in billing sandbox and verify entitlement.
10. Export then delete tenant and verify teardown across stores.

### E2E-02 — Self-hosted activation and upgrade

1. Start clean Compose bundle with documented bootstrap values.
2. Complete the same organization/GitHub/review journey.
3. Back up PostgreSQL and artifacts.
4. Upgrade from prior supported release using published command.
5. Verify identity, policy, review, findings and audit.
6. Restore backup into clean environment and verify integrity.
7. Run offline/deny-egress review and assert no hidden Cloud call.

### E2E-03 — Failure and recovery

1. Queue review, kill worker during scan and recover lease.
2. Crash/timeout one scanner; preserve other findings and partial status.
3. Disable LiteLLM; complete deterministic stages.
4. Interrupt GitHub publication and reconcile without duplicates.
5. Lose Redis and verify no authoritative product state is lost.
6. Force-push and verify supersession/cancellation.

### E2E-04 — Tenant isolation

1. Create two organizations with overlapping repository/member names.
2. Attempt API, artifact, job, MCP token, audit, usage and support-grant cross-access.
3. Exercise user, worker, application DB, migration and operator roles.
4. Verify application authorization and RLS independently.
5. Confirm telemetry/analytics do not contain source or cross-tenant labels.

## Migration assurance

- Every migration is individually numbered and immutable after release.
- CI creates schema from zero and upgrades each supported prior release.
- Migrations run against the real supported PostgreSQL major/version profile.
- Expand/backfill/contract stages have separate verification and release notes.
- Backfills are idempotent, resumable and bounded; progress is observable.
- Index/constraint creation on material tables has lock/duration analysis.
- Migration failure leaves an actionable state and does not start incompatible application roles.
- Backup/restore is tested before destructive/contract migrations.

Schema review checks tenant ownership, foreign-key deletion behavior, uniqueness scope, status checks,
timestamp/time-zone types, secret storage, JSON necessity, index-to-query evidence and redundant fields.

## Security program

### Threat models

Maintain data-flow and abuse-case models for:

- GitHub manifest, callback, webhook and installation tokens;
- OIDC/session/invitation and tenant authorization;
- custom URLs, SSRF, redirects and DNS changes;
- repository checkout, archives, symlinks and malicious content;
- scanner images/processes, output parsers and offline databases;
- prompts, repository injection, model output and tool loops;
- MCP OAuth, tokens, tool arguments/responses and mutations;
- secrets, encryption keys, logs, artifacts and support bundles;
- billing webhooks, entitlements, usage and fraud/abuse;
- operator console, break-glass and customer support access;
- installation, upgrades, release artifacts and supply chain.

Threat models identify assets, actors, trust boundaries, abuse cases, mitigations, detection, response,
residual risk and owners. They are updated with contract-changing features.

### Secure development and supply chain

- Map development practices to NIST SSDF; do not claim certification from a mapping.
- Enforce dependency advisories, licenses, sources, lockfiles and minimal features.
- Generate SBOM for binaries/images and retain release evidence.
- Use hardened CI identities, protected environments and least-privilege release permissions.
- Sign/attest artifacts with SLSA-compatible provenance where supported.
- Pin actions, base images, scanner images and production charts by reviewed version/digest.
- Maintain vulnerability intake, severity, remediation, exception and emergency release procedures.
- Commission an independent penetration test before public beta and after major trust-boundary changes.

[NIST SSDF](https://csrc.nist.gov/pubs/sp/800/218/final) provides the secure-development baseline;
[SLSA](https://slsa.dev/spec/v1.2/) provides incremental supply-chain provenance goals.

## Observability

OpenTelemetry is the common instrumentation model for traces, metrics and logs.
[OpenTelemetry signals](https://opentelemetry.io/docs/concepts/signals/)

### Required traces

- HTTP request and authentication/authorization decision (without credentials);
- webhook receipt and deduplication;
- job enqueue/claim/lease/attempt;
- checkout/context/index work;
- each scanner and artifact operation;
- LiteLLM and MCP calls with safe alias/tool metadata;
- validation and GitHub publication;
- billing event, entitlement update, export/deletion and support action.

### Required metrics

- request/webhook rate, latency and error code;
- oldest queued job age, ready/running/dead jobs and lease recovery;
- review stage duration/completion/partial/failure by safe dimensions;
- scanner duration, timeout, crash, output size and resource class;
- model/tool tokens, cost, time, errors and budget decisions;
- GitHub/API provider rate limits and publication reconciliation;
- database pool/query latency, locks, storage and migration status;
- artifact volume/retention/deletion;
- activation funnel, finding actions and quality proxies;
- usage/entitlement/billing reconciliation;
- support access and privileged operation counts.

Tenant labels use non-secret stable IDs with cardinality limits. Repository names, source paths,
emails, prompts, findings, tokens and URLs are not metric labels.

## Provisional service objectives

Targets begin provisional and are recalibrated from beta evidence without weakening contractual
commitments silently.

| Indicator | Public-beta objective | Notes |
| --- | --- | --- |
| Authenticated API + webhook acceptance | 99.9% monthly availability | excludes documented maintenance before GA contract |
| Verified webhook durable acceptance | P95 <= 2 seconds | scanner work is asynchronous |
| Queue age under normal capacity | P95 <= 30 seconds | segment burst/degraded periods |
| First deterministic progress/result | P95 <= 60 seconds for defined normal PR class | publish exact workload class |
| Review completion | profile/repository-size objectives | no misleading single number |
| Required-stage completeness | 100% accurately represented | partial must never appear clean |
| Cross-tenant access | zero known path/incidents | immediate stop condition |
| Backup restore success | 100% scheduled exercises | with measured RPO/RTO |

Initial recovery objectives to validate: Cloud PostgreSQL RPO <= 15 minutes and core service RTO <=
4 hours; self-hosted objectives depend on the documented backup profile. These are not contractual
until exercises and business approval confirm feasibility.

## Quality evaluation

The benchmark corpus contains clean and defective pull requests across supported languages and risk
types, with expected location, root cause, severity range and acceptable alternatives. Include
real-world open-source cases only with licensing/provenance recorded.

Measure:

- precision and recall on labelled cases where meaningful;
- actionable/accepted, dismissed, suppressed and duplicate rates;
- invalid/changed-line location rate;
- evidence/citation validity;
- false-clean rate for required stages;
- latency, tokens, model cost, scanner resource and artifact size;
- differential behavior across versions/models/prompts/tools;
- variance and reproducibility.

A new detector/model/prompt does not ship because it finds more. It must improve the agreed quality
envelope without unacceptable noise, cost or latency.

## Performance and capacity

Define workload classes by pull-request files/lines, repository size, language mix, profile and enabled
tools. Load tests include steady traffic, webhook burst, one noisy tenant, slow provider, scanner
resource contention and database failover/restart.

Capacity plans use oldest-job age and per-stage saturation rather than CPU alone. Autoscaling has
maximum spend/concurrency guardrails. Each plan maps included usage to tested capacity and marginal
cost. Performance changes require representative measurement; microbenchmarks alone cannot justify
architecture changes.

## Privacy and data assurance

Maintain a data inventory with classification, tenant owner, purpose, collection source, storage,
encryption, access, recipients/subprocessors, retention, export and deletion. Validate:

- source and prompts are excluded from product analytics;
- sensitive fields are encrypted with key rotation strategy;
- provider/model data-use settings match published claims;
- deletion covers PostgreSQL, artifacts, caches, search/index, backups and external integrations under
  documented timelines;
- support and break-glass access is reportable to the customer where promised;
- non-production uses synthetic/redacted data.

## Release gates

Every release:

- Rust fmt, Clippy, tests, audit, deny and release build;
- frontend lint, tests, build and critical browser journey;
- OpenAPI compatibility and migration-from-supported-version tests;
- Compose smoke test and image vulnerability/license/SBOM checks;
- secret scanning, workflow lint and provenance generation;
- change-specific security, tenant, failure and rollback evidence;
- release notes, compatibility matrix and known limitations.

Beta/GA additionally require the stage gates in the commercial launch plan, recovery/security drills
and named acceptance of residual risks.

## Risk register

| Risk | Leading indicator | Mitigation | Stop/escalate condition |
| --- | --- | --- | --- |
| cross-tenant data access | late/global lookups, missing ownership | tenant-first APIs, negative tests, RLS | any credible path |
| scanner escape/resource abuse | runner limit/egress violations | isolation, non-root, limits, digest policy | reproducible boundary bypass |
| false clean review | required stage missing but green | explicit completeness/state model | any production occurrence |
| AI noise/loss of trust | dismissal/invalid-location rise | evidence validation and benchmark promotion | sustained target breach |
| model/scanner margin loss | high P95 cost per useful review | quotas, routing, profiles, pricing | structurally negative plan margin |
| migration/data loss | long locks, failed upgrades | expand/contract, restore rehearsals | cannot restore within objective |
| Cloud/on-prem product fork | conditional domain paths | capabilities and shared E2E | incompatible semantics/release |
| identity/provider outage | login/setup failures | existing-session policy, diagnostics, runbooks | unsafe fallback proposed |
| billing entitlement drift | reconciliation mismatch | provider-neutral ledger, idempotency | incorrect charge/block at scale |
| support privacy exposure | ad hoc DB/source access | support grants and redacted bundles | unaudited customer-data access |
| dependency/supply-chain compromise | unpinned artifact/advisory | SBOM, provenance, pinning, response | unverified release dependency |
| overbuilding before validation | low activation/retention | stage gates and outcome metrics | expansion before core gate |

The risk register is reviewed at each milestone, beta gate and material incident.
