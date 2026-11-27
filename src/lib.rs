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
pub mod github_jwt;
pub mod oidc;
pub mod retry;
pub mod ssrf;

// Cross-cutting support modules. Their implementation surface is kept narrow
// inside each module; these remain exported for the existing integration
// harness and downstream embedding users.
pub mod bot_runtime;
pub mod confidence;
pub mod context;
pub mod dep_parser;
pub mod env;
pub mod gates;
pub mod graph;
pub mod metrics;
pub mod registry;
pub mod storage;
pub mod util;
