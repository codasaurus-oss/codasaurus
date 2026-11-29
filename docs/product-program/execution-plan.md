# Execution Plan

See the [implementation checklist](implementation-checklist.md) for package status and remaining work.

## How to execute

Work is organized into milestones and work packages. IDs are stable for issues, commits and release
notes. Packages may run in parallel only when their dependencies and shared schema/API contracts are
settled. Every package includes design/ADR updates, migrations, backend, frontend, tests, telemetry,
documentation and cleanup when applicable.

Priority meanings:

- **P0:** blocks safe product operation or all later work.
- **P1:** required for design-partner use or launch.
- **P2:** required before GA but can follow proven core value.
- **P3:** expansion after GA evidence.

## Milestone 0: Freeze the contract and establish a trustworthy baseline

Goal: make the current system measurable and protect behavior before structural changes.

### M0-01 — Baseline and repository hygiene (P0)

Status: complete (2026-11-27). Evidence: [implementation baseline](implementation-baseline.md).

Dependencies: none

- Reconcile README, AGENTS, architecture and actual migration paths/configuration.
- Inventory public APIs, schema, environment variables, secrets, background jobs and external calls.
- Remove only proven dead code/config/tests; retain regression coverage for critical behavior.
- Classify tests by contract, integration, security, migration, E2E or redundant implementation detail.
- Record current review fixtures, latency, completion/failure and finding-quality baselines.
- Add a documentation link/structure gate for this program.

Exit evidence: clean CI baseline; current-state inventory; benchmark corpus; no unexplained schema or
configuration path; unrelated user changes preserved.

### M0-02 — Contract and decision records (P0)

Status: complete (2026-11-27). Evidence: [ADR 0002](../adr/0002-tenant-identity-authorization.md),
[ADR 0003](../adr/0003-durable-review-execution.md),
[ADR 0004](../adr/0004-scanner-evidence-isolation.md),
[ADR 0005](../adr/0005-litellm-mcp-authority.md), and
[ADR 0006](../adr/0006-api-data-release-contract.md).

Dependencies: M0-01

- Accept ADRs for tenancy/RLS, authorization, job state, scanner sandbox, finding identity, artifacts,
  model/tool authority, data retention and deployment parity.
- Establish API versioning, error, pagination, idempotency and deprecation conventions.
- Define supported release/upgrade window and feature-flag lifecycle.
- Define product analytics events with privacy classification.

Exit evidence: ADR set accepted; OpenAPI baseline captured; capability-to-test ownership assigned.

### M0-03 — Observability and correlation foundation (P0)

Status: complete (2026-11-27). Evidence: [observability contract](../operations/observability.md)
and [baseline dashboard](../../deploy/observability/grafana/dashboards/codasaurus-overview.json).

Dependencies: M0-01

- Add OpenTelemetry trace/metric/log abstraction and OTLP export configuration.
- Create correlation IDs across HTTP, webhook, queue and GitHub operations.
- Define redaction and safe-attribute rules before adding tenant identifiers.
- Establish local trace/metric validation and production dashboard-as-code location.

Exit evidence: one current review trace; secrets/source absent from telemetry; baseline dashboards.

## Milestone 1: Tenant and identity spine

Goal: make every product action safely organization-owned before commercial or feature expansion.

### M1-01 — Organization schema and migration (P0)

Status: expansion implemented with composite foreign keys for repositories, reviews, and findings.
Sessions bind to an active organization, and organization membership, invitation and audit rows
support multiple organizations. Migration 0050 scopes review comments and SHA claims, and workers
carry the job's organization through repository lookup and installation authorization. Signed
installation status changes use the recorded owner. Migration 0052 scopes learned rules and
finding dismissals for dashboard moderation, workers and GitHub feedback. Migration 0053 scopes
deterministic and semantic indexes. Repository discovery and admission, MCP credentials and
other tenant settings still need their ownership cutover.
The [organization migration runbook](../operations/organization-migration.md) records the
compatibility boundary and the work required before enabling a second tenant.

Dependencies: M0-02

- Add organizations, memberships, teams, team memberships and organization invitations.
- Add organization ownership to GitHub installations, repositories, reviews, jobs, findings,
  learning, indexes, MCP connections, settings and audit.
- Backfill through a bootstrap organization, update unique constraints, then enforce non-null/FKs.
- Add migration upgrade/downgrade-boundary and real-PostgreSQL tests.

Exit evidence: no tenant-owned durable table lacks ownership; upgrade from current schema succeeds;
cross-tenant fixture data can coexist without uniqueness collisions.

### M1-02 — Membership authorization (P0)

Status: dashboard sessions resolve the selected organization membership and its role. Members can
create and switch workspaces from the dashboard. Roster reads, role changes and removal use the
active organization. Removing membership revokes that workspace's sessions. A Chromium journey
against the real backend and fresh PostgreSQL verified workspace creation, switching and denial
of instance settings from a secondary workspace. Repository
reads, updates and deletion, review reads, finding exports, audit reads and dashboard rollups use
that organization in their SQL predicates. New invites can delegate repository editing and finding
moderation, with matching controls in the dashboard. The instance operator grant controls OIDC
settings, setup admin and operator transfer. Compatibility routes for global settings, GitHub
and MCP require the instance workspace. Remaining work includes repository sync,
team/repository assignments and tenant ownership for those compatibility routes.

Dependencies: M1-01

- Replace instance-global role evaluation with active membership context.
- Implement capability presets and repository assignment checks.
- Centralize authorization decisions and safe not-found/forbidden behavior.
- Separate platform operator grants and break-glass policy.
- Add exhaustive role/capability and cross-tenant negative tests.

Exit evidence: all tenant routes/jobs require explicit organization; no handler performs global object
lookup followed by late tenant check; operator permissions cannot be granted by tenant owners.

### M1-03 — ZITADEL identity lifecycle (P0)

Status: OIDC account resolution uses verified issuer and subject. Verified email invitations enroll
accounts only in the invited organizations. Multiple outstanding invitations for one workspace
are consumed together. The [migration runbook](../operations/organization-migration.md) covers
legacy account linking and signed ZITADEL events. Migration 0049 handles provider deactivation,
reactivation and removal with a persisted event sequence and session revocation. Migration 0051
handles signed OIDC back-channel logout by provider session or subject and blocks delayed
callbacks from recreating revoked sessions. Chromium with ZITADEL v4.20.2 verified sign-in,
workspace creation and switching, verified invite enrollment, and session revocation on local
membership removal. Live provider-initiated revocation remains open.

Dependencies: M1-01, M1-02

- Use stable issuer/subject identity and remove production local-password authority.
- Implement signup/sign-in, membership discovery, organization creation/join and logout/revocation.
- Reconcile ZITADEL deactivation/deletion events with local membership state.
- Preserve bootstrap/break-glass recovery without exposing it to normal users.

Exit evidence: new, invited, suspended and multi-organization users pass E2E; secrets/session state are
revoked within documented bounds.

### M1-04 — Tenant defense in depth (P1)

Dependencies: M1-02 and complete tenant-query migration

- Introduce transaction-scoped tenant context.
- Add PostgreSQL RLS policies using a non-owner, non-`BYPASSRLS` application role.
- Test worker, migration, support and administrative role behavior explicitly.
- Add query/policy regression tests and an emergency rollback procedure.

Exit evidence: application and RLS layers independently block representative cross-tenant reads and
writes; migrations/backups operate through separate controlled roles.

## Milestone 2: Complete activation and GitHub lifecycle

Goal: a customer reaches a useful first review without operator intervention.

### M2-01 — Platform bootstrap separation (P0)

Status: setup reports GitHub configuration only when the app credentials and webhook signing
secret are present. Production configuration validation and deployment restart acceptance
remain open.

Dependencies: M0-02, M1-03

- Separate operator readiness from authenticated customer onboarding.
- Minimize environment contract and validate production security requirements.
- Persist readiness without storing provider credentials in tracked configuration.
- Make LiteLLM optional for deterministic first review while clearly presenting its state.

Exit evidence: clean volume starts; restart resumes; invalid production configuration fails early.

### M2-02 — GitHub installation ownership (P0)

Status: installation ownership is enforced during sync and bot token issuance. Signed webhook
events record suspension and removal and deactivate repositories detached from an installation.
The repository dashboard distinguishes GitHub suspension or removal from a local pause.
The manifest registration callback uses single-use browser-bound state, and the wizard accepts a
GitHub organization. Post-install callback binding and live onboarding remain open.

Repository sync checks GitHub's installation pages and distinguishes empty, unavailable, and
partially synced installations in the dashboard.
Repository sync and review intake preserve the stored GitHub repository identity when GitHub
reuses a name. Sync reconciles renames and GitHub owner transfers when the destination installation
is active and both installations belong to the same workspace. It keeps the local repository ID,
review history, branch override, settings and pause state. An older sync or delayed installation
webhook cannot move a reconciled repository back to its previous name. The worker verifies the
fetched pull request's base repository before reviewing.

Dependencies: M1-02, M2-01

- Model installation identity, permissions, organization ownership and lifecycle.
- Implement manifest/install callback with state binding and GitHub organization selection.
- Explain missing organization visibility/approval and suspended/uninstalled states.
- Make repository sync idempotent across add/remove/rename/transfer.

Exit evidence: personal and organization installation cases are tested; duplicate callbacks/webhooks
are harmless; no installation can be claimed by another tenant.

### M2-03 — Repository policy model (P0)

Status: completed reviews record a versioned snapshot of review check toggles, gate conditions,
severity and limits, posting options, and inference enablement. Review details expose the revision
and the snapshot through the API. The dashboard displays the revision. Older reviews have no
revision. Re-reviewing the same commit updates its existing result and revision together.
The repository detail API and dashboard preview use the worker's resolver and show the sources
of review strictness, gate rules, and gate enforcement. Migration 0042 moves the existing
review profile into versioned organization defaults. Policy for the remaining settings and
migration of the raw repository configuration are open.

Dependencies: M2-02

- Create versioned organization defaults and repository overrides.
- Add default branch, profile, gate/comment, model/scanner, retention and integration policy.
- Expose effective values and inheritance source through a versioned API.
- Migrate current repository configuration and remove duplicated raw settings.

Exit evidence: UI/API show effective policy; historical reviews retain policy version; schema has no
redundant authoritative configuration fields.

### M2-04 — Resumable onboarding experience (P0)

Status: the first-run wizard is available until an owner exists. When configuration is
incomplete after bootstrap, an owner can sign in and recover from Settings. The organization-first
flow, first-review handoff, and live Compose and Cloud-like journeys remain open. The recovery
path passed in Chromium against a running Codasaurus instance with fresh PostgreSQL and Redis.

Dependencies: M2-01, M2-02, M2-03

- Build organization-first wizard with readiness, identity, GitHub, repository, policy, optional AI
  and first-review stages.
- Persist step state and preserve previously entered LiteLLM configuration in Settings.
- Add blockers, progress, skip/resume and success handoff to the dashboard.
- Add accessibility and responsive behavior.

Exit evidence: Playwright journey passes against a real backend in Cloud-like and Compose modes;
first deterministic review needs no environment edit or operator database action.

## Milestone 3: Durable review and scanner platform

Goal: produce complete, explainable and failure-isolated review results.

### M3-01 — Review plan and state machine (P0)

Status: PostgreSQL verifies the connected repository and installation while recording a signed
delivery and enqueuing its review. The worker records a job as superseded when the pull request
head has already moved by the time it fetches the pull request. GitHub review and approval
requests name the reviewed commit explicitly. The pipeline checks GitHub again after scanning and
releases its claim if the head changed before publication began. The persisted review plan,
fairness, and reconciliation of changes during or after publication remain open.
New queue entries bind to the connected repository ID and deduplicate by it. The worker resolves
the current name and installation from that ID. Older name-keyed jobs remain readable.
The version-aware dependency scan follows OSV pagination. If it cannot complete, the review
uses the queue's retry and dead-letter path before reporting a clean result or approving the PR.
Publishing available findings with an explicit partial-scan result remains open.
Expired queue leases consume their attempt budget. A job that expires on its last attempt
is dead-lettered and can be replayed by an operator.
A reclaimed job waits while another worker's claim for the same SHA is active. The wait
does not consume a review attempt. After the claim expires, the retry can take ownership
and complete the review. Workers can complete or release only their own SHA claims.
Check publication requires a successful lookup before creating a run and scopes that lookup
to the app when its numeric ID is configured. Reruns only append annotations GitHub has not
already recorded. Failed mutations do not trigger additional writes in the same execution.
Migration 0045 commits pending GitHub check output with the review result. Queued retries
resume from that output before scanning or calling a model. The worker confirms the current
head and repository before publication and clears the checkpoint atomically with SHA
completion. Other GitHub publication and live-provider acceptance remain open.
[GitHub Checks API](https://docs.github.com/en/rest/checks/runs)

Dependencies: M0-02, M1-01, M2-03

- Persist review plan, stages, immutable commit/policy identity and status transitions.
- Harden idempotency, leases, heartbeats, retry, dead-letter, supersession and cancellation.
- Add per-tenant fairness and concurrency controls.
- Reconcile idempotent GitHub check/comment publication.

Exit evidence: crash/recovery, force-push, replay and partial-publish tests pass; queue never produces
a false clean result.

### M3-02 — Finding/evidence domain (P0)

Status: persisted model judge rationales use the finding redactor, and the review API applies
it to historical rationales on read. Persisted line numbers are range-checked. GitHub check
annotations apply the same redactor before truncation. Check creation errors omit the provider
response body. The evidence schema, historical storage cleanup, and artifact lifecycle remain open.

Dependencies: M3-01

- Normalize provenance, severity, confidence, policy effect, fingerprint and validation.
- Add scan runs, artifacts, triage assignment, dismissal and expiring suppression.
- Implement object storage with checksums, retention and authorized download.
- Migrate existing findings/dismissals and eliminate duplicate fields/tables after compatibility.

Exit evidence: stable fixture fingerprints; deduplication explains merged provenance; secrets are
redacted across database, artifact, API, comment and telemetry paths.

### M3-03 — Scanner adapter contract (P0)

Dependencies: M3-01, M3-02

- Define capability/request/result protocol and fake-scanner conformance kit.
- Put existing detectors behind the adapter without behavior loss.
- Add per-adapter timeout, cancellation, output and failure reporting.
- Build benchmark/normalization fixtures and scanner admission checklist.

Exit evidence: built-in adapter output is differentially equivalent; malformed/crashed fake tools are
isolated; every result has exact tool/config provenance.

### M3-04 — Isolated scanner runner (P0)

Dependencies: M3-03

- Implement runner process/container lifecycle and resource profiles.
- Enforce read-only repository input, scratch isolation, non-root, limits and deny-default egress.
- Add signed/digest-pinned tool manifest and offline cache/database strategy.
- Add runner metrics, cancellation and safe raw-report collection.

Exit evidence: adversarial integration suite proves file, process, network, resource and output
boundaries; unapproved tool digest cannot run.

### M3-05 — Initial external scanner portfolio (P1)

Dependencies: M3-04

- Integrate OSV/OSV-Scanner, Gitleaks, SBOM generation and zizmor one at a time.
- Benchmark incremental signal, false positives, latency, resource use and licensing.
- Add Semgrep/IaC only behind opt-in after passing admission.
- Expose profile expectations and per-tool failure in UI/API.

Exit evidence: each admitted scanner has pinned provenance, fixtures, benchmark decision and kill
switch; default profile meets agreed latency/noise envelope.

## Milestone 4: Trustworthy AI, context and actions

Goal: make AI useful and agentic without transferring authorization or truth to the model.

### M4-01 — LiteLLM contract consolidation (P0)

Status: the LiteLLM gateway uses model-scoped virtual keys for gateway-managed inference.
Model-policy coverage, retry ownership, usage metadata, and the package acceptance tests remain open.

Dependencies: M3-01, M3-02

- Remove provider-specific/dead paths and enforce one gateway boundary.
- Separate model aliases from providers; persist approved model policy and encrypted credential refs.
- Version prompts/output schemas and consolidate retry responsibility with LiteLLM.
- Record budget, tokens, cost, latency, cache/routing and failure provenance.

Exit evidence: offline zero-egress test; provider contract tests; setup/Settings round-trip preserves
configuration; no credential appears in logs/API.

### M4-02 — Evidence-bounded review synthesis (P0)

Dependencies: M4-01, M3-02, repository context/index contract

- Build deterministic context bundles from diff, symbols, policy and scanner evidence.
- Validate structured output, locations, evidence, duplicates and severity/confidence.
- Render AI findings distinctly from deterministic blockers.
- Evaluate prompt/model changes on the benchmark corpus before promotion.

Exit evidence: regression report shows precision/location/cost/latency; invalid output cannot publish;
AI outage preserves deterministic review.

### M4-03 — MCP connection platform (P1)

Status: the MCP API exposes server management and OAuth discovery, callback, and token storage.
The complete token lifecycle, tool capability and audit policies, and cross-tenant acceptance remain open.

Dependencies: M1-02, M4-01

- Unify catalog and custom MCP entries with add/edit/remove and safe defaults.
- Implement OAuth discovery/callback/token lifecycle where supported.
- Add tool discovery, capability/risk classification, allowlists and audit.
- Replace duplicate Jira/Linear credential flows where MCP meets lifecycle requirements; retain a
  native adapter only where documented gaps require it.

Exit evidence: review agent can use approved read-only tools by default profile; cross-tenant token,
prompt injection, SSRF, size/time and revocation tests pass.

### M4-04 — Human-approved actions (P1)

Dependencies: M4-02, M4-03

- Define typed action registry and exact-argument approval tokens.
- Add ticket creation first, then draft remediation branch/commit only after security review.
- Make approval expiry, capability, actor and external result auditable.
- Add reconciliation for partial external success.

Exit evidence: model cannot mutate without valid approval; changed arguments invalidate approval;
replay does not duplicate external action.

## Milestone 5: Team product and operations

Goal: operate Codasaurus reliably and give customers complete governance before monetization work.

### M5-01 — Product-native administration (P1)

Dependencies: M1-02, M2-03, M3-02

- Finish member/team/repository/integration/audit/data owner surfaces.
- Simplify advanced settings with grouped typed forms and progressive disclosure.
- Build daily dashboards around review status, coverage, quality, latency and remediation.
- Add empty/error/loading/accessibility states and generated contract validation.

Exit evidence: owner completes all normal administration without raw JSON, environment or database
access; unauthorized controls/routes are absent and server-denied.

### M5-02 — Operator console and support (P1)

Dependencies: M0-03, M1-02, M3-01

- Build `/ops` health, queue, failure, version, migration, rollout and usage views.
- Add customer-approved/time-bound support grants and redacted diagnostic bundles.
- Implement safe retry/cancel/reconcile actions with reason and confirmation.
- Create runbooks and ownership for every operator action.

Exit evidence: common incidents are diagnosed without direct database access; support access expiry
and audit are tested; destructive actions are fail-closed.

### M5-03 — Data lifecycle (P1)

Dependencies: M1-01, M3-02, M5-01

- Create data inventory, retention schedules, export and deletion workflows.
- Implement credential rotation/revocation and artifact lifecycle rules.
- Add legal hold abstraction only when contractual need is defined.
- Publish privacy/model/subprocessor behavior for review.

Exit evidence: export/deletion E2E across PostgreSQL, object storage, Redis caches and integrations;
retention job is bounded and auditable.

## Milestone 6: Packaging, assurance and launch

Goal: prove the product can be launched, operated, upgraded and supported.

### M6-01 — Reproducible packaging (P0)

Status: Rust builds use the Swagger UI assets pinned in the Cargo lockfile. Release builds keep
symbols on build-time libraries so macOS can load them. The Docker context is restricted to
build inputs. Exported-context tests verified that environment files, private-key fixtures,
host dependencies and local build outputs are excluded. The release image ran as a non-root
user and served the built dashboard and backend through Compose. Air-gap, Helm, and restore
acceptance checks remain open.

Dependencies: stable process roles and configuration contract

- Produce immutable minimal images, SBOMs, signatures/attestations and version metadata.
- Complete Compose preflight, health, backup/restore, upgrade and teardown.
- Build Helm chart for external/managed dependencies and isolated runner pools.
- Add air-gap artifact manifest and offline dependency/scanner database process.

Exit evidence: fresh/upgrade/restore E2E in Compose and Kubernetes; images contain no build secrets;
Cloud and self-hosted use identical application artifacts.

### M6-02 — Reliability and disaster recovery (P0)

Status: a PostgreSQL 18 logical backup and restore drill preserved SQLx migration 0044,
row counts for core product data, and validated review job constraints. The
[database recovery runbook](../operations/postgres-recovery.md) covers operator checkpoints
and isolated verification. Multi-service restore and recovery targets remain open.

Dependencies: M0-03, M3-01, M6-01

- Set provisional SLIs/SLOs, error budgets, alerting and capacity thresholds.
- Load/soak webhook, queue, worker, scanner, model and database paths.
- Exercise PostgreSQL/object restore, Redis loss, LiteLLM outage, GitHub outage and regional failover
  assumptions.
- Document RPO/RTO by deployment profile and incident communication.

Exit evidence: recovery exercises meet published targets; SLO dashboard and paging have owners;
failure modes produce correct customer-visible states.

### M6-03 — Security and compliance readiness (P0)

Dependencies: all security-sensitive milestones

- Complete threat models, external penetration test and remediation.
- Establish vulnerability disclosure, security contact, incident response and access review.
- Map controls/evidence to NIST SSDF and a future SOC 2 program without claiming certification.
- Complete DPA/privacy/terms/acceptable-use/support policy with qualified counsel.

Exit evidence: no unresolved critical/high launch blocker; evidence inventory and control owners exist;
public trust material is accurate and approved.

### M6-04 — Documentation and support readiness (P0)

Dependencies: M6-01, supported product behavior

- Publish versioned user, owner, operator, deployment, upgrade, backup, API and troubleshooting docs.
- Add support intake/severity/response process, status page and known-issues policy.
- Validate docs on clean machines/environments.

Exit evidence: an uninvolved tester completes Cloud and self-hosted journeys using published docs;
support drill routes and resolves representative incidents.

### M6-05 — Beta and GA gates (P0)

Dependencies: M5 and M6 packages

- Run internal alpha, design-partner alpha, closed beta and public beta gates.
- Measure activation, review quality, retention, reliability, operating cost and support burden.
- Freeze GA scope; defer features that do not improve a launch gate.
- Run final release, rollback, export/deletion, backup/restore and incident simulations.

Exit evidence: all [Product Launch Plan](commercial-launch-plan.md) gates and
[Assurance Plan](assurance-plan.md) thresholds are met or explicitly accepted by named owners.

## Post-GA expansion (P3)

Consider only from customer and usage evidence:

- GitLab, Bitbucket or Azure DevOps adapters;
- CLI/IDE review surfaces;
- custom roles and policies;
- more scanner packs or verified-secret egress;
- dedicated tenant/region execution;
- narrow service extraction;
- narrowly scoped non-Rust business service where measured delivery benefit exceeds distributed-system
  cost.

## Deferred final planning gate: monetization

Pricing, plans, trials, customer usage metering, entitlements, payments, subscriptions, invoicing,
tax, marketplace billing and license enforcement are outside the active implementation plan. After
Milestone 6 proves the core product journey, review quality, operating cost, Cloud operation and
self-hosted parity, create a separate proposal using measured customer and cost evidence. No active
milestone depends on payment or billing implementation.

## Global definition of done

A work package is complete only when:

1. requirements and threat/tenant implications are explicit;
2. migration and compatibility behavior are tested;
3. Rust and frontend contracts agree;
4. authorization has positive and negative tests;
5. observability and audit are present and redacted;
6. failure, retry, rollback-boundary and cleanup behavior are proven;
7. Cloud and self-hosted behavior is equivalent where required;
8. user/operator documentation is updated;
9. CI gates pass and the final diff has a security/dead-code review;
10. traceability evidence is linked before milestone closure.
