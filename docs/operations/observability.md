# Observability contract

Codasaurus emits structured `tracing` spans, bounded in-process Prometheus metrics at `/metrics`,
and local process logs. OTLP trace export is optional and vendor-neutral. The process creates no
telemetry exporter or network client unless `OTEL_EXPORTER_OTLP_ENDPOINT` is non-empty.

## Configuration

The exporter uses OTLP over gRPC and the standard OpenTelemetry environment contract:

| Variable | Purpose | Default |
| --- | --- | --- |
| `OTEL_EXPORTER_OTLP_ENDPOINT` | Collector endpoint; setting it enables trace export | disabled |
| `OTEL_TRACES_SAMPLER_ARG` | Parent-based root sampling ratio, inclusive `0..1` | `0.1` |
| `OTEL_SERVICE_NAME` | Standard resource override | `codasaurus` |
| `OTEL_RESOURCE_ATTRIBUTES` | Static deployment resource attributes | none |
| `CODASAURUS_TRUST_TRACE_CONTEXT` | Trust inbound W3C context from a controlled proxy | `0` |
| `RUST_LOG` | Local structured-log filter | `info` |

The span processor has a 2,048-span bounded queue, exports batches of at most 512 every five
seconds, drops rather than blocking request work when saturated, and gets five seconds to flush on
graceful shutdown.

## Correlation

- Every HTTP response has `x-request-id`. A caller UUID is preserved; any missing or malformed value
  is replaced so attacker-controlled strings cannot enter telemetry.
- W3C `traceparent` is accepted only when `CODASAURUS_TRUST_TRACE_CONTEXT=1`, for deployments where
  a controlled proxy sanitizes that header. It is only correlation context and never authorizes a
  user, tenant or action. Public clients cannot force sampling by default.
- GitHub webhook spans record the GitHub delivery UUID. Pull-request enqueue records the durable job
  ID on that span; worker and GitHub API spans use the same job trace after claim.
- Queue job IDs and trace IDs may be searched in logs, but must never be metric labels.

Durable queue execution may start a new trace after a restart. `github.delivery_id` and
`review.job_id` provide the audited link across that asynchronous boundary until trace context is
persisted with the Milestone 3 review plan.

## Safe attributes and redaction

Allowed attributes are bounded operational metadata: normalized route, HTTP method/status, stable
operation name, queue job/attempt, GitHub delivery UUID, service version and deployment environment.
The OTLP layer exports only spans explicitly assigned to the `codasaurus.telemetry` allowlist target;
ordinary application spans and events remain local even when an exporter is enabled.

Do not record authorization/cookie headers, tokens, private keys, webhook bodies, diffs, source
content, prompts, model responses, raw URLs/query strings, email, user/tenant/repository names, raw
SQL values or arbitrary error bodies. Tenant identifiers require a reviewed pseudonymization and
access/retention policy before use. Metrics additionally prohibit request, trace, delivery and job
identifiers because they create unbounded cardinality.

## Local validation

1. Run an OpenTelemetry Collector with a debug trace exporter and set
   `OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4317`.
2. Send a request with a UUID `x-request-id`; verify the same response header and an
   `http.server.request` span.
3. Deliver a signed pull-request webhook and follow `github.delivery_id` to `review.job_id`, then the
   `review.job` and `github.api.request` spans.
4. Search exported attributes and logs for representative secret values and source fixture text;
   both searches must return no matches.
5. Scrape authenticated `/metrics` and import the dashboard JSON under
   `deploy/observability/grafana/dashboards/`.

Operational dashboards live in that directory so changes are versioned and reviewed with the code.
