# ADR 0004: Scanner isolation, finding identity and evidence

- Status: accepted
- Date: 2026-11-27

## Context

Repositories and third-party scanners are hostile-input boundaries. Running scanner code inside the
API or review worker would share filesystem, network, memory and credentials with the control plane.
Different tools also report incompatible severity, location and identity formats.

## Decision

- Built-in and external analysis implement one versioned capability/request/result contract.
- External scanners execute out of process in non-root, read-only, resource-bounded runners with
  scratch isolation and denied egress unless a declared capability requires it.
- Tool binaries/images are version- and digest-pinned. Admission requires license, provenance,
  normalization fixtures, benchmark evidence, redaction and failure-isolation tests.
- A normalized finding records origin, tool/rule/advisory/version, fingerprint, severity, confidence,
  location, evidence, remediation, validation and policy effect as distinct fields.
- Fingerprints are deterministic from stable semantic identity. Deduplication preserves all origins.
- Raw/large artifacts live in object storage with tenant-prefixed keys, checksum, media type, size,
  encryption and retention metadata; PostgreSQL stores authoritative references.
- Scanner crash, timeout, cancellation, malformed output or output overflow affects only that run and
  produces an explicit incomplete/partial result.
- Scanners do not execute repository build scripts or mutate the checkout by default.

## Consequences

Scanner integration is slower than spawning arbitrary CLIs, but tools remain replaceable and failures
cannot compromise review truth. Severity from a tool never automatically grants merge-blocking
authority.

## Rejected alternatives

- Fork each scanner: rejected until an upstream/compatibility need is proven.
- Load scanner libraries in process: rejected because privilege and failure isolation are inadequate.
- Store all raw reports in PostgreSQL: rejected because retention and size profiles differ.
