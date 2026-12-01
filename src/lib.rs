//! Codasaurus backend: a self-hosted GitHub App and review worker.
//!
//! The crate is intentionally kept as one application package. Its module
//! tree follows runtime boundaries: HTTP/API, review/bot orchestration, data
//! access, inference/integrations, and pure detector/indexing logic. Internal
//! support modules stay crate-visible; only the modules used by the binary and
//! integration harness are exported.

// HTTP boundary and authenticated application services.
pub mod api;
pub mod serve;

// Review orchestration and durable state.
pub mod bot;
pub mod db;
pub mod learning;
pub mod redis;
pub mod state;

// Pure review domain and detector APIs.
pub mod baseline;
pub mod config;
pub mod detectors;
pub mod index;
pub mod llm;
pub mod mcp;
pub mod parser;

// Authentication and provider integrations used by the application boundary.
pub(crate) mod github_api;
pub mod github_jwt;
pub mod oidc;
pub mod retry;
pub mod ssrf;

// Cross-cutting support modules. Their implementation surface is crate-local;
// integration-facing behavior is exposed through the domain modules above.
pub(crate) mod bot_runtime;
pub(crate) mod confidence;
pub(crate) mod context;
pub(crate) mod dep_parser;
pub(crate) mod deployment;
pub(crate) mod env;
pub(crate) mod gates;
pub(crate) mod graph;
pub(crate) mod metrics;
pub(crate) mod registry;
pub(crate) mod severity;
pub(crate) mod storage;
pub(crate) mod telemetry;
pub(crate) mod util;
