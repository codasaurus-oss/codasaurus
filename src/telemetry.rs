//! Process-wide tracing configuration and safe HTTP correlation.
//!
//! Domain code emits `tracing` spans and events. OTLP is an optional application-boundary
//! concern: no exporter or network client is created unless `OTEL_EXPORTER_OTLP_ENDPOINT` is set.

use anyhow::{Context, Result};
use opentelemetry::{global, propagation::Extractor, trace::TracerProvider as _};
use opentelemetry_sdk::{
    propagation::TraceContextPropagator,
    trace::{BatchConfigBuilder, BatchSpanProcessor, Sampler, SdkTracerProvider},
    Resource,
};
use std::time::Duration;
use tracing_opentelemetry::OpenTelemetrySpanExt;
use tracing_subscriber::{
    filter::filter_fn,
    layer::{Layer, SubscriberExt},
    util::SubscriberInitExt,
};

/// Only explicitly allowlisted spans under this target are exported.
pub const OTEL_TARGET: &str = "codasaurus.telemetry";

const DEFAULT_SAMPLE_RATIO: f64 = 0.1;
const MAX_QUEUE_SIZE: usize = 2_048;
const MAX_EXPORT_BATCH_SIZE: usize = 512;
const EXPORT_DELAY: Duration = Duration::from_secs(5);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

/// Keeps the optional provider alive and flushes its bounded queue on shutdown.
pub struct TelemetryGuard {
    provider: Option<SdkTracerProvider>,
}

impl TelemetryGuard {
    pub fn shutdown(mut self) {
        if let Some(provider) = self.provider.take() {
            if let Err(error) = provider.shutdown_with_timeout(SHUTDOWN_TIMEOUT) {
                eprintln!("OpenTelemetry shutdown failed: {error}");
            }
        }
    }
}

impl Drop for TelemetryGuard {
    fn drop(&mut self) {
        if let Some(provider) = self.provider.take() {
            let _ = provider.shutdown_with_timeout(SHUTDOWN_TIMEOUT);
        }
    }
}

/// Install the single process subscriber.
///
/// Local structured logs are always enabled. OTLP trace export is opt-in through the standard
/// `OTEL_EXPORTER_OTLP_ENDPOINT`; the exporter uses the remaining standard `OTEL_*` variables.
pub fn init() -> Result<TelemetryGuard> {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let fmt = tracing_subscriber::fmt::layer().with_target(false);

    let provider = if std::env::var("OTEL_EXPORTER_OTLP_ENDPOINT")
        .ok()
        .is_some_and(|value| !value.trim().is_empty())
    {
        let sample_ratio = parse_sample_ratio(std::env::var("OTEL_TRACES_SAMPLER_ARG").ok())?;
        let exporter = opentelemetry_otlp::SpanExporter::builder()
            .with_tonic()
            .build()
            .context("build OTLP gRPC trace exporter")?;
        let processor = BatchSpanProcessor::builder(exporter)
            .with_batch_config(
                BatchConfigBuilder::default()
                    .with_max_queue_size(MAX_QUEUE_SIZE)
                    .with_max_export_batch_size(MAX_EXPORT_BATCH_SIZE)
                    .with_scheduled_delay(EXPORT_DELAY)
                    .build(),
            )
            .build();
        let service_name = std::env::var("OTEL_SERVICE_NAME")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| "codasaurus".to_owned());
        let provider = SdkTracerProvider::builder()
            .with_resource(Resource::builder().with_service_name(service_name).build())
            .with_sampler(Sampler::parent_based(Sampler::TraceIdRatioBased(
                sample_ratio,
            )))
            .with_span_processor(processor)
            .build();
        global::set_text_map_propagator(TraceContextPropagator::new());
        global::set_tracer_provider(provider.clone());

        let tracer = provider.tracer("codasaurus");
        tracing_subscriber::registry()
            .with(filter)
            .with(fmt)
            .with(
                tracing_opentelemetry::layer()
                    .with_tracer(tracer)
                    .with_filter(filter_fn(|metadata| metadata.target() == OTEL_TARGET)),
            )
            .try_init()
            .context("install tracing subscriber")?;
        Some(provider)
    } else {
        tracing_subscriber::registry()
            .with(filter)
            .with(fmt)
            .try_init()
            .context("install tracing subscriber")?;
        None
    };

    Ok(TelemetryGuard { provider })
}

fn parse_sample_ratio(value: Option<String>) -> Result<f64> {
    let Some(value) = value.filter(|value| !value.trim().is_empty()) else {
        return Ok(DEFAULT_SAMPLE_RATIO);
    };
    let ratio: f64 = value.parse().with_context(|| {
        format!("OTEL_TRACES_SAMPLER_ARG must be a number from 0 to 1, got {value:?}")
    })?;
    if !(0.0..=1.0).contains(&ratio) {
        anyhow::bail!("OTEL_TRACES_SAMPLER_ARG must be from 0 to 1, got {ratio}");
    }
    Ok(ratio)
}

pub fn set_remote_parent(headers: &axum::http::HeaderMap, span: &tracing::Span) {
    if !std::env::var("CODASAURUS_TRUST_TRACE_CONTEXT")
        .ok()
        .is_some_and(|value| crate::util::flag_truthy(&value))
    {
        return;
    }
    let parent =
        global::get_text_map_propagator(|propagator| propagator.extract(&HeaderExtractor(headers)));
    let _ = span.set_parent(parent);
}

struct HeaderExtractor<'a>(&'a axum::http::HeaderMap);

impl Extractor for HeaderExtractor<'_> {
    fn get(&self, key: &str) -> Option<&str> {
        self.0.get(key).and_then(|value| value.to_str().ok())
    }

    fn keys(&self) -> Vec<&str> {
        self.0.keys().map(axum::http::HeaderName::as_str).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_sample_ratio() {
        assert_eq!(parse_sample_ratio(None).unwrap(), DEFAULT_SAMPLE_RATIO);
        assert_eq!(parse_sample_ratio(Some("0.25".into())).unwrap(), 0.25);
        assert!(parse_sample_ratio(Some("1.1".into())).is_err());
        assert!(parse_sample_ratio(Some("invalid".into())).is_err());
    }
}
