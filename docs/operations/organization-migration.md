# Organization migration

Migration 0033 creates the default organization, backfills existing membership assignments and valid
GitHub installation IDs, and adds required ownership to legacy tenant data. Teams can reuse a slug
across organizations. A team member must belong to the same organization as the team.

Existing application writes use the default organization. A database check rejects other organization
IDs on legacy tables because repository, review, job, and settings code still includes instance-wide
lookups. Identity records and sessions remain instance-wide. Tenant settings in `app_config` still
need a per-key migration.

Migration 0034 reconciles legacy role changes and makes default-organization membership a
requirement for dashboard sessions. The compatibility trigger mirrors legacy user creation and role
changes into that membership. Updating an existing user cannot restore a deleted membership.

Migration 0035 provides the resolved organization to dashboard resource queries. Migration 0036
enforces matching organization IDs between repositories, reviews, and findings while preserving
finding deletion when its review is deleted.

Migration 0037 changes OIDC account resolution to the verified issuer and subject. Existing email-only
OIDC accounts need an operator to verify the exact issuer, subject and local user ID in the identity
provider before inserting their mapping into `oidc_identities`. Never derive the subject from email.
Keep a tested local recovery account until the mapping is verified. New accounts require a verified
email and a pending invite unless open join is explicitly enabled. ZITADEL can supply the email via
UserInfo, whose subject must match the ID token. The former unverified-email option has no effect.
[OpenID Connect claim stability](https://openid.net/specs/openid-connect-core-1_0.html#ClaimStability)
and [ZITADEL claims](https://zitadel.com/docs/apis/openidoauth/claims).

Migration 0038 exposes membership grants to authorization. Existing grant arrays retain role
defaults because they mix defaults with explicit choices. New invites can delegate repository
editing and removal or finding moderation. A member with delegated moderation must identify an
existing finding in their organization's repository. Changing a member's role clears explicit grants.

Migration 0039 revokes dashboard sessions when their default membership is removed. Restoring
membership requires a new sign-in. PostgreSQL session expiration and cookie lifetime now share
`CODASAURUS_SESSION_MAX_AGE_SECS` for newly issued sessions.

The existing bootstrap assignment is the instance operator grant. An ordinary organization owner
can manage members through invitations. Only the operator can write, test, read, or clear instance
OIDC settings, use the setup admin route after bootstrap, or transfer the operator grant. Transfers
validate the current grant and receiving owner in one transaction.

## GitHub installation changes

To register the private GitHub App for an organization, enter its GitHub login in the setup wizard
and open the wizard from the public origin that receives the GitHub callback. If the organization
blocks the app or requires approval, an organization owner must approve it in GitHub. The manifest
callback uses a single-use state tied to that browser. Restart registration if it expires.
The generated app is private, so GitHub only offers installation on its owning account. Create
it under the organization that owns the repositories.

Migration 0040 records whether each installation is active, suspended, or removed. A suspended app
cannot be used to mint new review tokens. Removing an installation disables its connected
repositories and makes that installation ID terminal locally. Reinstall the app to connect again.
Repository-level detach events disable only repositories under the recorded installation owner.
PR deliveries can discover a paused repository through an already active installation.
Discovering a repository through a PR leaves existing connections intact.
Sync preserves the original repository ID when a different GitHub repository reuses its name.
Resync legacy entries that lack a GitHub repository ID before starting reviews.

[GitHub App manifest registration](https://docs.github.com/en/apps/sharing-github-apps/registering-a-github-app-from-a-manifest)
[GitHub App visibility](https://docs.github.com/en/apps/creating-github-apps/registering-a-github-app/making-a-github-app-public-or-private)
and [installation webhook events](https://docs.github.com/en/webhooks/webhook-events-and-payloads#installation).

## Review policy history

Migration 0041 adds organization-owned policy revisions and links new completed reviews to the
revision used by the review pipeline. Existing reviews keep their history with an empty revision.
The review detail API exposes the recorded detector toggles, gate conditions, severity thresholds,
and selected workflow options. It excludes credentials, free-text instructions, and path patterns.
A rerun of the same commit replaces its result and revision together.

The repository update API applies only the fields included in a request. Pause and enable actions
send only the new active state, so a settings edit made in another browser is preserved.

Migration 0042 moves the saved review strictness to the default organization and removes the
instance setting. Owners still use the Review strictness control in Settings. Clearing the
organization default restores the deployment profile for repositories that inherit it.

Migration 0045 adds a GitHub check checkpoint when a review finishes. If GitHub rejects a
queued check, the review result stays available and the queue retries the saved check. After
the retry limit, operators can replay the dead-lettered job.

## Workspace sessions and enrollment

Migration 0046 selects an active organization on each dashboard session. When an account has
memberships in multiple workspaces, use the organization selector in the dashboard header.
Removing a membership revokes sessions active in that workspace. The member's account and
sessions in other workspaces are preserved.

Migration 0047 scopes member administration and its audit entries to the active workspace.
Administer instance settings, the GitHub App and legacy integrations from the instance workspace.

Migration 0048 adds workspace invitations. Secondary workspaces use an identity provider, and
owners must invite the address the provider verifies. The user signs in through the provider
using that address. An already linked account can gain an additional membership this way.
An unlinked identity with the same email as an existing account requires a verified account link.

Migration 0049 records provider deactivation, reactivation and removal by verified issuer and
subject. Configure a ZITADEL Actions v2 JSON event target at
`https://<codasaurus-host>/api/auth/zitadel/events`. Store its signing key in
`CODASAURUS_ZITADEL_EVENT_KEY` and register the target for `user.deactivated`,
`user.reactivated` and `user.removed` in the same ZITADEL instance as the configured OIDC
issuer. A deactivation or removal revokes the affected provider sessions and blocks further
sign-in. Session rows that lack provider attribution are revoked for the linked account too.
Reactivation requires signing in again. Delivery uses the event sequence to handle
duplicates and delayed events. The event endpoint accepts signatures within five minutes.
[ZITADEL Actions event setup](https://zitadel.com/docs/guides/integrate/actions/testing-event)

Migration 0050 keys review comment IDs and SHA claims by organization. Queued workers carry
the job's organization through repository lookup, installation authorization and claim release.
GitHub installation status changes are applied and audited under the recorded installation owner.
Repository discovery and review admission still use the instance workspace during the ownership cutover.

Migration 0051 adds OIDC back-channel logout. Register
`https://<codasaurus-host>/api/auth/oidc/backchannel-logout` on the OIDC application.
After sign-in, sessions store the provider's session ID when the ID token includes one.
A signed logout for that ID revokes the matching session. A signed subject-only logout
revokes the account's provider sessions for that issuer. PostgreSQL records a cutoff so
a delayed sign-in callback cannot recreate a session the provider has already ended.
Existing sessions gain a provider session ID on their next sign-in.
[ZITADEL back-channel logout setup](https://zitadel.com/docs/guides/integrate/back-channel-logout)

Migration 0052 keys learning rules and finding dismissals by workspace. Existing feedback stays
in the instance workspace. Dashboard moderation uses the active workspace, and review workers
filter findings and load feedback in the job's workspace. GitHub reactions and review-thread
updates require a matching repository ID and active installation. Comment commands require a
verified repository connection in the instance workspace during the remaining cutover. Resync
legacy repository entries that lack a GitHub repository ID before using comment commands.

Migration 0053 keys symbol, call graph, status and optional pgvector rows by workspace. Existing
indexes stay with the instance workspace. Push indexing checks the signed repository and
installation IDs before requesting source files. Reviews and comment commands query the index in
their workspace.

## Deploy and verify

Take a database snapshot before deploying. SQLx applies the migration in one transaction. The
constant ownership default avoids a row rewrite, but constraint validation can scan tables and the
DDL can block concurrent traffic. Plan a maintenance window for deployments with existing data.

Use the PostgreSQL integration tests to check both a fresh SQLx migration and an upgrade from a
populated version 32 schema. Confirm that existing findings, member grants, and external installation
IDs survive, current queue writers still work, and invalid team and job ownership is rejected.

If the migration fails, SQLx rolls back the transaction. If the upgrade succeeds and a binary
rollback is needed, use the pre-upgrade snapshot or run a compatibility check first. An older SQLx
migrator may reject an applied version absent from its embedded migration set.

## Before enabling a second tenant

Reconcile bootstrap memberships and installations with their current legacy sources at cutover.
Route and authorize repository, queue, and dashboard operations by organization. Apply tenant keys
and composite relationships alongside the new queries. Remove bootstrap defaults and compatibility
checks only after that cutover and its cross-organization tests pass.

[PostgreSQL column changes](https://www.postgresql.org/docs/current/ddl-alter.html)
and [constraint behavior](https://www.postgresql.org/docs/current/ddl-constraints.html).
