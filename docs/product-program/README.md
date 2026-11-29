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
| Codasaurus Cloud | Codasaurus | commercially operated service; monetization design is deferred | complete |
| Self-hosted/on-premises | customer or partner | customer-operated product; commercial terms are deferred | complete |

Both models use the same Rust domain logic, React application, database schema, migrations, API,
roles, review profiles, scanner contracts, audit events, and upgrade stream. Future Cloud-only payment
or commercial-account operations will be capability-gated modules around the shared product.
Self-hosted deployments never require a Codasaurus-hosted runtime service to review code.

Rust remains the product platform. The initial scale unit is a modular deployment with separately
runnable API, review-worker and scanner-runner roles. A service is extracted only when measured
scale, security, compliance, ownership or blast-radius needs justify the operational boundary.

## Document set

| Document | Purpose |
| --- | --- |
| [Proposal](proposal.md) | business problem, outcomes, scope and current-state gap |
| [Implementation baseline](implementation-baseline.md) | fixed point, repository inventory and initial validation evidence |
| [System design](system-design.md) | target architecture, ownership, data, security and scale decisions |
| [Capability specifications](capability-specifications.md) | testable product requirements for every major capability |
| [Execution plan](execution-plan.md) | dependency-ordered work packages, milestones and release gates |
| [Review experience and feature parity](review-experience.md) | onboarding, PR triage, messaging and connector delivery |
| [Implementation checklist](implementation-checklist.md) | package status, remaining work and verification |
| [Product and launch plan](commercial-launch-plan.md) | customer discovery, positioning and launch operations; monetization deferred |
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
3. **Product value before monetization.** Tenant isolation, review quality and a complete customer
   journey come first. Payment, pricing, metered entitlements and billing are planned only after the
   core product is proven.
4. **Deterministic evidence before model synthesis.** Models explain and extend evidence; they do not
   silently replace policy or scanner truth.
5. **Fail visible and recoverable.** A partial review is labelled partial. No dependency failure may
   create a false clean result.
6. **Product configuration belongs in the product.** Environment variables bootstrap infrastructure;
   authenticated owners configure organizations and repositories in the browser.
7. **Automate the repeated path.** Onboarding, upgrades, support and offboarding must not depend on
   direct database edits.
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
- owners can manage members, repositories, integrations, policy, operational capacity and data;
- Codasaurus operators can diagnose incidents without unrestricted customer-data access;
- installation, upgrade, backup, restore, export, deletion and rollback are exercised automatically;
- future monetization can be added at a defined boundary without branching review behavior;
- public security, privacy, support, status and compatibility commitments exist;
- launch SLOs and operational cost guardrails have been met over a representative beta window.

## Execution rule

Implementation follows [Execution Plan](execution-plan.md) in dependency order. A milestone is not
complete because its happy path works; every listed exit gate and traceability item must have evidence.
New feature requests enter the program only after identifying the customer outcome, owning capability,
tenant/security impact, operating cost, migration need and acceptance evidence.
