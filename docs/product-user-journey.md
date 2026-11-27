# Product User Journey and Administration

Status: proposed product contract  
Companion: [Product Platform Plan 1.0](product-platform-plan-1.0.md)

## Goal

Codasaurus must take a developer or engineering organization from first visit to a trustworthy pull
request review without requiring application configuration in environment files. Hosted SaaS and
self-hosted deployments use the same product workflow. Environment configuration ends when the
platform is healthy enough to accept sign-up and sign-in; everything organization-specific happens in
the authenticated product.

The journey is designed around time to first reviewed pull request, not around completing a settings
form. Intercom's customer-milestone model separates setup, activation, utilization, and maturity; the
same distinction prevents Codasaurus from treating account creation as product success.
[Intercom customer milestones](https://www.intercom.com/blog/customer-milestones-framework)

## Reference audit: AccuKnox

The local `accuknox-frontend` and `cspm-backend` repositories were reviewed as product references.
Codasaurus should adapt the useful interaction patterns without copying their source, assets, product
taxonomy, or security model.

### Patterns worth adapting

- A persistent application shell with clear product navigation and a separate settings area.
- Integration discovery split into an **App Center** and **Connected** view, with search, categories,
  connection state, setup drawers, help, and explicit deletion.
- User management split into active members, pending invitations, and deactivated members.
- Tenant configuration divided into comprehensible tabs such as general settings, retention, and
  checks rather than one unstructured advanced form.
- Searchable, filterable tables with status chips, row actions, detail drawers, empty-state actions,
  loading states, and retryable errors.
- Feature-aware navigation and permissions so users do not land on pages they cannot use.
- An internal administration surface with list/search/filter views, audit history, tenant selection,
  and temporary staff access.

### Patterns not to carry over

- A broad navigation tree reflecting every backend product line. Codasaurus has one job: review pull
  requests and help teams resolve findings.
- Multiple overlapping component systems and generations of table, button, drawer, and settings
  components.
- Environment-controlled end-user sign-up behavior. Codasaurus deployment policy may allow or deny
  public registration, but ordinary identity and invitation flows belong to ZITADEL and the browser.
- Generic database-model administration for customers. Owners need task-oriented controls, not raw
  tables or backend implementation details.
- Large promotional panels in authentication screens for self-hosted deployments. Hosted deployments
  may show concise product context, but authentication remains focused and fast.

## Product milestones

| Milestone | User-visible outcome | Success measure |
| --- | --- | --- |
| Discover | user understands Codasaurus reviews GitHub pull requests | sign-up or self-hosted login begins |
| Setup | identity, organization, GitHub installation, and repository exist | setup checklist is complete |
| Activate | first real pull request receives a complete review | time to first completed review |
| Adopt | teammates triage findings and repository policy is intentional | weekly reviewed PRs and active reviewers |
| Utilize | findings are fixed, suppressed with reasons, or sent to tickets | accepted/fixed finding rate and review latency |
| Mature | multiple repositories/teams use policies, analytics, audit, and budgets | coverage, retention, and policy conformance |

Instrumentation records transitions and elapsed time without capturing source code, secrets, prompts,
or sensitive identity data.

## End-to-end first-run journey

### 0. Platform readiness

This is an operator concern, not an end-user wizard step. The public readiness endpoint and operator
console report PostgreSQL, Redis, object storage, ZITADEL, GitHub App, LiteLLM, workers, scanner
images, migrations, public URL, webhook reachability, and email delivery.

If the platform is not ready, login shows a stable incident/setup message with a correlation ID. It
does not send users into a partially functional settings page.

### 1. Sign up or sign in

- Hosted SaaS: `Sign up`, `Sign in`, invitation acceptance, password recovery, and configured social
  or enterprise identity options.
- Self-hosted: the same screen, with registration availability determined by instance policy. An
  invitation-only instance explains how to contact its administrator.
- ZITADEL owns credentials, MFA, recovery, and identity-provider flows. Codasaurus owns the return
  path, membership resolution, and product authorization.
- Invitations preserve the target organization, intended role, and post-login destination.

### 2. Create or join an organization

An unassigned user sees exactly two valid actions: create an organization when policy permits, or
accept an invitation. Organization creation asks only for display name and stable slug. Billing,
retention, scanners, models, and advanced policy do not block creation.

### 3. Install the GitHub App

The screen explains requested permissions in product language before redirecting to GitHub. GitHub
lets installers choose repositories and displays requested permissions; Codasaurus must preserve that
least-privilege choice and reconcile installation updates through webhooks.
[GitHub App installation](https://docs.github.com/en/apps/using-github-apps/installing-a-github-app-from-a-third-party)

After callback, the browser shows the installation account, granted repositories, permission state,
and synchronization progress. Pending organization approval is a first-class state, not an error.

### 4. Select and configure repositories

The user selects repositories, verifies the detected default branch, and chooses a review profile:

- **Recommended:** deterministic checks, dependency/security baseline, and configured AI review.
- **Fast:** deterministic checks with a strict latency budget.
- **Deep:** additional scanners and context, normally scheduled or manually requested.
- **Custom:** starts from Recommended and exposes policy sections progressively.

Default branch, language detection, comment behavior, blocking thresholds, draft-PR policy, and
scheduled scans are visible. Advanced rule/scanner details remain collapsed until requested.

### 5. Models and integrations

Inference is optional. If LiteLLM has no usable model, the user can finish setup in deterministic-only
mode and see what capability is unavailable. Organization owners configure model aliases, budgets,
MCP, and tickets from Integrations—not from a platform bootstrap screen.

Each connector uses a consistent lifecycle: available -> connecting -> authorization required ->
connected -> degraded -> disconnected. OAuth is preferred where supported; secrets are write-only and
show last rotation/test state.

### 6. First review

The activation screen lists eligible open pull requests or explains how to open one. The owner selects
a pull request or waits for the next webhook. Review progress exposes real stages: queued, planning,
deterministic checks, external scanners, AI synthesis, validation, and publication.

Long-running work must identify the current stage and completed stages. Visibility of system status
reduces uncertainty and allows a user to decide what to do next.
[NN/G visibility of system status](https://www.nngroup.com/articles/visibility-system-status/)

Activation occurs only when a review reaches a terminal published state. Installation or repository
sync alone is not activation.

### 7. Handoff to the product

The completion page links directly to the reviewed pull request and review detail. The overview keeps
a dismissible setup checklist until first review, first teammate, and review-policy confirmation are
complete. Contextual help remains available later; users are not forced through a tutorial they must
memorize. [NN/G contextual onboarding](https://www.nngroup.com/articles/onboarding-tutorials/)

## Recurring journeys

### Developer

Receives GitHub review/check feedback, opens Codasaurus evidence when necessary, marks a finding fixed,
or discusses it. The developer does not need the Codasaurus dashboard for every review.

### Reviewer or security analyst

Starts in the review inbox, filters by repository/status/severity/category, opens a finding with code
evidence and provenance, and then assigns, accepts, dismisses, suppresses with expiry, or creates an
approved ticket.

### Organization owner

Monitors repository coverage, review failures, usage/budgets, pending GitHub approvals, integration
health, team access, audit events, and retention. The owner can diagnose organization-scoped failures
without seeing platform internals or another tenant.

### Self-hosted operator

Uses the same product as an owner plus a protected operator console for deployment health, migrations,
queues, workers, scanner images, LiteLLM/ZITADEL connectivity, backups, and support exports.

### Codasaurus SaaS operator

Uses the operator console across tenants only through audited, purpose-bound access. Normal support
starts from telemetry and a customer-generated support bundle, not impersonation.

## Information architecture

```text
Organization switcher
├── Overview
├── Reviews
│   ├── Review inbox
│   └── Review detail / findings
├── Repositories
│   ├── Repository list
│   └── Repository policy
├── Policies
├── Integrations
│   ├── App Center
│   └── Connected
├── Team
│   ├── Members
│   ├── Invitations
│   ├── Roles
│   └── Teams
├── Analytics
├── Audit
└── Organization settings
    ├── General
    ├── Review defaults
    ├── Models and budgets
    ├── Retention and privacy
    ├── Usage and billing/capacity
    └── Danger zone
```

`MCP servers`, `Learning`, and low-level inference settings should not remain unrelated top-level
destinations. MCP belongs in Integrations; learning rules belong in Policies; model configuration and
budgets belong in organization settings. Navigation is capability-filtered but direct URL access still
performs server-side authorization.

## Product-native owner administration

Organization owners need a task-oriented administration workspace:

| Area | Owner capabilities |
| --- | --- |
| Organization | name, slug, plan/capacity, retention, export, deletion workflow |
| Team | invite/revoke, active/pending/deactivated states, roles, teams, last activity |
| GitHub | installation account, repositories, permissions, approvals, resync, uninstall state |
| Review operations | review/job status, safe retry/cancel, policy decision, publication state |
| Integrations | App Center, Connected, OAuth/secret health, reconnect, test, disable |
| Models | LiteLLM aliases, purpose mapping, budget/usage, health, deterministic-only fallback |
| Security | scanner profiles, suppressions, audit events, API tokens, support access |
| Diagnostics | organization-scoped health, correlation IDs, support bundle generation |

Owner diagnostics never expose environment variables, database rows, encryption material, master
keys, raw provider tokens, other tenants, arbitrary SQL, or shell execution.

## Operator console: the Django Admin lesson

Django describes its admin as an internal, model-centric management tool and recommends custom,
process-centric views when users should not think in database tables. Codasaurus should adopt the
operational strengths of Django Admin without introducing Django or exposing a generic CRUD surface.
[Django admin guidance](https://docs.djangoproject.com/en/5.2/ref/contrib/admin/)

The protected `/ops` console is absent from normal navigation and available only to platform operator
identities with MFA and an explicit operator capability.

### Operator areas

- **System:** version, configuration provenance, migrations, dependencies, readiness, region, uptime.
- **Tenants:** organization status, tier/deployment mode, usage, last activity, health, retention;
  search and filters but no raw-table editing.
- **Jobs:** review queue, leases, attempts, dead jobs, durations, safe retry/cancel with reason.
- **GitHub:** installations, permission drift, webhook deliveries, signatures, replay-safe redelivery,
  API rate limits, publication errors.
- **Scanners:** versions/digests, worker capacity, failures, timeouts, output limits, egress denials.
- **Inference:** LiteLLM health, alias availability, provider errors, budgets and aggregate/redacted
  usage; never provider keys or prompt/source content by default.
- **Identity:** ZITADEL connectivity and membership-sync state; identity changes remain in ZITADEL.
- **Storage:** PostgreSQL/Redis/object-store health, backups and retention jobs; no arbitrary queries.
- **Audit and incidents:** operator actions, support sessions, active incidents, feature kill switches.
- **Support:** redacted bundle lookup, correlation timeline, customer-approved tenant session.

### Action safety

- Read-only is the default.
- Every mutation has a narrow named operation, precondition, preview, reason, confirmation, and audit
  event. There is no generic edit-any-field action.
- Destructive actions are asynchronous, reversible where possible, and cannot bypass retention/legal
  holds or tenant authorization.
- A support session is tenant-scoped, read-only by default, purpose-bound, time-limited, prominently
  bannered, and fully audited. Customer approval is required for hosted tenant access except a
  documented emergency process.
- Sensitive fields are redacted consistently in list, detail, export, log, and error views.
- Operator access is separate from organization ownership; a tenant owner cannot grant platform
  operator privileges.

AWS recommends tenant-aware operational views and a repeatable onboarding and management experience,
even when tenants run in isolated stacks. This supports one `/ops` operating model for hosted and
self-hosted deployments rather than one-off customer procedures.
[AWS SaaS operational guidance](https://docs.aws.amazon.com/wellarchitected/latest/saas-lens/general-design-principles.html)

## Visual and interaction direction

Codasaurus should borrow AccuKnox's operational clarity—dense tables, connector catalog, status chips,
drawers, tenant controls—while keeping a distinct code-review identity.

### Design language: Review Desk

- **Typography:** keep Geist for product UI; add a code-specific monospace only inside diffs, rule IDs,
  fingerprints, and logs. Do not use monospace as decorative dashboard chrome.
- **Palette:** neutral canvas and ink with one deliberate review-violet action color; reserve green,
  amber, and red strictly for passed, attention, and blocking states.
- **Layout:** calm left navigation, compact organization/repository context bar, full-width review
  workspace, and split evidence/detail panes. Tables are primary work surfaces, not cards pretending to
  be tables.
- **Density:** comfortable defaults with a compact table option. The review detail prioritizes changed
  code, evidence, provenance, and action—not decorative metrics.
- **Shape:** small radii and thin structural dividers. Different hierarchy levels do not all receive
  identical rounded cards and shadows.
- **Motion:** only for progress, expanding evidence, changed state, or confirmed action; respect
  reduced motion.

Suggested semantic tokens:

| Token | Light value | Purpose |
| --- | --- | --- |
| Canvas | `#F6F8FB` | application background |
| Surface | `#FFFFFF` | work surfaces |
| Ink | `#182230` | primary text |
| Muted ink | `#5D6B7C` | secondary text |
| Rule | `#DCE2EA` | structural borders |
| Review | `#5B50D6` | primary actions/selection |
| Passed | `#18794E` | verified success |
| Attention | `#9A5B13` | degraded/pending |
| Blocking | `#C0362C` | destructive/blocking |

The current monochrome token system can evolve into these semantic roles without replacing the
existing Tailwind/shadcn component foundation.

### Interaction rules

- Use staged disclosure for first-run setup and progressive disclosure for advanced policy. Showing
  common choices first makes complex systems easier to learn and reduces errors.
  [NN/G progressive disclosure](https://www.nngroup.com/articles/progressive-disclosure/)
- Every asynchronous action immediately shows accepted/current/success/failure state and a correlation
  ID for failures.
- Empty states explain why the area is empty and offer one primary next action.
- Destructive controls live near their object, not mixed with ordinary save actions; scope and impact
  are explicit.
- Preserve filters, sorting, selected tab, and scroll position when returning from detail views.
- Drawers are for inspect/compare/quick action; full pages are for configuration and multi-step work.
- Keyboard focus, semantic labels, contrast, responsive behavior, reduced motion, and accessible table
  alternatives are release criteria.

## Delivery order

1. Normalize public auth and setup states; separate operator readiness from user onboarding.
2. Introduce organization context and the target navigation taxonomy.
3. Replace the global setup wizard with the milestone-based first-run journey through first review.
4. Consolidate MCP/tickets/models into Integrations and organization settings.
5. Expand Team into active, pending, deactivated, roles, and teams with capability-aware actions.
6. Build organization diagnostics and support-bundle generation.
7. Build `/ops` read-only views for health, tenants, jobs, webhooks, scanners, and inference.
8. Add tightly scoped operator actions, support sessions, and kill switches only after audit and
   authorization tests exist.
9. Validate hosted-like and self-hosted journeys with the same end-to-end scenario.

## Journey acceptance test

A release passes when an automated test can start from a platform-ready deployment, sign up or accept
an invite, create/join an organization, install the GitHub App, select a repository, choose a profile,
complete a real review, invite a teammate, triage a finding, inspect audit/usage, generate a support
bundle, and verify an operator can diagnose the review through `/ops` without accessing secrets or
another tenant.

