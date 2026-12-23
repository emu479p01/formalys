//! Connectors that run an AI command-line tool inside a boundary.
use super::connector::{Agent, CliConfig, Failure};
use serde_json::{Value, json};

/// Fails when any part of the boundary is missing.
pub(crate) fn claude(_config: CliConfig) -> Result<Box<dyn Agent>, Failure> {
    Err(Failure::Unavailable)
}

/// The body of `GET /api/ai/cli-status`.
pub(crate) fn status(_config: &CliConfig) -> Value {
    json!({
        "claude": {"installed": false, "supported": false, "checks": [], "ready": false},
        "codex": {"installed": false, "supported": false, "reason": "not_supported"},
    })
}
