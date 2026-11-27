# Codasaurus Product Platform Plan 1.0

Status: accepted product direction

Companions: [Improvement Plan 1.0](improvement-plan-1.0.md) and
[ADR 0001: Rust product platform](adr/0001-rust-product-platform.md)

Execution source of truth: [Codasaurus Product Program 1.0](product-program/README.md). The program
adds normative capability requirements, dependency-ordered work packages, commercial launch gates,
assurance evidence, and traceability to this product direction.

The detailed onboarding, recurring journeys, navigation, owner administration, operator console, and
visual direction are defined in [Product User Journey and Administration](product-user-journey.md).

## Product definition

Codasaurus is a GitHub-native pull-request review platform. It combines deterministic code review,
security and supply-chain analysis with evidence-bounded LLM review. It must be a complete hosted
SaaS and a complete self-hosted product; deployment ownership must not alter a customer’s journey or
the core review result.

It is not a collection of commands, a generic LLM wrapper, or a dashboard for disconnected scanners.
The product owns the lifecycle from sign-up through GitHub installation, repository policy, durable
review execution, evidence and remediation, governance, usage, and support diagnostics.

## Non-negotiable product decisions

1. **One product contract.** Hosted and self-hosted share API, SPA, schema, migrations, role model,
   review profiles, finding lifecycle, and scanner contracts. Deployment changes the operator, not
   functionality.
2. **Browser-managed tenant setup.** Environment variables configure the platform and infrastructure.
   Authenticated organization owners configure repositories, review policy, models, scanner profiles,
   integrations, users, and billing/usage from the frontend.
3. **Deterministic evidence first.** A finding preserves origin, version, rule/advisory ID, location,
   fingerprint, severity, evidence, and remediation. LLM output is an additional explainable stage.
4. **No fork-first integrations.** Consume external scanner releases through isolated adapters. Fork
   only after a compatibility/security review, a rejected upstream patch, and a measured benefit.
5. **Least privilege by default.** GitHub, MCP, ticketing, model, and scanner permissions are
   capability-scoped, tenant-scoped, auditable, and revocable.
6. **A review fails safely.** Tool, model, queue, or publication failure leaves a visible terminal
   status with retry diagnostics; it never silently marks a pull request clean.
7. **Build a business, not bespoke deployments.** Onboarding, entitlements, billing, support,
   upgrades, telemetry, and enterprise controls are repeatable product capabilities. Customer-specific
   needs become safe configuration available to a market segment, not private forks.
8. **Keep Rust authoritative.** Rust owns tenant policy, durable review state, evidence, usage, and
   audit. Separate process roles by measured load and isolation needs; do not rewrite in Django or
   create microservices before a proven boundary pays for its operational cost.

## Commercial operating model

The product must support acquisition, activation, conversion, retention, expansion, and support—not
only review execution. The shared platform therefore includes:

- product analytics for signup-to-install conversion, time to first review, weekly active
  repositories, finding outcomes, retention, cost-to-serve, and plan expansion signals;
- plans, trials, entitlements, quotas, usage warnings, invoices, and predictable overage behavior;
- tenant-aware support diagnostics, redacted bundles, time-bound audited support access, service
  status, and incident communication;
- privacy, retention, export, deletion, data residency, and enterprise procurement evidence;
- one release train and compatibility policy for hosted and self-hosted customers.

Customer value and business health are reviewed together: review precision, accepted remediation,
coverage and latency sit beside activation, retention, gross margin, support burden, and expansion.
Shipping more findings or scanners is not success when it increases noise or cost without retention.

## Common customer journey

```text
Visit Codasaurus
  -> Sign up / sign in with ZITADEL
  -> Create or join organization
  -> Invite team and assign capabilities
  -> Install GitHub App on selected GitHub organization/repositories
  -> Choose repository defaults and review profile
  -> Connect optional model, ticket, and MCP integrations
  -> Open or synchronize a pull request
  -> Follow live review progress and read evidence-backed results
  -> Triage, suppress with expiry, create ticket, or apply approved remediation
  -> Measure coverage, quality, cost, and security posture
```

This flow is identical for a Codasaurus-operated tenant and a customer-operated instance. A
self-hosted administrator prepares the platform, but every end user uses the same sign-in,
organization, GitHub installation, repository onboarding, and review screens.

| State | Hosted SaaS | Self-hosted | Browser experience |
| --- | --- | --- | --- |
| Platform installed | Codasaurus operates it | operator deploys versioned images | not exposed to ordinary users |
| Identity ready | managed ZITADEL tenant | operator configures customer ZITADEL | sign-up/sign-in works before app setup |
| First organization | user creates or joins one | verified owner creates or joins one | same organization wizard |
| GitHub connected | global Codasaurus GitHub App | operator-provided GitHub App | same installation chooser |
| Repository enabled | owner chooses repositories | owner chooses repositories | same repository wizard |

No production screen may expose raw infrastructure variables or require a user to edit `.env` to
complete normal onboarding.

## Configuration boundary

### Environment: platform bootstrap only

The deployment operator provides infrastructure and trust-boundary values once through a secret
manager or deployment environment:

- public origin, TLS/reverse proxy, cookie/security policy, and email delivery;
- PostgreSQL, Redis, object storage, tracing, metrics, backup, and KMS endpoints;
- ZITADEL issuer/bootstrap configuration and Codasaurus OIDC client;
- GitHub App ID, webhook secret, private-key reference, callback URL, and allowed GitHub hosts;
- LiteLLM administration connection, scanner image registry/digest policy, and sandbox limits;
- encryption-key references, rate limits, retention defaults, and feature availability;
- initial break-glass/platform administrator only.

Environment variables are never the normal place for organization members, repository policy,
provider keys, scanner rules, GitHub installations, user roles, or daily review configuration.

### Frontend: organization and repository policy

The authenticated UI persists organization- and repository-scoped configuration through versioned APIs:

- organization profile, teams, invitations, capabilities, audit/export and retention settings;
- GitHub installations, selected repositories, default branch, merge/check policy, and comments;
- Fast/Standard/Deep/Custom review profiles, adapter versions, rule packs, suppressions, and schedules;
- LiteLLM aliases, approved models, encrypted provider credentials, budgets, and data-use policy;
- ticket and MCP connections, OAuth grants, explicit tool allowlists, and action approval policy;
- SaaS plan/usage presentation for hosted customers and capacity/quota presentation for self-hosters.

Sensitive values are encrypted at rest, read through narrow server-side operations, and represented in
the UI by presence/rotation state—not their stored value.

## Identity, teams, and authorization

ZITADEL is the identity authority. Its production guidance calls for a stable HTTPS domain, service
accounts, and separation of instance administrators from customer roles; Codasaurus follows those
boundaries in both modes. [ZITADEL production guidance](https://zitadel.com/docs/guides/manage/console/administrator-hardening)

Codasaurus authorizes every request locally against organization membership and versioned capabilities:

| Capability group | Examples |
| --- | --- |
| Organization | manage teams, invitations, audit, exports |
| Repositories | install/select repositories, edit review policy, run deep scans |
| Reviews | triage, assign, suppress, reopen, publish approved remediation |
| Integrations | manage GitHub, models, scanner packs, MCP and ticket connections |
| Finance | view usage, manage hosted billing, edit organization budgets |
| Platform | self-hosted maintenance only; never granted through tenant roles |

`Owner`, `Administrator`, `Maintainer`, `Reviewer`, `Developer`, `Security Analyst`, `Billing`, and
`Viewer` are preset collections of capabilities. Custom roles wait until this matrix and audit model
are stable.

## End-to-end review system

```text
GitHub webhook
  -> verify signature + resolve installation/repository/organization
  -> persist idempotent review job and snapshot metadata
  -> checkout immutable base/head snapshots in isolated workspace
  -> build ReviewPlan (changed files, language, policy, cost/latency budget)
  -> run built-in and external adapters in parallel, bounded workers
  -> normalize findings, deduplicate, score confidence, retain evidence
  -> retrieve bounded context for optional LiteLLM synthesis
  -> validate locations, citations, duplicates, and policy before publication
  -> create check run, summary, inline comments, SARIF, and auditable record
```

States are `queued -> planning -> scanning -> synthesizing -> validating -> publishing -> completed`.
Terminal alternatives are `cancelled`, `failed_retryable`, `failed_final`, and `skipped_policy`.
Every state records timestamp, actor/service, reason, attempt, immutable head SHA, and correlation ID.

### Result hierarchy

1. **Blocking deterministic finding:** selected policy threshold is met and GitHub can enforce it.
2. **Non-blocking deterministic finding:** evidence-backed, visible, but cannot block a merge.
3. **LLM finding:** must have code location, evidence, confidence, and duplicate validation. It is
   non-blocking unless an explicit tested policy grants gate authority.
4. **Suggestion/summary:** useful assistance, never represented as a verified defect.

The UI must identify which category produced a result and never blend scanner severity with model
confidence.

## Scanner and analyzer portfolio

Codasaurus needs coverage, not tool accumulation. Each integration must prove incremental value on a
benchmark corpus before it joins a default profile.

| Domain | Candidate | Recommendation | Profile | Key boundary |
| --- | --- | --- | --- | --- |
| Dependency vulnerabilities | OSV API + [OSV-Scanner](https://github.com/google/osv-scanner) | direct API for fast advisory lookup; scanner adapter for source/SBOM/image/license depth | Fast/Standard | never run `fix` on untrusted PRs |
| SBOM/provenance | [Syft](https://github.com/anchore/syft) | create SPDX/CycloneDX artifact for Standard/Deep | Standard/Deep | retain as controlled artifact, not model context |
| Filesystem/container CVEs | [Grype](https://github.com/anchore/grype), [Trivy](https://github.com/aquasecurity/trivy) | benchmark and select one first deep adapter; do not run both by default | Deep | image/filesystem sandbox |
| SAST | [Semgrep CE](https://github.com/semgrep/semgrep) | optional rule-pack adapter with customer-selected versions | Standard/Custom | license/rule-pack review |
| Semantic SAST | [CodeQL](https://github.com/github/codeql), [SonarQube Community Build](https://github.com/sonarsource/sonarqube) | scheduled/deep only; assess deployment cost first | Deep | not per-PR default |
| Secrets | [Gitleaks](https://github.com/gitleaks/gitleaks) | first secret scanner adapter, focused and MIT licensed | Fast/Standard | redact findings before storage/comments |
| Verified secrets | [TruffleHog](https://github.com/trufflesecurity/trufflehog) | research/bring-your-own option; verification causes egress/credential concerns and is AGPL-3.0 | Custom | legal approval and explicit egress |
| IaC | [Checkov](https://github.com/bridgecrewio/checkov) or Trivy | benchmark both; choose based on formats and precision | Standard/Deep | no cloud credentials by default |
| GitHub Actions | [zizmor](https://github.com/zizmorcore/zizmor) | focused workflow adapter for a GitHub-native product | Standard | online audits disabled by default |
| Repo posture | [OpenSSF Scorecard](https://github.com/ossf/scorecard) | scheduled governance signal, never a PR blocker | Scheduled | report individual checks |
| Rust supply chain | [cargo-audit](https://github.com/rustsec/rustsec/tree/main/cargo-audit), cargo-deny | adapter only for Rust repositories | Standard | parse lockfiles outside workspace execution |
| AI orchestration | [OpenCodeReview](https://github.com/alibaba/open-code-review), [PR-Agent](https://github.com/The-PR-Agent/pr-agent) | borrow patterns and benchmark externally; do not embed whole CLIs | Experimental | Codasaurus retains policy/audit ownership |

OSV-Scanner is Apache-2.0 and supports source/image/SBOM scans, configuration, offline databases,
and license scanning. [Official usage](https://github.com/google/osv-scanner/blob/main/docs/usage.md)
Syft produces SPDX and CycloneDX SBOMs under Apache-2.0. [Syft README](https://github.com/anchore/syft)
OpenSSF Scorecard is useful for scheduled posture checks, but it warns aggregate scores are opinionated
heuristics; expose individual signals and remediations. [Scorecard README](https://github.com/ossf/scorecard)

### Scanner admission gate

Every adapter requires: approved license/distribution; pinned digest and provenance; normalization
fixtures; CPU/memory/time/output/concurrency/egress limits; read-only input; stable fingerprints;
benchmark data; redaction/retention; organization kill switch; and end-to-end failure-isolation tests.

## LLM, MCP, and action safety

Repository source, diffs, comments, tickets, docs, scanner results, and MCP responses are untrusted.
Prompt injection can redirect a model with tool/private-data access, so authorization and action
validation must live outside the model. [OWASP guidance](https://owasp.org/www-project-top-10-for-large-language-model-applications/)

- LiteLLM is the sole model gateway. Codasaurus owns model policy, budgets, schemas, retry/circuit
  behavior, provenance, and persisted usage—not provider-specific client paths.
- The model may request only an allowlisted, read-only review tool enabled for that organization and
  repository profile.
- Model output never becomes a shell command, SQL query, HTTP destination, or ticket mutation directly.
- Ticket creation, draft comments, remediation branches, and commits are proposed actions requiring
  authorized human approval. The normal GitHub check/review publication path stays server-authorized.
- MCP OAuth tokens remain in the organization secret store; tool access, arguments, response
  classification, and audit events are enforced outside LiteLLM.
- Secrets are redacted before prompt assembly and excluded from logs and comments.

## Service topology and deployment

```text
Browser SPA + versioned API
  -> ZITADEL identity / GitHub webhook ingress / platform control plane
  -> PostgreSQL + Redis durable queue
  -> review workers (plan, aggregate, publish)
  -> isolated scanner runners (pinned external tools)
  -> LiteLLM gateway (models, budgets)
  -> object storage (reports, SBOMs, exports)
```

Required components are horizontally scalable API/frontend, separate review workers and scanner
runners, PostgreSQL backups/migrations, Redis only for ephemeral coordination, S3-compatible artifact
storage, LiteLLM with separate database and egress policy, hardened ZITADEL, and OpenTelemetry logs,
metrics, traces, alerting, and audit export.

Compose is the developer/small-installation reference. Helm/Kubernetes is the production reference.
Both consume the same pinned images, migration stream, API contract, and environment schema.

The first production topology is a modular Rust system with separately scalable API, review-worker,
and scanner-runner process roles. It is deliberately not a fleet of independently versioned
microservices. Extract a network service only when measurements show distinct scaling, security,
compliance, ownership, or blast-radius requirements that cannot be met by the existing boundary.

Scale decisions follow the bottleneck: API replicas for request traffic, fair review workers for queue
depth, tool-specific pools for scanner resource profiles, LiteLLM controls for model concurrency and
budget, and object storage for large evidence. Database indexes, replicas, and partitioning require
query and workload evidence rather than speculative complexity.

Every tenant-owned row and job carries `organization_id`; authorization begins from explicit tenant
context. PostgreSQL row-level security is added as defense in depth only after tenant ownership and a
non-bypass deployment role are verified. Cross-tenant negative tests remain the primary release gate.

OpenTelemetry correlates webhook ingress through queue, scanners, LiteLLM, validation, and GitHub
publication. Tenant-safe metrics expose queue age, review latency, scanner/model cost, failure and
quality signals so capacity and unit economics can be managed from the same evidence.

## Hosted SaaS control plane

Hosted-only work remains at a narrow boundary: plans, payment/tax/invoices, trials and overages,
metering, customer-approved support access, abuse prevention, SRE, and entitlements. Self-hosted
instances show usage/capacity but disable commercial payment flow; they retain full review, security,
and governance behavior.

## Delivery plan

### Release A — reliable product spine

- Formalize organization/repository ownership and capability authorization.
- Complete resumable setup: platform ready -> identity ready -> organization ready -> GitHub installed
  -> repository configured -> first review completed.
- Publish manifests, secrets model, health checks, migration/backup/restore procedure, and automated
  Compose smoke test.

Exit: hosted-like Compose and hosted staging complete the same scripted browser/API journey and
produce the same expected review result.

### Release B — durable review foundation

- Introduce `ReviewPlan`, scanner adapter contract, normalized findings, scan runs, evidence/artifacts,
  fingerprints, and suppression expiry.
- Move built-in detectors behind the contract without behavior change.
- Add isolated worker/test harness, live status, retry/cancel/supersession, SARIF/check-run guarantees.

Exit: scanner failure cannot lose another scanner’s findings or falsely mark a review clean.

### Release C — high-signal security portfolio

- Ship OSV API/OSV-Scanner, Gitleaks, SBOM, and zizmor in measured profiles.
- Add Semgrep CE and selected IaC scanners behind opt-in organization policy after benchmark.
- Add Rust advisory/license checks without executing untrusted cargo project configuration.

Exit: every enabled tool has benchmark evidence, limits, provenance, and a user-visible failure path.

### Release D — trustworthy AI review

- Separate deterministic context selection from LLM synthesis.
- Version prompts/output JSON, validate locations/citations/duplicates, and enforce model budgets.
- Add read-only MCP evidence tools before human-approved write actions.

Exit: the model cannot bypass authorization or gate policy; each AI finding is reproducible from evidence.

### Release E — team product and commercial operations

- Deliver invitations, capabilities, audit, retention, export, analytics, usage, and entitlement UI.
- Establish SLOs, runbooks, disaster recovery tests, security review, privacy/deletion workflow, and
  redacted support bundles.

Exit: hosted and self-hosted organizations complete the full review/governance journey without a code fork.

### Release F — staged commercial launch

- Pass internal alpha, design-partner alpha, closed beta, public beta, and general-availability gates
  defined in [ADR 0001](adr/0001-rust-product-platform.md).
- Validate plan packaging and willingness to pay with measured usage and support cost before locking
  long-term pricing.
- Publish security, privacy, data handling, support, status, upgrade and compatibility commitments.
- Exercise incident response, backup restore, release rollback, tenant export/deletion, abuse handling,
  and customer-approved support access.
- Publish immutable images, SBOMs and build provenance, and align the development lifecycle with NIST
  SSDF and SLSA.

Exit: paid customers can onboard, receive value, understand usage and limits, obtain support, upgrade
or leave safely, while Codasaurus can operate the service within measured reliability and margin goals.

## Production acceptance scorecard

- Fresh install to first review passes an end-to-end test for hosted-like and self-hosted configurations.
- Tenant isolation, webhook signature failure, GitHub idempotency, secret redaction, scanner isolation,
  and LLM/MCP prompt-injection boundaries each have negative tests.
- Every profile publishes expected latency/cost/coverage and visible progress/failure diagnostics.
- Backup/restore and migrations are tested from the prior supported release.
- Rust, frontend, API-contract, Compose, and isolated full end-to-end gates are green.
- Release artifacts are pinned and carry upgrade notes, compatibility matrix, and provenance where available.
- Activation, retention, cost per completed review, model/scanner spend, support burden, and plan
  entitlement behavior are observable per tenant without exposing customer source or secrets.
- Commercial launch gates include billing sandbox/production checks, privacy/export/deletion,
  incident communication, support access, and restore/rollback exercises—not only CI success.

## Immediate decisions

1. Treat this document as the product contract for future backend and frontend changes.
2. Implement Release A before adding more detectors or autonomous agent behavior.
3. Build the scanner adapter/test harness before integrating OSV-Scanner, Semgrep, or another tool.
4. Select tools by licensing review and benchmarks, not stars or trend.
5. Keep the Rust control plane authoritative for tenancy, policy, review state, evidence, and audit;
   external tools remain replaceable analyzers.
6. Use [ADR 0001](adr/0001-rust-product-platform.md) as the architecture and commercial-launch
   decision record; revisit it only with measured delivery, reliability, scale, or unit-economics data.

