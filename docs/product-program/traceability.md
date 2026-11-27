# Traceability Matrix

This matrix prevents plans from becoming aspirational prose. Implementation issues and pull requests
use the stable capability and work-package IDs below and link concrete evidence before closure.

## Capability to implementation

| Capability | Primary work packages | Required proof |
| --- | --- | --- |
| CAP-01 Bootstrap/readiness | M2-01, M2-04, M6-01 | fresh/restart/insecure-config E2E |
| CAP-02 Identity/organizations | M1-01, M1-03 | membership and multi-org E2E |
| CAP-03 Teams/authorization | M1-02, M1-04, M5-01 | capability matrix and cross-tenant negatives |
| CAP-04 GitHub lifecycle | M2-02, M3-01 | install/sync/replay/uninstall tests |
| CAP-05 Policy/profiles | M2-03, M3-01, M3-05 | inheritance/version/completeness tests |
| CAP-06 Review orchestration | M3-01, M6-02 | crash/lease/supersede/publish recovery |
| CAP-07 Scanner isolation | M3-03, M3-04, M3-05 | conformance and adversarial runner suite |
| CAP-08 Findings/evidence | M3-02, M5-03 | fingerprint/triage/redaction/artifact tests |
| CAP-09 LiteLLM review | M4-01, M4-02 | offline, schema, budget and benchmark evidence |
| CAP-10 MCP/actions | M4-03, M4-04 | OAuth/tool/approval/injection negatives |
| CAP-11 Customer journey | M2-04, M5-01 | accessible real-backend browser journey |
| CAP-12 Deferred monetization | final planning gate after M6 | proof that core operation has no payment dependency |
| CAP-13 Operations | M0-03, M5-02, M6-02 | trace, dashboard, support-grant and incident drill |
| CAP-14 Data lifecycle | M3-02, M5-03, M6-03 | inventory, export/delete and restore E2E |
| CAP-15 Packaging/on-prem | M6-01, M6-02, M6-04 | Compose/Helm fresh-upgrade-restore-offline |
| CAP-16 Security/supply chain | all, M6-03 | threat models, scans, provenance, penetration test |
| CAP-17 API/docs/support | M0-02, M6-04 | OpenAPI compatibility and clean-user doc validation |

## Business outcome to evidence

| Outcome | Leading measure | Launch evidence |
| --- | --- | --- |
| fast activation | time and abandonment to first useful review | design-partner journey recordings/telemetry |
| trusted quality | actioned, dismissed, duplicate and invalid-location rates | benchmark plus customer-labelled sample |
| reliable operation | availability, queue age, completion and recovery | SLO window and recovery drills |
| safe tenancy | negative test coverage and access incidents | independent review, app checks and RLS tests |
| sustainable operation | cost per useful review and support burden | workload and operating-cost report |
| customer adoption | active-organization and repository expansion | closed/public beta cohort report |
| self-hosted credibility | install/upgrade/restore/offline completion | uninvolved operator acceptance run |
| enterprise readiness | procurement time and control gaps | trust package and pilot review |
| maintainable delivery | lead time, rollback and compatibility | release history and change-failure review |

## Milestone dependency graph

```text
M0 baseline/contracts/telemetry
        |
        v
M1 tenant + identity spine
        |
        v
M2 activation + GitHub + policy
        |
        v
M3 durable review + scanner platform
        |
        +------------------+
        v                  v
M4 trustworthy AI/MCP   M5 administration/usage foundation
        |                  |
        +---------+--------+
                  v
         M5 team product + operations
                  |
                  v
         M6 packaging + assurance
                  |
                  v
       alpha -> beta -> general availability
```

Observability (M0-03), security, documentation and migration proof are continuous lanes, not a final
hardening phase.

## Evidence record template

Each completed package records:

```text
Work package:
Capabilities:
Decision/ADR links:
Schema/API changes:
Positive tests:
Negative/security tests:
Migration/upgrade evidence:
Cloud E2E evidence:
Self-hosted E2E evidence:
Telemetry/dashboard evidence:
Performance/cost evidence:
Documentation/runbook links:
Known limitations/residual risks:
Rollback or forward-fix boundary:
Owner and approval date:
```

## Final readiness checklist

### Product

- [ ] New Cloud user reaches first useful review without operator intervention.
- [ ] New self-hosted operator reaches the same result using published docs.
- [ ] Daily developer/reviewer/owner journeys have usable failure and empty states.
- [ ] Review completeness, provenance and policy authority are visible.

### Tenant and security

- [ ] Every tenant-owned row/object/artifact/cache key is organization-scoped.
- [ ] Application authorization and RLS negative suites pass.
- [ ] Webhook, OIDC, SSRF, scanner, model, MCP, secret and support threat models are accepted.
- [ ] External security assessment blockers are closed.

### Reliability and operations

- [ ] SLO window, alerts, runbooks and on-call ownership are proven.
- [ ] Worker/scanner/model/GitHub/Redis failure drills produce correct visible state.
- [ ] Backup/restore and release rollback meet approved recovery objectives.
- [ ] Operator/support actions are least-privileged and audited.

### Product and data

- [ ] Core Cloud and self-hosted operation has no payment or billing dependency.
- [ ] Operational cost evidence is sufficient for a later monetization proposal.
- [ ] Export, deletion, retention, privacy and subprocessor claims are verified.
- [ ] Terms, support, status and security materials are approved.

### Delivery and on-premises

- [ ] Same application artifacts pass Cloud, Compose and Helm journeys.
- [ ] Supported prior-version upgrades pass with representative data.
- [ ] Images have SBOM, vulnerability/license results and provenance.
- [ ] Air-gapped/offline behavior has no hidden Cloud dependency.

### Business readiness

- [ ] Activation, retention, review quality, reliability, margin and support gates are met.
- [ ] GA scope and deferrals are explicit.
- [ ] Named owners accept residual risks and service commitments.
- [ ] Launch and rollback decision procedure has been rehearsed.
