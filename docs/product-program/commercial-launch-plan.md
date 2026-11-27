# Product and Launch Plan

## Current scope

This plan launches a useful, reliable Cloud and self-hosted product. It deliberately does not design
pricing, plans, trials, customer usage metering, entitlements, payment providers, checkout,
subscriptions, invoicing, tax, marketplace billing or commercial license enforcement.

Those decisions will be planned at the end of the core-product program, using measured customer
value, resource cost and operating experience. No active product milestone depends on payment or
billing implementation.

Operational telemetry remains in scope because Codasaurus must understand reliability, capacity and
cost. It is not a customer billing ledger and MUST NOT silently gate product behavior.

## Product objective

Establish Codasaurus as a credible pull-request review product that combines deterministic security
evidence with optional, evidence-bounded AI assistance and gives customers a real choice between a
Codasaurus-operated service and customer-operated on-premises deployment.

Success means customers repeatedly receive trustworthy review value and can install, operate,
upgrade, support and leave the product safely. It does not mean maximizing comments, scanners, model
calls or feature count.

## Positioning to validate

### Category

Evidence-backed pull-request review and code-risk governance for GitHub teams.

### Differentiation hypotheses

1. Deterministic security and supply-chain evidence integrated with contextual AI review.
2. Transparent provenance, completeness and failure state instead of opaque “AI reviewed” claims.
3. One credible Cloud and on-premises product for security-conscious teams.
4. Fine-grained organization/repository policy with measurable review quality and operating cost.
5. Open, replaceable scanner/model/MCP boundaries rather than provider lock-in.

These are hypotheses until benchmark results and customer retention validate them. Marketing MUST NOT
publish accuracy, defect-reduction or time-saved claims without reproducible evidence.

## Initial customer focus

- GitHub teams whose pull requests are the primary merge control point;
- teams large enough to experience review delay or inconsistency;
- platform and security owners who need repository-wide policy and evidence;
- organizations that value Cloud convenience but may require on-premises control;
- open-source maintainers as product-quality partners and a distribution channel.

GitLab, Bitbucket, Azure DevOps, IDE and general coding-agent expansion wait until GitHub pull-request
review demonstrates reliable activation and retention.

## Acquisition and activation journey

```text
Documentation / open source / recommendation
  -> understand Cloud versus self-hosted and data handling
  -> sign up or deploy
  -> create organization
  -> install GitHub App and select repository
  -> choose safe review defaults
  -> receive first complete deterministic review
  -> optionally enable AI, MCP and deeper scanners
  -> invite team and expand repository coverage
  -> become a recurring active organization
```

Activation is the first completed review containing either an actionable finding or an explicit,
complete clean result with all required stages run. Installation alone is not activation.

The product records privacy-safe funnel events: signup, organization creation, installation,
repository enabled, webhook received, review completed, finding actioned, teammate invited and second
repository enabled. Repository source, prompts, secrets and finding bodies are excluded.

## Customer discovery program

Before public beta:

1. Recruit design partners across small software teams, security-conscious organizations and
   self-hosted/on-premises needs.
2. Record current review workflow, incident cost, noise tolerance, deployment and procurement needs.
3. Observe installation, first review, triage and policy configuration rather than relying only on
   interviews.
4. Label findings with developers as useful, duplicate, invalid, trivial, missed or unactionable.
5. Track why organizations fail to activate, stop reviewing or decline broader rollout.
6. Convert feedback into requirements only when it represents the target segment or reveals a
   material trust/reliability defect.

No design partner receives a private product fork or private release train.

## Trust and procurement readiness

Before public beta publish or prepare:

- security overview and architecture/data-flow diagrams;
- privacy policy, terms, acceptable-use policy and DPA;
- subprocessor/model-provider list and change process;
- source/data retention, model training and deletion statements;
- encryption, access control, vulnerability disclosure and incident response summaries;
- deployment and egress matrix for Cloud and on-premises;
- status page, support contact and service description;
- SBOM/provenance and secure-development evidence suitable for customer review;
- certification roadmap based on target-customer evidence, without premature claims.

Legal, privacy, licensing, tax and compliance documents require qualified professional review.

## Customer success and support

Success milestones:

- first repository activated;
- first useful finding actioned or complete clean review accepted;
- teammate invited;
- review policy enabled across target repositories;
- false-positive/noise review completed;
- production rollout and owner/operator handoff;
- recurring outcome and adoption review for supported customers.

Support uses authenticated intake, severity, ownership and published response expectations. Source
inspection is not the default support path; customers provide redacted support bundles and grant
time-bound access only when necessary.

## Launch stages and gates

### Stage 0 — Internal alpha

Audience: Codasaurus-owned repositories and synthetic fixtures.

Must pass:

- fresh install, upgrade, review, backup/restore and teardown automation;
- tenant/auth negative suite and hostile scanner tests;
- correct partial/failure semantics;
- baseline review quality, resource, cost and latency dashboards;
- operator diagnosis without direct data mutation.

### Stage 1 — Design-partner alpha

Audience: a small, deliberately supported set of target organizations.

Must pass:

- customers complete onboarding with only documented help;
- first-review and recurring-review journeys are reliable;
- weekly finding-quality review and no unresolved critical isolation/security issue;
- support diagnostics and feedback loop operate;
- Cloud and one self-hosted design partner use the same release artifacts.

### Stage 2 — Closed beta

Audience: invited customers under explicit beta terms.

Must pass:

- export, deletion, retention and support-access workflows;
- provisional SLOs met over a representative multi-week window;
- operational cost profile identifies high-percentile workloads;
- incident response, restore and rollback drills;
- evidence that the product is repeatedly useful without bespoke intervention.

### Stage 3 — Public beta

Audience: self-service Cloud and documented self-hosted users.

Must pass:

- public trust, legal, support and status material;
- capacity, abuse and cost controls under load;
- versioned installation/upgrade documentation and compatibility policy;
- external security assessment with launch blockers resolved;
- defined beta support and change expectations.

### Stage 4 — Core product readiness

Must pass:

- SLOs/error budgets met and operational ownership proven;
- activation and retention show repeated customer value;
- operating cost and support burden are understood;
- release provenance, rollback, recovery and supported-version upgrades are routine;
- no open critical/high security, isolation or data-lifecycle blocker;
- Cloud and on-premises journeys remain behaviorally aligned;
- product scope, deferrals and service commitments are approved.

After this gate, begin a separate monetization proposal. Do not retrofit payments during an earlier
milestone.

## Product launch metrics

North-star candidate: weekly active repositories receiving complete reviews with at least one finding
actioned or a verified complete clean result.

Guardrails:

- invalid-location, duplicate, dismissal and suppression rates;
- partial/failed reviews and queue age;
- time to first result and completion by profile/repository size;
- model/scanner resource and cost per completed useful review;
- cross-tenant/security incidents and secret-redaction failures;
- onboarding abandonment by step;
- support cases per active organization and resolution time;
- export/deletion/restore success;
- organization and repository retention/expansion.

Metrics are segmented by deployment model, profile and repository size without exposing source.

## Launch stop conditions

Pause or roll back expansion for:

- credible cross-tenant access, secret disclosure or unsigned webhook acceptance;
- a false clean result caused by an unreported required-stage failure;
- inability to restore authoritative data within the stated recovery objective;
- sustained SLO breach without a bounded recovery plan;
- review noise or invalid findings that undermine design-partner retention;
- model/scanner costs that cannot be bounded operationally;
- legal or security claims unsupported by evidence.

## Deferred monetization planning gate

Only after core product readiness, create a new proposal covering:

- pricing and packaging research;
- Cloud and on-premises commercial models;
- trials and conversion;
- customer usage metering and quota semantics;
- plan entitlements and enforcement;
- payment provider selection;
- checkout, subscriptions, invoices, tax and failed-payment behavior;
- marketplace channels;
- license/support enforcement;
- margin and commercial launch gates.

That proposal must use actual activation, retention, workload, infrastructure and support data. Until
then these topics are intentionally undecided.

## Reference

- [AWS SaaS Lens design principles](https://docs.aws.amazon.com/wellarchitected/latest/saas-lens/general-design-principles.html)
