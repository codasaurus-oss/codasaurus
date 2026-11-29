# ZITADEL identity setup

Codasaurus can use ZITADEL as its identity provider. ZITADEL manages user
identities, passwords, MFA, passkeys, and federation. Codasaurus links verified
provider identities to their workspace memberships, roles, and invitations.

## Local Compose

1. Copy `.env.example` to `.env` and replace the local ZITADEL master key and
   first-admin password.
2. Start the identity profile:

   ```bash
   docker compose --profile identity up -d postgres redis zitadel
   ```

3. Open the ZITADEL console at
   `http://host.docker.internal:8080/ui/console?login_hint=zitadel-admin@zitadel.localhost`.
4. Create a project named `Codasaurus`, then create a web application using
   Authorization Code with PKCE. Add this redirect URI:

   ```text
   http://localhost:3000/api/auth/oidc/callback
   ```

5. Set the resulting client ID and secret in `.env`:

   ```dotenv
   CODASAURUS_AUTH_MODE=zitadel
   ZITADEL_ISSUER=http://host.docker.internal:8080
   ZITADEL_CLIENT_ID=...
   ZITADEL_CLIENT_SECRET=...
   ```

6. Start Codasaurus. After the OIDC client is configured, regular users sign in
   through ZITADEL. Invite users to a Codasaurus workspace using the email address
   that ZITADEL will verify. The invite is redeemed on provider sign-in.

The local Compose profile uses ZITADEL's built-in Login V1 UI. This setting
takes effect when creating the ZITADEL instance. If an existing instance uses
Login V2, update its login settings in the console or configure the separate
Login V2 service. For production, deploy ZITADEL with a stable HTTPS issuer and
its recommended login service, then point Codasaurus at that issuer.
[ZITADEL deployment guide](https://zitadel.com/docs/self-hosting/deploy/overview)

## Ownership boundary

ZITADEL authenticates users. Codasaurus verifies the issuer and subject and
resolves workspace membership locally for each dashboard session. Codasaurus
owns repository access, review policy, GitHub installation ownership, and audit
records. Configure provider deactivation and logout deliveries using the
[organization migration runbook](operations/organization-migration.md).

