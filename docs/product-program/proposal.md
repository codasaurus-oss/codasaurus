# Proposal: Commercial Product and Dual-Deployment Program

## Why

Codasaurus already has substantial review logic: GitHub webhooks, durable review jobs, deterministic
detectors, an LLM gateway, MCP support, repository indexing, authentication, settings and a React
dashboard. It is not yet a launchable multi-tenant business platform.

The current schema begins with global `users`, `repos`, `reviews`, configuration and audit records.
Capabilities were added to users, but organizations, memberships, teams, artifacts, scanner runs,
support access and tenant-owned secrets do not yet form a coherent
domain. The current API also exposes instance-oriented setup and settings flows. Building billing or
adding more scanners on top of that foundation would multiply migration and authorization risk.

The program therefore changes the order of work: establish the shared product contract and tenant
spine, complete the install-to-first-review journey, formalize review/scanner evidence, then add
commercial operations and launch controls.

## Business outcome

Codasaurus becomes a credible alternative for engineering organizations that need trustworthy pull
request review with deterministic security evidence and optional AI assistance, while retaining the
ability to run inside customer-controlled infrastructure.

The business must be able to acquire, activate, convert, retain, support and expand customers with
repeatable processes. Customers must be able to evaluate value quickly, understand what data leaves
their boundary, control cost and noise, prove governance, and leave with their data.

## Target customers and jobs

### Initial ideal customer profile

- software teams using GitHub and pull requests as the merge control point;
- approximately 10–250 active contributors, where review delay and inconsistent quality are visible;
- security- or compliance-conscious teams that value evidence and deployment choice;
- platform/engineering leaders willing to standardize repository policy;
- open-source maintainers as a product-quality and distribution channel.

The program does not initially optimize for every Git provider, individual IDE coding, generic CI
orchestration, or large-enterprise regional architectures. Those are expansion decisions after the
GitHub product achieves reliable adoption and economics.

### Customer jobs

1. Catch actionable correctness, security and supply-chain issues before merge.
2. Reduce reviewer effort without flooding pull requests with low-confidence comments.
3. Apply consistent review policy across repositories and teams.
4. Explain why a finding matters and how it can be remediated.
5. Measure review coverage, quality, latency and cost.
6. Keep source, credentials and model/tool access within an acceptable trust boundary.
7. Operate or procure the product with predictable upgrades, support and governance.

## Product promise

For every reviewed commit, Codasaurus produces a durable, evidence-backed review whose completeness,
origins, limitations, policy effect and cost are visible. It never represents an unavailable scanner
or failed model as a clean result. The same promise applies in Cloud and on-premises deployments.

## Scope

### Included

- multi-tenant organizations, memberships, teams, invitations and capability authorization;
- GitHub App lifecycle, installation ownership and repository onboarding;
- repository policy, default branch, review profiles and configuration inheritance;
- durable review orchestration, scanner isolation, normalized findings and artifacts;
- LiteLLM-only model routing, budgets, structured outputs and evidence-bounded agent tools;
- safe MCP connections with OAuth, allowlists, audit and human approval for mutations;
- customer owner console and a separate Codasaurus operator console;
- product analytics, observability, SLOs, security, privacy, backup/restore and release operations;
- one tested Compose path and one production Kubernetes/Helm path;
- public product, operator and developer documentation.

### Explicitly deferred

- GitLab, Bitbucket and Azure DevOps support until GitHub GA metrics justify expansion;
- IDE and CLI review products until the pull-request workflow retains customers;
- autonomous source mutations without explicit authorized approval;
- customer-authored executable plugins inside the control plane;
- per-customer forks, bespoke scanner protocols or private release trains;
- active-active multi-region writes and dedicated-region topology before contractual demand;
- a Django rewrite or premature domain microservices.
- pricing, payment providers, checkout, invoices, subscriptions, metered customer usage and billing
  enforcement until the core product and customer value are proven.

## Current-state gap

| Area | Current evidence | Required state |
| --- | --- | --- |
| Tenancy | global users/repos/config; no organization tables | tenant ownership on every durable domain record |
| Authorization | instance roles plus JSON capabilities | membership-based presets, object checks and audit |
| Onboarding | setup and settings routes exist | resumable organization-first journey with proof of readiness |
| Reviews | durable jobs and findings exist | explicit review plan, stages, provenance, partial status and artifacts |
| Scanners | built-in detectors and direct integrations | versioned adapter contract and isolated runners |
| AI | LiteLLM paths, prompts, budgets and MCP exist | structured evidence/tool policy and complete usage provenance |
| Monetization | not implemented | deliberately deferred until after core product validation |
| Operations | health/metrics and audit exist | tenant-aware OTel, SLOs, operator console and support workflow |
| Deployment | Compose image builds full stack | reproducible dev/small install and production deployment profiles |
| Assurance | Rust/frontend tests and CI exist | risk-based suite, dual-mode E2E, recovery and security evidence |

## Success measures

### Product

- activation: organization reaches first completed useful review;
- time to value: signup/install to first deterministic result;
- adoption: weekly active repositories and reviewed pull requests;
- quality: accepted/actioned findings, dismissals, duplicates, invalid locations and escaped-defect samples;
- reliability: completed, partial, retryable and terminal review rates by cause;
- retention: active organizations and repositories by cohort;
- trust: support incidents involving permissions, secrets, source retention or false clean results.

### Business

- active contributing developers and repository expansion;
- operational cost by scanner/model/storage workload;
- support time per active organization;
- annual versus monthly retention and expansion;
- Cloud versus self-hosted sales cycle and operating cost;
- time to complete security/procurement review.

Targets are set after design-partner baseline measurement. The program forbids vanity targets that
can be improved by generating more comments or hiding incomplete reviews.

## Constraints accepted by this proposal

- PostgreSQL remains authoritative and Redis remains ephemeral.
- ZITADEL is the identity provider; Codasaurus owns membership and authorization.
- LiteLLM is the model gateway; Codasaurus owns review policy and audit.
- GitHub is the only launch source-control provider.
- Rust remains authoritative for shared product behavior.
- The React frontend remains the customer and operator interface.
- Operational usage/cost telemetry is required now; customer metering, plans, payments and billing are
  a separate final planning phase.
- AGPL and any future commercial licensing model require specialist legal review before packaging
  claims or enterprise contracts are published.

## Approval and change control

This proposal is approved when the complete program document set is accepted. Implementation may
refine internal mechanics, but changes to product promise, deployment parity, tenant boundary,
authority ownership, externally observable behavior or launch gates require an ADR and updates to
the traceability matrix.
