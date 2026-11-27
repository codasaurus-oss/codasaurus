# Commercial and Launch Plan

## Commercial objective

Build a durable business around trusted pull-request review while preserving a complete self-hosted
product. Commercial success is recurring customer value with sustainable cost-to-serve—not closing
off the open-source deployment or maximizing model consumption.

## Positioning

### Category

Evidence-backed pull-request review and code-risk governance for GitHub teams.

### Differentiation to prove

1. Deterministic security and supply-chain evidence integrated with contextual AI review.
2. Transparent provenance, completeness and failure state instead of opaque “AI reviewed” claims.
3. One credible Cloud and on-premises product for regulated or security-conscious teams.
4. Fine-grained organization/repository policy with measurable review quality and cost.
5. Open, replaceable scanner/model/MCP boundaries rather than provider lock-in.

These are hypotheses until benchmark results and customer retention validate them. Marketing MUST NOT
publish accuracy, defect-reduction or time-saved claims without reproducible methodology.

## Packaging hypothesis

Exact names, prices and limits are not frozen before design-partner evidence. The technical model
must support the following value ladder without plan-specific code branches:

| Offer | Intended customer | Value boundary | Commercial model to test |
| --- | --- | --- | --- |
| Open source self-hosted | maintainers/evaluators | complete core review, customer-operated | AGPL; optional paid support |
| Cloud evaluation/open source | evaluation and public projects | fast setup, bounded usage | free public repos and time-limited private trial |
| Cloud Team | growing engineering teams | PR review, policy, integrations, team analytics | active-contributor base plus included fair usage |
| Cloud Business | platform/security teams | advanced security, governance, retention, SSO/support | higher base/seat plus usage |
| Enterprise/on-premises | regulated/large organizations | deployment control, advanced support, procurement terms | annual contract and support; licensing requires counsel |

Usage-sensitive work—deep scans, model-heavy agents, long retention and isolated capacity—SHOULD be
metered or quota-controlled so flat pricing does not hide unbounded cost. Core PR review SHOULD remain
predictable enough for teams to budget. Users see estimates and limits before expensive actions.

Pricing research uses willingness-to-pay interviews, usage/cost data and competitive context. A
competitor's current price is a reference, never the basis for Codasaurus economics.

## Unit-economics model

For every organization and plan, measure:

- recognized/contracted recurring revenue;
- active contributing developers and active repositories;
- review count and changed lines/files distribution;
- scanner CPU/memory minutes and runner infrastructure;
- LiteLLM tokens/provider cost by feature and model alias;
- artifact/database/egress cost and retention;
- support and sales-engineering time;
- payment, marketplace and observability fees;
- gross-margin contribution and high-percentile cost outliers.

Entitlement design must permit included allowance, soft warning, hard limit, paid overage and negotiated
exception. Margin protection must not silently skip required review stages; the system explains and
applies policy before work begins.

## Acquisition and conversion journey

```text
Trustworthy content / open source / GitHub discovery
  -> product page with clear deployment and data choices
  -> Cloud signup or self-hosted quick start
  -> GitHub organization installation
  -> first useful deterministic review
  -> optional AI/integrations
  -> team invitation and repository expansion
  -> trial value report
  -> paid conversion or supported on-premises discussion
```

Activation is the first completed review containing either an actionable finding or an explicit,
complete clean result with all required stages run. Installation alone is not activation.

The product records funnel events without repository source: visit attribution where consent permits,
signup, organization creation, installation, repository enabled, webhook received, review completed,
finding actioned, teammate invited, second repository enabled, billing started and conversion.

## Customer discovery program

Before public beta:

1. Recruit design partners across small SaaS, security-conscious mid-market and self-hosted needs.
2. Record current review workflow, incident cost, noise tolerance, procurement and deployment needs.
3. Observe—not merely ask—installation, first review, triage and policy configuration.
4. Review findings with developers to label useful, duplicate, invalid, trivial and missed issues.
5. Test packaging language and willingness to pay without promising unbuilt features.
6. Track why an organization does not activate, stops reviewing or declines purchase.

Feedback is converted into program requirements only when it represents the target segment or a
material trust/reliability defect. One customer's bespoke workflow does not create a fork.

## Sales and channel strategy

### Product-led path

- public documentation, transparent deployment/security model and quick Cloud trial;
- free open-source repositories as distribution and quality evidence;
- in-product value report, usage transparency and upgrade path;
- team invites and repository expansion as collaboration loops;
- no credit card before value is demonstrated during early launch.

### Sales-assisted path

Business and enterprise evaluation adds security review, architecture/deployment session, success
criteria, data-flow documentation, pilot repositories, executive value report and commercial terms.
Sales cannot bypass product security, entitlement or support-access controls.

### GitHub Marketplace

Marketplace is a later acquisition/billing channel, not the initial source of entitlement truth.
GitHub currently requires a valid privacy policy, support contact, pricing, plan-change webhooks and,
for paid GitHub Apps, verified-publisher and installation prerequisites. Codasaurus first proves direct
Cloud billing and product retention, then evaluates Marketplace conversion, fees and operational
burden. [GitHub Marketplace requirements](https://docs.github.com/en/apps/github-marketplace/creating-apps-for-github-marketplace/requirements-for-listing-an-app)

## Billing strategy

Stripe is the initial Cloud billing adapter because it provides subscription, invoicing, customer
portal, entitlements and usage/metering primitives. Codasaurus remains the provider-neutral entitlement
and usage authority so another billing channel or self-hosted contract can coexist.
[Stripe Billing capabilities](https://stripe.com/billing/features)

Required commercial flows:

- trial start/end and conversion;
- monthly and annual subscription;
- upgrade with transparent proration;
- downgrade at defined boundary;
- cancellation and data-retention consequences;
- failed payment, dunning, grace and recovery;
- invoice/receipt/tax identity;
- coupons/credits for design partners without hidden permanent state;
- contract entitlements for invoiced enterprise/on-premises customers;
- billing data export/reconciliation.

## Trust and procurement package

Before public beta publish or prepare:

- security overview and architecture/data-flow diagrams;
- privacy policy, terms, acceptable-use policy and DPA;
- subprocessor/model-provider list and change process;
- source/data retention, model training and deletion statements;
- encryption, access control, vulnerability disclosure and incident response summaries;
- deployment/egress matrix for Cloud and on-premises;
- status page, support contact and service description;
- SBOM/provenance and secure-development evidence suitable for customer review;
- roadmap to SOC 2 or other certifications based on target-customer demand, without premature claims.

All legal, tax, licensing, privacy and compliance documents require qualified professional review.

## Customer success and support

### Support levels

- community: public documentation/discussions/issues with no private SLA;
- Cloud Team/Business: authenticated support with published severity and response targets;
- enterprise/on-premises: contracted response, upgrade guidance and optional architecture support.

Support boundaries must be commercially sustainable. Source-code inspection is not default support;
customers share a redacted support bundle and grant time-bound access when needed.

### Success milestones

- first repository activated;
- first useful finding actioned;
- teammate invited;
- review policy enabled across target repositories;
- false-positive/noise review completed;
- value and usage report reviewed before trial end;
- production rollout and owner/operator handoff;
- quarterly outcome/expansion review for contracted customers.

## Launch stages and gates

### Stage 0 — Internal alpha

Audience: Codasaurus-owned repositories and synthetic fixtures.

Must pass:

- fresh install, upgrade, review, backup/restore and teardown automation;
- tenant/auth negative suite and hostile scanner tests;
- correct partial/failure semantics;
- baseline review quality/cost/latency dashboards;
- operator can diagnose without direct data mutation.

### Stage 1 — Design-partner alpha

Audience: a small, deliberately supported set of target organizations.

Must pass:

- customers complete onboarding with only documented help;
- first-review and recurring-review journeys are reliable;
- weekly finding-quality review and no unresolved critical isolation/security issue;
- support workflow, diagnostics and feedback loop operate;
- Cloud and one self-hosted design partner use the same release artifacts.

No paid-plan promise is required; expectations and data handling are written.

### Stage 2 — Closed beta

Audience: invited customers under beta terms.

Must pass:

- trial, entitlement, quota, billing sandbox and usage reconciliation;
- export, deletion, retention and support-access workflows;
- provisional SLOs met over a representative multi-week window;
- unit-economics model identifies high-percentile loss cases;
- incident response, restore and rollback drills;
- pricing/packaging evidence from real usage and purchase conversations.

### Stage 3 — Public beta

Audience: self-service Cloud and documented self-hosted users.

Must pass:

- production payments, invoicing and customer portal;
- public trust/legal/support/status material;
- capacity, abuse and cost controls under load;
- versioned install/upgrade documentation and compatibility policy;
- external security assessment with launch blockers resolved;
- defined beta support and change expectations.

### Stage 4 — General availability

Must pass:

- SLOs/error budgets met and on-call ownership proven;
- paid conversion and retention indicate repeated customer value;
- gross-margin envelope and support burden are acceptable for chosen plans;
- release provenance, rollback, recovery and prior-version upgrades are routine;
- no open critical/high security, isolation, billing-integrity or data-lifecycle blocker;
- sales, support, incident, privacy and finance responsibilities have named owners;
- GA scope, pricing, contracts and service commitments are approved.

GA is a business readiness decision supported by engineering evidence. CI green alone is insufficient.

## Launch metrics

### North-star candidate

Weekly active repositories receiving complete reviews with at least one finding actioned or a verified
complete clean result. This balances adoption, completion and value better than review count.

### Guardrail metrics

- invalid-location, duplicate, dismissal and suppression rates;
- partial/failed reviews and queue age;
- P50/P95 time to first result and completion by profile/repository size;
- model/scanner cost per completed useful review;
- cross-tenant/security incidents and secret-redaction failures;
- onboarding abandonment by step;
- support cases per active organization and time to resolution;
- export/deletion/restore success;
- trial-to-paid, logo retention, repository expansion and gross-margin contribution.

Metrics are segmented by deployment model, plan, profile and repository size without exposing source.

## Launch stop conditions

Pause or roll back expansion when any of the following occurs:

- credible cross-tenant access, secret disclosure or unsigned webhook acceptance;
- false clean result caused by an unreported required-stage failure;
- inability to restore authoritative data within the stated recovery objective;
- billing/entitlement behavior that charges or blocks incorrectly at material scale;
- sustained SLO breach without a bounded recovery plan;
- review noise or invalid findings that undermine design-partner retention;
- model/scanner economics that make the offered plan structurally loss-making;
- legal/security claims that cannot be supported by evidence.

## External references

- [AWS SaaS Lens design principles](https://docs.aws.amazon.com/wellarchitected/latest/saas-lens/general-design-principles.html)
- [GitHub Marketplace listing requirements](https://docs.github.com/en/apps/github-marketplace/creating-apps-for-github-marketplace/requirements-for-listing-an-app)
- [Stripe Billing capabilities](https://stripe.com/billing/features)
- [CodeRabbit product/pricing context](https://www.coderabbit.ai/FAQ) — competitive context only
