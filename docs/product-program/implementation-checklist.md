# Codasaurus Product Program checklist

Status snapshot for 29 November 2026. The [execution plan](execution-plan.md)
defines the dependencies and exit criteria. Check off a package when its exit evidence is recorded.

| Status | Packages |
| --- | ---: |
| Complete | 3 |
| In progress | 13 |
| Pending | 12 |
| Total | 28 |

**Complete** means the execution plan records closure. **In progress** means it records implementation
or partial verification. **Pending** means the package awaits status and acceptance evidence in the plan.
The completion count measures closed packages. Packages differ in scope and effort.

## M0 · Baseline

- [x] **M0-01 · Complete · Baseline and repository hygiene** — Inventory, baseline and documentation gate recorded.
- [x] **M0-02 · Complete · Contracts and decisions** — Architecture decisions, API baseline and ownership recorded.
- [x] **M0-03 · Complete · Observability foundation** — Correlation, telemetry contract and dashboard recorded.

## M1 · Tenant and identity

- [ ] **M1-01 · In progress · Organization schema** — Core records have ownership constraints. Sessions, invitations, audit, review comments, SHA claims, learning feedback and repository indexes support multiple organizations. Workers resolve repositories, installation authorization, learning rules and index context in the job's organization. Finish repository discovery, review admission and the remaining tenant stores.
- [ ] **M1-02 · In progress · Membership authorization** — Members can create and switch workspaces. Roster changes use the selected organization and retain the account's other memberships. Finish scoped repository sync, team/repository assignments and the remaining protected resources.
- [ ] **M1-03 · In progress · ZITADEL lifecycle** — Real ZITADEL sign-in, workspace creation, invitation enrollment and Codasaurus membership revocation passed. Signed provider events handle deactivation, reactivation and removal. Signed back-channel logout targets the provider session or subject. Verify live provider-initiated revocation.
- [ ] **M1-04 · Pending · Tenant defense in depth** — Add transaction-scoped RLS and separate database roles. Prove isolation independently at the application and database layers.

## M2 · Onboarding and GitHub

- [ ] **M2-01 · In progress · Platform bootstrap** — Setup checks for GitHub app credentials and a signing secret. Finish production configuration validation, clean startup and restart acceptance.
- [ ] **M2-02 · In progress · GitHub installation ownership** — Installation ownership, lifecycle webhooks, sync pagination and repository identity checks are implemented. Sync preserves history and settings across renames and transfers within the same workspace. Finish post-install callback binding and live personal and organization installs.
- [ ] **M2-03 · In progress · Repository policy** — Reviews save a policy revision and effective settings are visible in the dashboard. Finish policy coverage for the remaining settings and migrate raw repository configuration.
- [ ] **M2-04 · In progress · Resumable onboarding** — First-run setup and owner recovery work locally. Finish organization-first setup, resume behavior and the first-review handoff in live Cloud-like and Compose journeys.

## M3 · Reviews, evidence and scanners

The [Triage inbox](review-experience.md#pr-triage) groups workspace review records by pull request
and surfaces failed or errored reviews first. Open a row to check its current GitHub status or
request a reviewer as a workspace maintainer.

- [ ] **M3-01 · In progress · Durable review execution** — Signed queue admission, leases, supersession, dead letters and GitHub check recovery are implemented. Finish persistent stage tracking, tenant fairness, direct `/review` recovery and replay of other GitHub writes. Verify live crash and partial-publication recovery.
- [ ] **M3-02 · In progress · Findings and evidence** — Finding rationales and check annotations use redaction, and line numbers are range-checked. Finish normalized provenance, triage, expiring suppression, artifact storage and historical migration.
- [ ] **M3-03 · Pending · Scanner adapter contract** — Define requests, results and failure boundaries. Compare adapter output with the built-in detectors and run the conformance suite.
- [ ] **M3-04 · Pending · Isolated scanner runner** — Build the bounded runner with controlled file access, egress and tool digests. Prove isolation, cancellation and output handling.
- [ ] **M3-05 · Pending · External scanner portfolio** — Benchmark and admit OSV-Scanner, Gitleaks, SBOM tooling and zizmor. Expose scanner failures and evaluate opt-in tools against the admission criteria.

## M4 · AI, MCP and approvals

- [ ] **M4-01 · In progress · LiteLLM contract** — Gateway-managed inference uses model-scoped virtual keys. Finish model policy, retry ownership and usage metadata. Verify setup-to-Settings round-trips and offline operation.
- [ ] **M4-02 · Pending · Evidence-bounded synthesis** — Validate model output against diff and scanner evidence. Benchmark precision, latency and cost, and verify the deterministic path during outages.
- [ ] **M4-03 · In progress · MCP platform** — Server management and OAuth discovery, callback and token storage are present. Finish token lifecycle, capability rules and audit. Verify approved read-only review tools and assess Jira and Linear connector parity.
- [ ] **M4-04 · Pending · Human-approved actions** — Add exact-argument approvals, audit and replay protection. Prove model-initiated mutations require valid approvals.

## M5 · Administration and operations

- [ ] **M5-01 · Pending · Organization administration** — Finish member, team and repository management, simplify owner settings and verify normal administration through the dashboard.
- [ ] **M5-02 · Pending · Operator console** — Queue replay is available in the CLI. Build queue, failure, health and rollout views, scoped support access and audited recovery actions.
- [ ] **M5-03 · Pending · Data lifecycle** — Implement retention, export, deletion and credential rotation. Verify teardown across the application, stores and integrations.

## M6 · Packaging, assurance and launch

- [ ] **M6-01 · In progress · Reproducible packaging** — The constrained release image ran as non-root and served the dashboard and backend in Compose. Finish signed artifacts, Helm, air-gap packaging and upgrade and restore acceptance.
- [ ] **M6-02 · In progress · Reliability and recovery** — An isolated PostgreSQL restore matched core row counts and queue constraints. Verify multi-service recovery and outages, publish recovery targets, and collect load and soak evidence.
- [ ] **M6-03 · Pending · Security and compliance** — Complete threat models, independent penetration testing and remediation, response processes, and counsel-reviewed materials.
- [ ] **M6-04 · Pending · Documentation and support** — Publish versioned product and operator docs, rehearse incident handling, and verify both deployment journeys with an independent tester.
- [ ] **M6-05 · Pending · Beta and GA** — Run the alpha and beta qualification gates, measure product and operational outcomes, then complete final release and rollback exercises and the backend/frontend review. [Launch plan](commercial-launch-plan.md) · [Assurance plan](assurance-plan.md)

## Latest verification

- **GitHub check recovery** · Migration 0045 checkpoints check output with the review and lets queued retries publish from that snapshot. The fresh PostgreSQL test and populated-schema upgrade passed. [Migration runbook](../operations/organization-migration.md)
- **M1 workspace isolation** · Fresh PostgreSQL through 0048 and the populated-schema upgrade passed. A real Chromium journey verified bootstrap, sign-in, workspace creation and switching, and secondary workspace access boundaries. The OIDC enrollment regression exercised a verified identity fixture.
- **M1 provider and worker isolation** · Fresh PostgreSQL through 0051 and the populated-schema upgrade passed. Signed ZITADEL fixtures verified issuer isolation, session revocation, and event ordering. OIDC logout fixtures verified token signature, issuer, audience and delayed callback rejection. Two-organization fixtures verified review state isolation and installation audit ownership.
- **M1 learning isolation** · A fresh PostgreSQL install and a populated version 32 upgrade passed through 0052. The HTTP suite confirmed that workspaces can share a rule ID or dismissal fingerprint while keeping approval and dismissal state independent.
- **M1 repository discovery** · The signed webhook regression confirmed that an active installation can discover a paused repository for its workspace. A detach delivery leaves a mismatched legacy repository untouched.
- **M1 live identity** · Chromium completed the authorization code flow with ZITADEL v4.20.2. A signed-in user created and selected a workspace, a verified invitee gained only that membership, and workspace removal revoked the invitee's session.
- **M1 index isolation** · Fresh installs and populated version 32 upgrades through 0053 passed with and without pgvector. Two workspaces can index identical keys. Replacing files or removing stale embeddings in one workspace leaves the other workspace's index intact.
- **Backend and frontend** · 514 Rust tests, strict Clippy, 151 frontend tests, the SPA build, and eight browser journeys with mocked APIs passed.
- **Deployment** · The earlier Compose image served the dashboard and a ready backend. Live GitHub and ZITADEL acceptance remains pending.

Pricing, payments and billing are deferred. Post-GA expansion is tracked separately in the [execution plan](execution-plan.md#post-ga-expansion-p3).
