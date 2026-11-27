# Capability Specifications

The words MUST, MUST NOT, SHOULD and MAY are normative. Each requirement includes acceptance
scenarios that become implementation and end-to-end tests.

## CAP-01: Platform bootstrap and readiness

### Requirements

- The platform MUST distinguish infrastructure readiness from customer onboarding.
- Environment configuration MUST be limited to trust boundaries, infrastructure, operator bootstrap
  and feature availability; normal organization/repository policy MUST be browser-managed.
- Readiness MUST report PostgreSQL, Redis, identity, GitHub App, LiteLLM and artifact-store state
  without revealing secrets.
- Setup MUST be resumable and safe to repeat.
- Production mode MUST reject example/default secrets, insecure public origins and incomplete webhook
  verification configuration.

### Acceptance scenarios

1. A fresh Compose deployment becomes ready and exposes signup/sign-in before organization setup.
2. Restarting between setup steps resumes at the first incomplete durable step.
3. An unavailable optional model gateway permits deterministic review but labels AI unavailable.
4. Invalid production secrets prevent readiness with a safe actionable diagnostic.

## CAP-02: Identity, organizations and membership

### Requirements

- ZITADEL MUST authenticate users; Codasaurus MUST authorize organization membership locally.
- A subject MAY belong to multiple organizations and switch active context explicitly.
- Every tenant-owned record MUST have one organization owner.
- Invitations MUST be organization-scoped, single-use, expiring, revocable and audit-recorded.
- Removing or suspending membership MUST revoke new sessions/authorization within the documented
  propagation window without deleting historical actor attribution.
- Cloud and self-hosted MUST share the same membership behavior.

### Acceptance scenarios

1. A new subject creates an organization and becomes its owner.
2. An invited subject joins only the inviting organization with the granted role.
3. A resource ID copied from organization A returns not-found/forbidden in organization B without
   leaking existence.
4. A removed member cannot use an existing session to mutate organization data.

## CAP-03: Teams, roles and authorization

### Requirements

- Authorization MUST evaluate subject, active organization, capability and resource ownership.
- Preset roles MUST have documented capability sets and safe defaults.
- Repository assignments MAY narrow team access; they MUST NOT broaden organization capabilities.
- Platform/operator permissions MUST be separate from tenant roles.
- Authorization denials and privileged changes MUST be auditable.

### Acceptance scenarios

1. A Viewer cannot change repository policy or integrations.
2. A Reviewer can triage findings only for assigned repositories.
3. An organization Owner cannot access `/ops` without an independent platform grant.
4. Changing a role updates effective capabilities and produces an audit event.

## CAP-04: GitHub App and repository lifecycle

### Requirements

- Each GitHub installation MUST belong to one Codasaurus organization.
- Installation discovery MUST show organizations the current user can install into and explain
  missing GitHub ownership/approval.
- Repository sync MUST be idempotent and reconcile added, removed, suspended and renamed repositories.
- Repository configuration MUST include default branch, review profile, comment/gate policy and
  inherited-versus-overridden state.
- Webhook verification MUST fail closed; deliveries MUST be deduplicated and retained for diagnostics.
- Uninstall/suspension MUST stop new reviews and preserve historical records according to retention.

### Acceptance scenarios

1. An owner installs on a selected GitHub organization and selects repositories.
2. A user without GitHub organization authority sees the approval path, not an empty unexplained list.
3. Duplicate delivery IDs do not enqueue duplicate work.
4. Repository rename preserves identity and review history.

## CAP-05: Review policy and profiles

### Requirements

- Policy MUST inherit platform defaults -> organization defaults -> repository overrides.
- Effective policy MUST be inspectable and versioned on every review.
- Fast, Standard, Deep and Custom profiles MUST declare included stages, expected cost/latency and
  failure behavior.
- Gate authority MUST distinguish deterministic blockers, non-blocking findings and AI suggestions.
- Policy changes MUST affect future review plans, not mutate historical results.

### Acceptance scenarios

1. A repository with no override receives the organization profile.
2. The UI explains the source of every effective value.
3. Re-running an old commit under a new policy creates a distinct review plan/version.
4. A failed required scanner makes the review partial/failed, never clean.

## CAP-06: Durable review orchestration

### Requirements

- Review jobs MUST be durable, idempotent, lease-based and bound to immutable head SHA.
- The system MUST support bounded retry, cancellation, supersession, dead-letter inspection and
  tenant-fair concurrency.
- Every stage MUST expose status, timing, attempt and safe diagnostic information.
- Worker termination MUST permit lease recovery without duplicate publication.
- Publication to GitHub MUST be idempotent and reconcile partially completed external operations.

### Acceptance scenarios

1. Killing a worker mid-scan causes safe recovery after lease expiry.
2. A force-push supersedes stale queued/running work and reviews the new head.
3. A poison job reaches a visible terminal state after bounded attempts.
4. Replaying a webhook does not create duplicate checks or comments.

## CAP-07: Scanner adapters and isolation

### Requirements

- Every scanner MUST implement the versioned capability/request/result contract.
- Untrusted scanners MUST run outside the API/review-worker process with declared resource and egress
  policy.
- Tool versions/digests, configuration, duration and status MUST be persisted.
- Timeouts, crashes, malformed/oversized output and cancellation MUST be isolated per scanner.
- A scanner MUST pass license, provenance, benchmark, redaction and failure-isolation admission gates.
- No scanner MAY modify the checked-out repository or execute its build scripts by default.

### Acceptance scenarios

1. A fake scanner timeout terminates only that run and preserves other results.
2. Oversized output is bounded and marked failed with no memory exhaustion.
3. A network-denied scanner cannot make outbound connections.
4. The same fixture produces stable normalized fingerprints across reruns.

## CAP-08: Findings, evidence and triage

### Requirements

- Findings MUST preserve origin, version, rule/advisory, fingerprint, severity, confidence, location,
  evidence, remediation, validation and policy effect.
- Duplicate suppression MUST be deterministic and explainable.
- Triage MUST support assignment, dismissal, reopen and time-bounded suppression with reason/actor.
- Secrets MUST be redacted before storage, model use, telemetry and publication.
- Large/raw evidence MUST use authorized artifact references with integrity and retention metadata.
- Historical findings MUST remain attributable after users, tools or repositories change.

### Acceptance scenarios

1. Two scanners reporting the same root issue retain provenance but show one triage unit.
2. An expired suppression allows a matching finding to reappear.
3. A secret fixture never appears verbatim in API responses, logs or comments.
4. An artifact URL cannot be reused by another tenant or after expiry.

## CAP-09: LLM review through LiteLLM

### Requirements

- Offline/disabled policy MUST prevent any LiteLLM network call.
- All model calls MUST use approved aliases, structured schemas, versioned prompts, bounded context,
  token/cost/time limits and persisted usage provenance.
- Provider-specific routing/retry SHOULD remain in LiteLLM; domain validation MUST remain in Codasaurus.
- AI findings MUST pass location, evidence, duplication and policy validation before publication.
- Model failure MUST preserve deterministic results and produce a visible partial stage.
- Source/data handling policy MUST be visible before enabling a model.

### Acceptance scenarios

1. Offline mode completes deterministic review with zero gateway connection attempts.
2. Invalid model JSON is rejected or safely retried and never published as a finding.
3. Budget exhaustion skips/halts AI while preserving scanner output.
4. Every published AI finding links to the model alias, prompt version and evidence set.

## CAP-10: MCP and external actions

### Requirements

- MCP connections MUST be organization-scoped and support OAuth where the server supports it.
- Each server/tool MUST have an explicit allowlist, risk classification and repository/profile scope.
- Tool arguments and responses MUST be bounded, validated, classified as untrusted and audited.
- Read-only evidence tools MAY run within bounded agent loops.
- Mutating actions MUST require an authorized human approval tied to exact arguments and expiry.
- Ticket connections MUST appear once in the product even if implemented through MCP internally.

### Acceptance scenarios

1. A review agent can discover and call an allowed read-only ticket/document tool.
2. Prompt injection cannot invoke a disabled tool or access another organization token.
3. Editing approved action arguments invalidates approval.
4. Disconnecting OAuth revokes future use and records the action.

## CAP-11: Customer administration and user journey

### Requirements

- Onboarding MUST guide identity -> organization -> GitHub install -> repositories -> policy -> optional
  model/integrations -> first review.
- Progress MUST be durable, resumable and explain blockers with direct remediation.
- The main navigation MUST separate daily review work from owner configuration.
- Advanced settings MUST use progressive disclosure and safe defaults, not a raw key/value editor.
- Owners MUST manage members, repositories, integrations, audit, operational capacity and data.
- Accessibility MUST meet WCAG 2.2 AA for the supported journey.

### Acceptance scenarios

1. A first-time user reaches first review without editing environment files.
2. A skipped optional model step can be completed later in Settings with saved wizard values intact.
3. A keyboard-only user completes onboarding and repository configuration.
4. An unauthorized member never sees enabled destructive controls.

## CAP-12: Deferred monetization boundary

### Requirements

- Pricing, payment, subscriptions, invoices, customer usage metering and billing enforcement MUST NOT
  be implemented as part of the active core-product program.
- Operational resource and cost telemetry MAY be collected for capacity and reliability when it is
  privacy-safe and is not presented as a customer billing ledger.
- Future monetization MUST begin with a separate proposal based on measured product usage, operating
  cost and customer evidence.
- The core design MUST keep review correctness, tenant authorization and self-hosted operation
  independent from any future payment provider or commercial plan.

### Acceptance scenarios

1. Core Cloud and self-hosted journeys contain no payment-provider dependency.
2. Operational telemetry can report resource consumption without customer charges or plan decisions.
3. A future monetization proposal cannot change historical review correctness or tenant ownership.
4. Self-hosted operation remains complete before and after future monetization is considered.

## CAP-13: Product and platform operations

### Requirements

- Traces MUST correlate webhook -> queue -> checkout -> scanners -> LiteLLM -> validation -> publish.
- Metrics MUST cover availability, queue age, review stage latency, errors, quality proxies and cost,
  with tenant-safe dimensions.
- `/ops` MUST require platform authorization and show queues, failures, versions, migrations, feature
  rollouts, usage anomalies and support grants.
- Support access MUST be time-bound, purpose-bound, least-privileged and audited.
- Product analytics MUST avoid source, secrets and high-cardinality personal data.

### Acceptance scenarios

1. An operator follows one correlation ID across the complete review.
2. Queue-age SLO breach alerts before backlog becomes customer-visible failure.
3. Expired support access denies further inspection.
4. A support bundle contains configuration state and diagnostics but no secrets/source.

## CAP-14: Data lifecycle and compliance readiness

### Requirements

- Each data class MUST have owner, purpose, location, retention, deletion and export behavior.
- Organization export MUST be machine-readable, authorized, asynchronous and integrity checked.
- Deletion MUST honor legal/contractual holds and produce a completion record without retaining
  unnecessary source/evidence.
- Backups MUST be encrypted, access-controlled and restored in scheduled exercises.
- Audit records MUST be tamper-evident enough for the stated product claim.
- The product MUST document model providers, subprocessors and source retention/data-use behavior.

### Acceptance scenarios

1. An owner exports organization configuration, audit and findings.
2. Deletion removes tenant artifacts and credentials across stores within the stated window.
3. A backup restore reconstructs a consistent review and artifact reference set.
4. Retention changes apply prospectively and schedule eligible existing data safely.

## CAP-15: Packaging, upgrades and on-premises operation

### Requirements

- Cloud, Compose and Helm MUST consume the same immutable application images and migrations.
- Releases MUST publish digests, SBOMs, provenance, compatibility matrix and upgrade notes.
- Upgrade MUST perform preflight checks, backup guidance and migration locking.
- Supported-version upgrades MUST be tested with representative prior data.
- Air-gapped installations MUST have a documented artifact manifest and no undisclosed outbound call.
- Configuration validation MUST fail early with actionable, redacted errors.

### Acceptance scenarios

1. A fresh Compose install completes the same core journey as Cloud staging.
2. A prior supported release upgrades without losing review, policy or membership state.
3. A failed preflight leaves the old version operable.
4. Network observation of offline/on-premises mode shows only explicitly configured destinations.

## CAP-16: Security and software supply chain

### Requirements

- The program MUST maintain threat models for webhooks, tenancy, auth, SSRF, repositories, scanners,
  models, MCP, secrets and support access.
- CI MUST enforce formatting, linting, tests, dependency/license/source policy and release builds.
- Release artifacts MUST be vulnerability scanned, signed/attested and reproducible where practical.
- Critical vulnerabilities MUST have triage and release-response procedures.
- Security-sensitive actions MUST fail closed and have negative tests.
- Public vulnerability disclosure and security contact processes MUST exist before public beta.

### Acceptance scenarios

1. Invalid webhook signatures, OIDC tokens and cross-tenant access all fail closed.
2. SSRF tests reject private/metadata destinations through every user-supplied URL path.
3. A scanner image not matching an approved digest cannot execute.
4. A release can be traced to source, workflow and dependency evidence.

## CAP-17: API, documentation and supportability

### Requirements

- Supported APIs MUST be versioned and represented by an OpenAPI contract.
- Breaking changes MUST use deprecation and compatibility policy.
- User, administrator, operator, deployment, upgrade, API and troubleshooting documentation MUST be
  versioned with releases.
- Errors MUST have stable codes and safe user/operator remediation.
- Every major workflow MUST have a support runbook and ownership.

### Acceptance scenarios

1. CI detects an accidental breaking API change.
2. A customer follows version-matched upgrade documentation successfully.
3. A stable error code maps to a support article/runbook without exposing internals.
4. Unsupported configuration is rejected before reviews are accepted.
