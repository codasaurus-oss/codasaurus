# ADR 0003: Durable and idempotent review execution

- Status: accepted
- Date: 2026-11-27

## Context

GitHub can redeliver webhooks, workers can terminate, pull-request heads can change, and publication
can partially succeed. GitHub recommends validating signatures, using the delivery ID, checking event
type/action, responding within ten seconds and processing asynchronously.

## Decision

- Verify the raw request HMAC before parsing or persistence; unsigned/invalid requests fail closed.
- Deduplicate `X-GitHub-Delivery` and persist accepted work before returning success.
- A review identity includes provider installation, repository, pull request, immutable head SHA and
  policy/profile version.
- Reviews use explicit persisted stages. Terminal states distinguish completed, partial,
  failed-retryable, failed-final, cancelled-superseded and skipped-policy.
- PostgreSQL is the durable queue. Claims use `FOR UPDATE SKIP LOCKED`, a unique lease ID, expiry,
  heartbeat, bounded attempts and visible dead letters.
- Newer heads supersede stale work safely; completed historical evidence is never rewritten.
- GitHub checks/comments use stable external identifiers and reconciliation so retries do not duplicate
  publication.
- Tenant fairness and workload-class concurrency are enforced before scale-out queues are introduced.

`SKIP LOCKED` provides a queue-like view and intentionally does not provide a general consistent
snapshot, so it is confined to the claim transaction. Redis may wake workers but is never queue truth.

## Consequences

A dependency failure cannot produce a clean status. Recovery favors idempotent replay over exactly-once
claims, because exactly-once external effects cannot be guaranteed across PostgreSQL and GitHub.

## References

- [GitHub webhook best practices](https://docs.github.com/en/webhooks/using-webhooks/best-practices-for-using-webhooks)
- [GitHub webhook validation](https://docs.github.com/en/webhooks/using-webhooks/validating-webhook-deliveries)
- [PostgreSQL SELECT locking](https://www.postgresql.org/docs/current/sql-select.html)
