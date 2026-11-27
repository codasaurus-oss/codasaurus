# Codasaurus Product Program 1.0

Status: finalized for execution planning

This directory is the implementation source of truth for turning Codasaurus into a commercially
operated SaaS and a production-grade self-hosted/on-premises product. It converts the product
direction in [ADR 0001](../adr/0001-rust-product-platform.md) into requirements, architecture,
sequenced work, launch gates, and proof.

## Final product decision

Codasaurus is one codebase and one product with two operating models:

| Model | Operator | Commercial relationship | Product contract |
| --- | --- | --- | --- |
| Codasaurus Cloud | Codasaurus | subscription, usage and enterprise contracts | complete |
| Self-hosted/on-premises | customer or partner | open-source use plus optional commercial support/enterprise terms | complete |

Both models use the same Rust domain logic, React application, database schema, migrations, API,
roles, review profiles, scanner contracts, audit events, and upgrade stream. Cloud-only payment,
tax, fraud and Codasaurus support operations are capability-gated modules around the shared product.
Self-hosted deployments never require a Codasaurus-hosted runtime service to review code.

Rust remains the product platform. The initial scale unit is a modular deployment with separately
runnable API, review-worker and scanner-runner roles. A service is extracted only when measured
scale, security, compliance, ownership or blast-radius needs justify the operational boundary.

## Document set

| Document | Purpose |
| --- | --- |
| [Proposal](proposal.md) | business problem, outcomes, scope and current-state gap |
| [System design](system-design.md) | target architecture, ownership, data, security and scale decisions |
| [Capability specifications](capability-specifications.md) | testable product requirements for every major capability |
| [Execution plan](execution-plan.md) | dependency-ordered work packages, milestones and release gates |
| [Commercial and launch plan](commercial-launch-plan.md) | packaging, pricing validation, go-to-market and launch operations |
| [Assurance plan](assurance-plan.md) | testing, SLOs, security, compliance, observability and risk controls |
| [Traceability matrix](traceability.md) | mapping from outcomes and requirements to work and evidence |

The earlier [Product Platform Plan](../product-platform-plan-1.0.md),
[Improvement Plan](../improvement-plan-1.0.md), and
[Product User Journey](../product-user-journey.md) remain useful design context. If they conflict
with this program, this program and accepted ADRs take precedence.

## Program principles

1. **Sell outcomes, not AI activity.** Success is fewer escaped defects, faster trusted reviews,
   predictable policy enforcement and lower review burden—not comment volume or token consumption.
2. **One product, two operating models.** Cloud and on-premises share behavior and releases.
3. **Tenant isolation before monetization.** Billing a tenant whose data boundary is ambiguous is not
   an acceptable launch state.
4. **Deterministic evidence before model synthesis.** Models explain and extend evidence; they do not
   silently replace policy or scanner truth.
5. **Fail visible and recoverable.** A partial review is labelled partial. No dependency failure may
   create a false clean result.
6. **Product configuration belongs in the product.** Environment variables bootstrap infrastructure;
   authenticated owners configure organizations and repositories in the browser.
7. **Automate the repeated path.** Onboarding, upgrades, entitlement changes, support and offboarding
   must not depend on direct database edits.
8. **Earn complexity with measurements.** No speculative microservices, database partitioning,
   scanner accumulation, custom roles or regional topology.
9. **Secure hostile inputs by construction.** Repository content, patches, scanners, model output,
   MCP output and URLs are untrusted.
10. **Every phase ends with proof.** Code, migrations, frontend, documentation, telemetry, rollback
    and end-to-end evidence ship together.

## Definition of program completion

The program is complete when:

- a new Cloud customer and a new self-hosted customer can independently reach a useful first review;
- organization, repository, job, evidence, secrets, usage and audit data are tenant-scoped and tested;
- review execution is durable, idempotent, observable and isolated from untrusted scanners;
- deterministic and AI findings have explicit provenance, confidence and policy authority;
- owners can manage members, repositories, integrations, policy, usage, billing/capacity and data;
- Codasaurus operators can diagnose incidents without unrestricted customer-data access;
- installation, upgrade, backup, restore, export, deletion and rollback are exercised automatically;
- plans and entitlements are enforceable without branching domain behavior;
- public security, privacy, support, status and compatibility commitments exist;
- launch SLOs and unit-economics guardrails have been met over a representative beta window.

## Execution rule

Implementation follows [Execution Plan](execution-plan.md) in dependency order. A milestone is not
complete because its happy path works; every listed exit gate and traceability item must have evidence.
New feature requests enter the program only after identifying the customer outcome, owning capability,
tenant/security impact, operating cost, migration need and acceptance evidence.
