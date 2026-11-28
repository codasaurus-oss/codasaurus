# PostgreSQL backup and restore

Codasaurus stores account, repository, review, and queue data in PostgreSQL. The Compose stack
also gives LiteLLM its own database, and the optional local ZITADEL service uses a separate
database. Include all databases used by your deployment in its backup policy. Redis holds
temporary state such as outstanding OIDC sign-in attempts and rate limits.

Use managed snapshots and point-in-time recovery for hosted production databases. The logical
backup below is suitable for a self-hosted upgrade checkpoint or a restore drill. A logical
dump covers one database at a time. For a checkpoint that must be consistent across services,
pause writes across those services or coordinate snapshots before starting the upgrade.
Preserve the deployment configuration and credential keys in your secret store, including
`LITELLM_SALT_KEY` and the ZITADEL master key if you run those services.
[PostgreSQL backup options](https://www.postgresql.org/docs/current/backup.html)

## Take a Compose checkpoint

Run from the deployment directory and set `backup_storage` to a restricted, encrypted
directory. The resulting archives contain customer data and may contain service credentials.

```sh
umask 077
backup_dir="$(mktemp -d "${backup_storage:?Choose an encrypted backup directory}/codasaurus-backup.XXXXXX")"
docker compose exec -T postgres pg_dump -U codasaurus -Fc codasaurus \
  > "$backup_dir/codasaurus.dump"
docker compose exec -T postgres pg_dump -U codasaurus -Fc litellm \
  > "$backup_dir/litellm.dump"
```

Check each dump command's exit status before using its archive. If ZITADEL runs in this
stack, repeat the dump for the `zitadel` database. Record the running image digests, the
PostgreSQL major version, the installed extensions, and the checkpoint time. Move the
archives to the designated backup location.
[PostgreSQL pg_dump](https://www.postgresql.org/docs/current/app-pgdump.html)

## Verify a restore in isolation

Configure the PostgreSQL service name `codasaurus-restore-check` to point to a disposable
server with the source extensions available. Keep application services stopped during the drill.
The database name used here must be new. Use the same or a supported newer PostgreSQL major
version for the server and use its client tools.

```sh
PGSERVICE=codasaurus-restore-check createdb codasaurus_restore_check
PGSERVICE=codasaurus-restore-check pg_restore --exit-on-error --single-transaction \
  --no-owner --no-privileges --dbname=codasaurus_restore_check "$backup_dir/codasaurus.dump"
PGSERVICE=codasaurus-restore-check psql -X -v ON_ERROR_STOP=1 -d codasaurus_restore_check \
  -c 'SELECT version FROM _sqlx_migrations WHERE success ORDER BY version DESC LIMIT 1'
```

Compare the latest migration and counts for users, repositories, reviews, findings, and review
jobs with the source checkpoint. Verify the review job constraints, then record the recovery
duration. For actual recovery, restore into a new deployment with the required roles and grants
and retain the old deployment until validation succeeds. Review restored jobs and restrict
provider egress before starting the worker, because jobs may already have published results
since the checkpoint. A database-only check does not validate sign-in or provider connectivity.
[PostgreSQL pg_restore](https://www.postgresql.org/docs/current/app-pgrestore.html)
