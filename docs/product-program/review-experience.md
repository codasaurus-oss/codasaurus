# Review experience and feature parity

Codasaurus should get a workspace from sign-in to a real PR review with one clear next action. The
hosted and self-hosted editions use the same workspace screens. Operators manage deployment
credentials and health in the instance setup and operator surfaces. Workspace members manage
repositories, review policies, and integrations in the product.

## What the references show

| Workflow | Verified reference | Codasaurus starting point |
| --- | --- | --- |
| Activation | The supplied CodeRabbit screens show GitHub account selection, optional Slack, and a first-review checklist. | ZITADEL sign-in, workspace switching, GitHub installation and sync, and a first-review dashboard card. Installation claiming for secondary workspaces still needs a verified callback. |
| Review and verification | CodeRabbit documents sandboxed analysis, contextual retrieval, specialized review and verification agents, and pre-merge checks. CodeAnt documents configurable PR checks and custom prompts. | The durable review worker, deterministic detectors, LiteLLM, GitHub Checks, workspace learning and indexes, and review-policy snapshots already run. Scanner isolation, structured review settings, normalized evidence, and explicit verification results still need work. |
| PR triage | CodeRabbit publicly describes priority, risk, estimated review effort, stale and overlapping work, and reviewer suggestions. | The workspace inbox shows the most recent recorded review per PR and prioritizes failures and errors. Open a row to check GitHub state or request a reviewer. |
| Security | CodeAnt documents dedicated application security, IaC and secrets views. The supplied CodeRabbit screens show repository scan coverage and scan actions. | PR checks and review findings exist. Repository-wide scanning, evidence coverage, and finding lifecycle need separate acceptance. |
| Delivery and automations | The screenshots show Slack, PR reminders, scheduled reports, and issue and incident triggers. | Review publication to GitHub exists. Workspace notification delivery, digests, and approval-backed workflow actions are gaps. |
| Connections | The screenshots show workspace connectors, personal accounts, and scope assignments. | MCP server management and OAuth exist. Credential ownership, per-repository grants, and personal scope need completion. |
| Analytics and surfaces | The references show review quality, timing, exports, CLI and IDE use, and a coding agent. | The dashboard has activity, outcomes and detector rollups, and Codasaurus has a CLI. IDE workflows, permission-consistent export, attribution, verification, and suggested changes with human approval need tracked acceptance. |

Sources are [CodeRabbit architecture](https://docs.coderabbit.ai/overview/architecture),
[CodeRabbit Triage](https://www.coderabbit.ai/triage), [CodeRabbit's triage design](https://www.coderabbit.ai/blog/rethinking-pr-triage-from-first-principles),
[CodeAnt PR status checks](https://docs.codeant.ai/pull_request/statusChecks),
[CodeAnt custom prompts](https://docs.codeant.ai/pull_request/custom_prompts/introduction), and
[CodeAnt application security](https://docs.codeant.ai/control_center/security).

The signed-in CodeRabbit workspace exposed the Triage navigation and PR Automations, while its
Triage overview required a seat. The Slack screen showed a separate connection flow and an activity
view for agent runs. The public Triage documentation supplies the inbox behavior described below.

## Activation and daily use

1. Sign in and join or create a workspace. An invited user lands in the workspace they joined.
2. A permitted member chooses a GitHub account, completes installation on GitHub, and returns to
   Codasaurus. The workspace shows installation approval, repository sync progress, and recovery for
   missing permission or failed sync.
3. Select a repository and enable reviews. Show inherited review policy and keep the defaults
   available. Pick an eligible open PR once manual review admission exists, or open a new PR on
   GitHub with the current automatic review path.
4. Show queue and publication progress for the first review, then open the review result. Make Slack,
   email, ticket context, and advanced policies optional and available after setup.
5. For returning users, put daily work in **Triage** and review inspection in **Reviews**. Keep
   **Repositories**, **Connections**, and **Settings** accessible from the active workspace.
   Group detector and scanner evidence under **Security** when repository-wide evidence is available.

The current dashboard derives first-review guidance from persisted repository and installation
status. It routes connection recovery to the existing repository management screen and routes users
with a reviewable repository to GitHub pull requests. There is no new review creation API in this slice.

## PR triage

The current Triage page lists the latest recorded review per repository and pull request over
30 days. It puts failed reviews and review errors first, then reviews in progress. Repository and
state filters are applied in PostgreSQL, and results link to the existing review detail. Open
**PR status** to fetch the current GitHub lifecycle, compare the reviewed commit with the PR head,
and see reported merge conflicts and requested reviewers. Workspace maintainers and owners can
request a GitHub user on an open, non-draft PR through the existing GitHub App installation.

Triage answers what should be reviewed next and who owns the next action. Keep security finding
triage as a distinct workflow with assignment, dismissal, exception expiry and an audit trail.

- Persist provider PR identity, current head, lifecycle, author, reviewer requests, required check
  state and the last meaningful transition. Reconcile webhook delivery with bounded backfill.
- Show draft, awaiting Codasaurus, awaiting reviewer, author action needed, ready to merge, and
  unknown where evidence is incomplete. Evaluate readiness against the current head and provider
  checks. A passing Codasaurus review alone does not establish merge readiness.
- Rank independently of workflow state. Start with observable signals such as blocking findings,
  age, requested review, policy-critical paths and change size. Explain the reasons in each row.
  Add ticket-priority and overlapping-change context once the requisite data is available.
- Repository and review-state filters are available. Author filters and saved views are deferred.
- Prove handling of stale reviews after a push, closed and merged PRs, partial provider data, and
  cross-workspace list and detail access. Test that unknown status remains distinct from readiness.

## Slack and email

This work is deferred while Codasaurus focuses on the core GitHub workflow.

Add an organization-owned notification outbox beside the existing review workflow. Persist
delivery intent with the eligible event and deduplicate by workspace, destination, event and
subject revision. Resolve permissions and connection status before delivery. Track attempts,
provider receipts, suppression and terminal failure. Provider retries can still duplicate a
message if the provider accepted it and its response was lost.

- Start with Slack channel delivery through a channel-scoped installation and email through an
  operator-configured authenticated transport. Workspace owners choose destinations and event types.
  Personal email preferences apply to verified recipients. A destination preview uses synthetic data.
- Start with first review published, blocking findings, and reviews waiting for people. Add optional
  digests with a timezone and quiet hours. Keep private source, finding bodies, and credentials out
  of messages by default. Use authenticated links and verify channel and repository mappings.
- Handle Slack's rate-limit response and distinguish revoked, invalid, delayed and successful
  delivery. Provider failures must leave PR review publication independent. Follow with Slack
  commands, DMs, and signed inbound triggers. Add Teams and Discord once the delivery contract passes.
  [Slack incoming webhooks](https://docs.slack.dev/messaging/sending-messages-using-incoming-webhooks/)
  · [Slack rate limits](https://docs.slack.dev/apis/web-api/rate-limits/)

## Connector coverage

The requested catalog is the evaluation backlog. Show a connector as available after its install,
permission, disconnect and tenant-isolation checks pass. Native GitHub remains the authority for
repository access and actions. Reuse LiteLLM and remote MCP servers for bounded read context.
Codasaurus owns credential scope, destination authorization, delivery and approvals.

| Priority | Workspace connectors from the request | First use |
| --- | --- | --- |
| Review and notification | GitHub, Jira, Linear, Sentry, Custom, plus Slack and email | Connect repositories, add ticket and incident context, deliver review events. |
| SCM and CI | GitLab, GitLab Self-Hosted, Bitbucket, Azure DevOps, CircleCI, Jenkins | Provider-specific review lifecycle and CI evidence after GitHub acceptance. |
| Knowledge and on-call | Asana, Trello, Notion, Figma, Google Drive, OneDrive, Google Calendar, Datadog, PagerDuty, PostHog, AWS, Google Cloud Platform, Google Cloud Logging, BigQuery | Authorized context for review and incident analysis. |
| Business systems | Amplemarket, Canva, Customer.io, Google Ads, Google Analytics, Google Search Console, Gong, HubSpot, Intercom, LinkedIn Ads, Pylon, Reddit Ads, Salesforce, Semrush, X Ads, Zendesk | Add documented use cases and per-provider contract tests before enabling general access. |

Personal connections have separate user and workspace ownership, activation, encryption, and
revocation. The requested personal catalog includes Bitly, Box, Calendly, Cloudflare, Dropbox,
Google, Jira, Linear, Miro, Notion, PagerDuty, PostHog, Postman, Sentry, Stripe, Todoist, Vercel and
Slack. Personal credentials are available only for that user's explicitly initiated private workflow.

## Delivery order and acceptance

1. **Activation.** Finish M1 authorization for installations, repository access, and credentials.
   Verify personal and organization installs, interrupted return and resume, and first review on a
   real PR in hosted-like and self-hosted deployments.
2. **Triage and notifications.** Add the current-head PR projection and test two workspaces end to
   end. Deliver one opt-in Slack notification and one email per eligible event in a real test
   workspace. Exercise rate limits, replay and revoked connections.
3. **Review, verification and security.** Expose evidence provenance, scanner coverage, reasoned
   review verdicts, learnings, repository policies, and CI results. Use isolated execution for
   untrusted repository code and keep checks and optional inference explainable.
4. **Automation and broader parity.** Add reports, connector scopes, provider adapters, and
   human-approved actions. Benchmark review quality, false positives, time to first result and
   operator recovery. Use these results to substantiate Codasaurus's differentiators, including
   actionable dependency and hallucinated-import evidence and an offline deterministic review path.

Billing and seat monetization stay outside this program increment.
