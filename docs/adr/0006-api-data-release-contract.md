# ADR 0006: API, data lifecycle and release parity

- Status: accepted
- Date: 2026-11-27

## Context

A commercial Cloud service and customer-operated installation cannot share one product if APIs,
schema, configuration or releases drift. Customer source/evidence also needs explicit retention,
export, deletion and support-access behavior.

## Decision

- `/api/v1` is the supported product API. OpenAPI is generated and compatibility-diffed.
- Errors have stable safe codes and correlation IDs; pagination, filtering, time and idempotency
  conventions are uniform.
- Migrations are immutable, forward-only files. Changes use expand/backfill/contract with upgrade and
  restore evidence for every supported prior release.
- Every data class has tenant owner, purpose, storage, encryption, access, retention, export and
  deletion behavior. Redis is never sole durable truth.
- Cloud, Compose and Helm use identical application images and migration streams. Environment variables
  bootstrap infrastructure; tenant/repository behavior is database-backed product configuration.
- Release artifacts publish digests, compatibility notes, SBOM and provenance where supported.
- Deprecation requires replacement, usage telemetry, an announced compatibility window and release
  notes.
- Support access is purpose-bound, least-privileged, expiring and audited; source access is exceptional.
- Monetization remains outside this active contract until the separate final planning gate.

## Consequences

Cloud can add operational services without forking review behavior. Self-hosted installations can be
air-gapped and cannot depend on an undisclosed Codasaurus endpoint. Schema and API compatibility become
release gates rather than documentation promises.

## References

- [OpenAPI specification](https://spec.openapis.org/oas/latest.html)
- [NIST Secure Software Development Framework](https://csrc.nist.gov/pubs/sp/800/218/final)
- [SLSA specification](https://slsa.dev/spec/v1.2/)
