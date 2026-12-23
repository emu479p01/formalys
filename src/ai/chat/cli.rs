//! Connectors that run an AI command-line tool inside a boundary: the launcher's walls, a listener per run,
//! and a self-test. Fails closed: a missing wall or a failed self-test means the CLI cannot start.
pub(crate) mod agent;
pub(crate) mod http;
pub(crate) mod launcher;
pub(crate) mod listener;
pub(crate) mod probe;
pub(crate) mod proxy;
pub(crate) mod sandbox;
pub(crate) mod status;
pub(crate) mod stream;

use super::connector::{Agent, CliConfig, Failure};
use serde_json::Value;

/// Fails when any part of the boundary is missing.
pub(crate) fn claude(config: CliConfig) -> Result<Box<dyn Agent>, Failure> {
    let launcher = std::env::current_exe().map_err(|_| Failure::Unavailable)?;
    let readiness = status::check(&config.home, &launcher);
    match readiness.binary {
        Some(binary) if readiness.ready => Ok(Box::new(agent::Claude {
            home: config.home,
            binary,
            launcher,
        })),
        _ => Err(Failure::Unavailable),
    }
}

/// The body of `GET /api/ai/cli-status`.
pub(crate) fn status(config: &CliConfig) -> Value {
    match std::env::current_exe() {
        Ok(launcher) => status::check(&config.home, &launcher).report,
        Err(_) => status::unavailable(),
    }
}

/// Work directories a crash left behind. No run is active when the server starts.
pub(crate) fn clear_work(state_dir: &std::path::Path) {
    let _ = std::fs::remove_dir_all(state_dir.join("ai-cli").join("work"));
}
