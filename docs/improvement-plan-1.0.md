# Codasaurus Improvement Plan 1.0

Architecture and commercial launch decisions are governed by
[ADR 0001: Keep Rust as the Codasaurus product platform](adr/0001-rust-product-platform.md) and the
[Product Platform Plan](product-platform-plan-1.0.md). This plan improves one commercial product,
not a hobby project or a collection of customer-specific deployments.

The finalized implementation sequence and launch gates are defined in the
[Codasaurus Product Program 1.0](product-program/README.md). Where phase numbering differs, the
program's milestone dependencies and capability acceptance scenarios govern execution.

Status: proposed architecture and delivery plan  
Scope: Rust backend, review workers, scanner integrations, SaaS product foundations, and the existing React dashboard contract.

The product operating model, configuration boundary, complete customer journey, scanner portfolio,
and release acceptance bar are defined in [Product Platform Plan 1.0](product-platform-plan-1.0.md).

## Executive decision

Codasaurus should become a review orchestration platform, not a collection of tightly coupled
detectors. Keep the existing deterministic detectors as the fast, trusted baseline and introduce a
stable scanner adapter boundary. External tools run as pinned, isolated workers and emit a common
Codasaurus finding format. The LLM is an evidence-producing stage after deterministic analysis; it
is never the source of truth for a security or policy gate.

Do not fork OSV-Scanner, OpenCodeReview, PR-Agent, or Semgrep in the first release of this plan.
Forking would turn upstream release, security, and compatibility work into Codasaurus maintenance.
Use adapters, pinned binaries/images, and upstream contribution first. A fork is justified only by a
small, documented patch that is rejected upstream and has a measured product benefit.

## What the research says

### OSV-Scanner: adopt as an adapter, not a replacement

OSV-Scanner supports source, image, SBOM, JSON/SARIF-style machine output, configuration, offline
databases, and license scanning. It also provides a container image and release compatibility within
the same major version. Its `fix` command is not appropriate for untrusted pull requests because it
can invoke package-manager behavior. See the [official usage guide](https://github.com/google/osv-scanner/blob/main/docs/usage.md),
[license scanning guide](https://github.com/google/osv-scanner/blob/main/docs/license-scanning.md), and
[installation guidance](https://github.com/google/osv-scanner/blob/main/docs/installation.md).
OSV-Scanner is Apache-2.0 licensed ([license](https://github.com/google/osv-scanner/blob/main/LICENSE)).

Recommendation:

1. Keep the current direct OSV API path for low-latency dependency checks.
2. Add an `OsvScanner` worker adapter for complete lockfile/source/SBOM/image scans.
3. Pin the binary or image by version and digest; record the tool version in every scan run.
4. Run it in a read-only, time-limited workspace with bounded CPU, memory, output, and network.
5. Normalize its report into Codasaurus findings and retain the raw report as redacted evidence.
6. Do not expose `fix` to webhook jobs or run it against attacker-controlled repository content.

This gives us better coverage without making a Go executable a compile-time dependency of the Rust
service. A later deployment can move the adapter into a dedicated scanner worker without changing
the review API.

### Alibaba OpenCodeReview: copy the pipeline ideas

OpenCodeReview describes a deterministic-plus-agent design: deterministic file selection, smart file
bundling, fine-grained rule matching, external positioning/reflection, and an agent with tuned tools.
It also separates diff review from whole-file/directory auditing. These are useful architectural
ideas; its benchmark numbers are project-reported and must be validated on our own corpus. The
[README](https://github.com/alibaba/open-code-review/blob/main/README.md) and
[Apache-2.0 license](https://github.com/alibaba/open-code-review/blob/main/LICENSE) are the primary
references.

Adopt the concepts as Codasaurus components:

- deterministic `ReviewPlan` and `ReviewUnit` selection;
- language-aware file bundling and context budgets;
- evidence retrieval (full file, symbols, related files, dependency graph, prior findings);
- post-LLM position validation and reflection;
- separate PR-diff, changed-file, and scheduled whole-repository scans;
- a strict noise budget so low-confidence suggestions do not block a merge.

Do not embed the CLI as a detector until a benchmark proves it improves precision, latency, or cost.

### PR-Agent: borrow the product and provider model

PR-Agent separates command orchestration, shared algorithms/prompts/types, git providers, identity
and secret providers, settings, servers, and test layers. Its request flow dispatches a command,
builds provider context and prompt variables, calls a model, and renders provider-specific output.
See its [architecture guide](https://github.com/The-PR-Agent/pr-agent/blob/main/AGENTS.md). The
project is MIT licensed ([license](https://github.com/The-PR-Agent/pr-agent/blob/main/LICENSE)).

Codasaurus should formalize commands such as `review`, `describe`, `ask`, `improve`, `tests`, and
`security`, each with capability checks and an explicit output contract. Prompt templates should be
versioned files with strict variable validation, not large inline strings scattered through request
handlers. A provider capability matrix should make GitHub the first provider without preventing a
future GitLab or Bitbucket implementation.

### Semgrep and complementary scanners: optional profiles

Semgrep CE provides an open analysis engine and an ecosystem for SAST, supply-chain, secrets, and an
MCP server; the project documents a large community rule registry and `semgrep mcp` integration in
its [repository](https://github.com/semgrep/semgrep). Use it through an adapter and customer-selected
rule packs. Do not silently enable platform-only features or redistribute rules without checking the
applicable license.

Other useful, non-overlapping adapters are:

- [Gitleaks](https://github.com/gitleaks/gitleaks) for high-signal secret detection (MIT);
- [Trivy](https://github.com/aquasecurity/trivy) for containers, IaC, repositories, secrets, and SBOM
  (Apache-2.0);
- [Grype](https://github.com/anchore/grype) for container/filesystem vulnerability scans (Apache-2.0);
- [CodeQL](https://github.com/github/codeql) for deep semantic security analysis (MIT), normally as
  an asynchronous enterprise/deep profile rather than a per-PR default.

These should not all run on every pull request. Tool choice belongs to an org/repository review
profile, with predictable cost and latency.

## Target architecture

## One product, two deployment modes

Codasaurus should have one product workflow for every customer. Hosted SaaS and self-hosted
installations must use the same API contracts, database schema, organization/team model, repository
onboarding, review profiles, scanner adapters, permissions, audit events, and UI. The deployment
mode changes who operates the infrastructure, not how a user uses Codasaurus.

### Shared product contract

The following behavior is mandatory in both modes:

- Zitadel-backed sign-in, organization creation, invitations, teams, and capability-based RBAC;
- GitHub App installation with repository selection, default-branch configuration, and permission
  preview;
- identical Fast/Standard/Deep/Custom review profiles;
- identical LiteLLM model aliases, budget controls, MCP allowlists, scanner execution policies, and
  finding lifecycle;
- identical review status, inline comments, checks, SARIF, suppressions, audit history, exports, and
  retention semantics;
- identical API versioning and frontend behavior, with feature availability determined by explicit
  capabilities rather than deployment-specific forks.

### Deployment modes

| Mode | Operated by | Durable services | Product differences |
| --- | --- | --- | --- |
| Hosted SaaS | Codasaurus | managed PostgreSQL, Redis, object storage, worker pool, LiteLLM, Zitadel | billing, plan limits, hosted support, managed upgrades |
| Self-hosted | customer | Docker Compose or Kubernetes PostgreSQL, Redis, object storage, workers, LiteLLM, Zitadel | customer-operated secrets, upgrades, retention, and capacity |

The hosted service is one production profile of the same application, not a separate codebase. A
self-hosted deployment must be able to run with the same containers and migrations used by the hosted
environment. Avoid SaaS-only branches in domain logic; use deployment capabilities and policy
configuration at the boundary.

### Packaging and operations requirements

1. Publish versioned, immutable images for the API, worker, scanner runner, frontend, and optional
   LiteLLM gateway. Compose is the reference single-node installation; Helm/Kubernetes follows the
   same images and environment contract.
2. Ship one migration stream with forward-only, transaction-safe migrations and an explicit supported
   upgrade path. Hosted migrations run through controlled deployment jobs; self-hosted migrations run
   through the same image entrypoint or documented command.
3. Keep provider integrations behind configuration: hosted Zitadel/GitHub/LiteLLM defaults are
   convenient, while self-hosted users can supply their own endpoints, credentials, storage, and
   model gateway.
4. Make all external dependencies replaceable: PostgreSQL, Redis, object storage, Zitadel, LiteLLM,
   scanner workers, and MCP connectors must have documented hosted and customer-managed options.
5. Use capability discovery for optional services (object storage, deep scanners, billing, enterprise
   identity) and show a clear setup action when disabled. Never silently change security behavior.
6. Provide an install/upgrade/export/restore flow that is tested in Compose and in a production-like
   multi-worker environment.
7. Keep tenant and organization identifiers in every durable record, even in a single-organization
   self-hosted instance. This prevents a later hosted migration from requiring a data-model rewrite.

### Configuration and licensing boundary

Product behavior belongs in versioned application configuration and database-backed organization
settings. Secrets remain in the configured secret provider; `.env` is only a local bootstrap
mechanism. Hosted plan enforcement, billing, and support integrations are control-plane modules that
can be disabled for self-hosting without removing review functionality.

The self-hosted edition must remain operationally complete: users should not be forced to call a
Codasaurus-hosted endpoint for authentication, reviews, scanner execution, model routing, ticketing,
or data storage. Optional hosted services can reduce setup effort, but every such dependency needs a
documented customer-managed alternative.

### Release compatibility

Each release publishes:

- image digests and a compatibility matrix for PostgreSQL, Redis, Zitadel, and LiteLLM;
- migration notes, rollback boundaries, and backup/restore instructions;
- a Compose smoke test covering signup, organization/team setup, GitHub repository installation,
  review execution, scanner profiles, findings, suppression, audit, and teardown;
- API and frontend contract versions so hosted and self-hosted clients remain aligned.

The acceptance criterion is simple: a user can follow the same journey in both deployment modes and
reach the same review outcome from the same repository commit, subject only to explicitly configured
provider or scanner availability.

```text
GitHub webhook
  -> durable review job (idempotency key: installation/repository/PR/head SHA)
  -> review plan and profile selection
  -> deterministic detectors + external scanner workers
  -> normalized findings and evidence
  -> LLM synthesis through LiteLLM (optional, budgeted)
  -> position/reflection/duplicate validation
  -> policy gate, checks, inline comments, SARIF, and optional ticket/MCP action
  -> audit, metrics, cost, and retention
```

The Rust service remains the control plane and policy owner. Scanner processes are untrusted data
processors, never privileged extensions. Every durable row is tenant-scoped (`organization_id`), and
every worker claim is lease-based and idempotent.

### Scanner contract

Introduce a crate-internal contract before adding integrations:

```text
Scanner::capabilities() -> ScannerCapabilities
Scanner::run(ScanRequest) -> ScanResult

ScanRequest: repository snapshot, diff, profile, limits, cancellation token
ScanResult: tool/version, status, findings, artifacts, raw evidence reference, timings
Finding: stable fingerprint, origin, severity, confidence, location, message, remediation, evidence
```

Persist `scan_runs`, `scan_findings`, `scan_artifacts`, and `finding_suppressions`. Fingerprints
must be stable across reruns and include repository, scanner, rule/advisory identity, and location
only when location is meaningful. Store compressed, redacted raw reports in object storage when they
are large; PostgreSQL stores metadata and a retention-safe reference.

Initial profiles:

| Profile | Default use | Components |
| --- | --- | --- |
| Fast | every pull request | built-in detectors, direct OSV API, secret checks |
| Standard | normal repositories | Fast + OSV-Scanner adapter + Semgrep selected rules |
| Deep | explicit/manual/nightly | Standard + container/IaC scan, CodeQL/Trivy/Grype as configured |
| Custom | enterprise | tenant-approved scanner set and limits |

## Product and user journey

1. A user signs up, creates an organization, and sees a clear local/self-hosted path as well as the
   hosted path.
2. The owner connects Zitadel and GitHub, previews requested permissions, and installs the app on a
   selected GitHub organization/repository rather than granting blanket access.
3. The owner creates teams, invites members, and assigns fine-grained capabilities: manage members,
   install repositories, edit review policy, manage models/secrets, triage findings, manage billing,
   and read analytics.
4. The repository setup screen chooses the default branch, review profile, comment policy, scanner
   packs, LLM model aliases through LiteLLM, data retention, and ticket/MCP connections.
5. The first pull request shows a durable progress timeline: queued, deterministic scans, external
   scans, LLM synthesis, validation, and published results. Deterministic findings appear first.
6. Results provide inline comments, a summary check, SARIF, evidence, confidence, remediation, and
   a clear reason when a finding blocks a merge.
7. Reviewers can assign, dismiss, suppress with a reason and expiry, reopen, or create a ticket via a
   configured MCP connector. Every state change is audited.
8. Owners get repository/team analytics: precision proxy (accepted versus dismissed), duplicate rate,
   scan coverage, time to first finding, P95 review time, cost per PR, vulnerability age, and trend.
9. Billing and usage show seats, repositories, scanner minutes, LLM tokens, storage, quotas, and
   overage behavior before a limit is reached.
10. Export and offboarding cover findings, audit events, configuration, and deletion/retention policy.

## Delivery phases

### Phase 0 — product and safety baseline

Write ADRs for scanner execution, finding identity, tenant isolation, provider capabilities, data
retention, and licensing. Add threat models for untrusted repositories, subprocesses, MCP, SSRF,
secrets, and prompt injection. Define an evaluation corpus from Codasaurus fixtures and representative
open-source pull requests.

Exit criteria: threat model reviewed, license inventory generated, tenant identifiers present in the
schema design, and benchmark metrics defined.

### Phase 1 — review platform foundation

Implement the scanner contract, scan-run persistence, idempotency, profiles, leases, cancellation,
raw-report retention, stable fingerprints, and finding suppression lifecycle. Keep built-in detectors
as the first adapter and add contract tests for every adapter.

Exit criteria: a rerun is idempotent, a failed scanner cannot lose other findings, and a repository
can select Fast/Standard/Deep without code changes.

### Phase 2 — high-precision review pipeline

Implement OpenCodeReview-inspired plan/unit selection, symbol-aware context bundling, evidence
retrieval, position validation, reflection, duplicate suppression, and explicit confidence/noise
policies. Ensure the LLM receives only bounded, labeled evidence and cannot directly change a gate.

Exit criteria: benchmark precision, line-position accuracy, token cost, and P95 latency improve over
the current baseline or the change is rejected.

### Phase 3 — external scanner integrations

3.1 OSV-Scanner adapter (first).  
3.2 Semgrep CE adapter with customer-selected rules.  
3.3 Gitleaks adapter for secret coverage.  
3.4 Trivy/Grype for deep/container profiles.  
3.5 CodeQL only after worker isolation and an enterprise use case are proven.

Each integration requires a pinned version/digest, provenance check, timeout/resource limits, fixture
tests, SARIF/JSON normalization, license review, and a kill switch. No fork is allowed by default.

### Phase 4 — LLM and command product

Turn review operations into a command registry with typed inputs, provider capabilities, versioned
prompts, LiteLLM model aliases, cost budgets, and structured outputs. Add `review`, `describe`, `ask`,
`improve`, `tests`, and `security` incrementally. Keep tools/MCP behind explicit allowlists and
per-tenant budgets; record tool calls as evidence and audit events.

### Phase 5 — SaaS operations

Complete organization/team RBAC, GitHub installation lifecycle, billing/usage metering, quotas,
audit export, retention, support diagnostics, and self-hosted versus hosted configuration. Add
OpenTelemetry traces and per-tenant metrics for queue depth, scan time, model cost, tool failures,
and false-positive proxies.

### Phase 6 — reliability and commercial readiness

Define SLOs, retry/backoff/dead-letter behavior, disaster recovery, migrations/rollback, backup restore
tests, upgrade compatibility, regional deployment, documentation, pricing, trial limits, and support
runbooks. Expand Git providers only after the GitHub path is reliable and measured.

## Quality gates

- Rust formatting, Clippy, tests, audit, dependency policy, documentation, and release build remain
  mandatory.
- Scanner adapters have unit tests, golden normalization tests, timeout/oversize tests, and one
  isolated end-to-end test with a fake tool executable.
- Every detector has a benchmark set with expected fingerprints and severity.
- New review logic is evaluated for precision, duplicate rate, position accuracy, latency, token cost,
  and failure isolation; marketing claims from upstream projects are not acceptance criteria.
- Security tests cover webhook verification, tenant authorization, SSRF, prompt injection, secret
  redaction, subprocess isolation, and MCP permission boundaries.
- The frontend and backend share generated/API-validated contracts for setup, repository policy,
  review status, findings, suppressions, usage, and organization permissions.

## First 30-day implementation backlog

1. ADR-001: scanner adapter and normalized finding schema.
2. ADR-002: external scanner process/container sandbox and provenance.
3. ADR-003: deterministic-plus-agent review plan and evidence contract.
4. ADR-004: organization/team capability model and tenant boundaries.
5. Add `scan_runs`, `scan_findings`, `scan_artifacts`, and suppression migrations.
6. Implement the built-in scanner adapter without changing behavior.
7. Implement the pinned OSV-Scanner adapter and fake-tool contract tests.
8. Add Fast/Standard/Deep profiles and repository-level selection.
9. Add position validation, stable fingerprints, and evidence references.
10. Add benchmark fixtures and a differential report against the current OSV path.
11. Define the command registry and move one LLM command to a versioned prompt/output contract.
12. Add per-tenant scanner/model cost and latency metrics.

The first release should be called successful only when it improves measured review quality and
operational clarity. More scanners, a fork, or more autonomous LLM behavior are not success by
themselves.

