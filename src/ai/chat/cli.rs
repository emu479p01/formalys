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
use crate::own_program;
use serde_json::Value;
use std::path::PathBuf;

/// The instance's CLI home with its state root canonicalized once. Every later check starts from this
/// real absolute path; a relative state directory therefore works, and no symlink is in the root.
fn home_of(config: &CliConfig) -> Option<PathBuf> {
    let parent = std::fs::canonicalize(config.home.parent()?).ok()?;
    Some(parent.join(config.home.file_name()?))
}

/// Fails when any part of the boundary is missing. Reads the last readiness only: the routes run
/// `warm` before their transaction, and the launcher checks the walls again at every start.
pub(crate) fn claude(config: CliConfig) -> Result<Box<dyn Agent>, Failure> {
    let launcher = own_program::path().ok_or(Failure::Unavailable)?;
    let home = home_of(&config).ok_or(Failure::Unavailable)?;
    let readiness = status::last(&home).ok_or(Failure::Unavailable)?;
    match readiness.binary {
        Some(binary) if readiness.ready => Ok(Box::new(agent::Claude {
            home,
            binary,
            launcher,
        })),
        _ => Err(Failure::Unavailable),
    }
}

/// Runs the readiness check now, outside the database and the cache lock. Routes call it (on a blocking
/// thread) before they open a transaction.
pub(crate) fn warm(config: &CliConfig) -> Value {
    match (own_program::path(), home_of(config)) {
        (Some(launcher), Some(home)) => status::check(&home, &launcher).report,
        _ => status::unavailable(),
    }
}

/// The body of `GET /api/ai/cli-status`: the last readiness, without running a check.
pub(crate) fn status(config: &CliConfig) -> Value {
    home_of(config)
        .and_then(|home| status::last(&home))
        .map_or_else(status::unavailable, |readiness| readiness.report)
}

/// Whether the CLI says it is signed in. Unknown unless it passed its checks, so nothing runs
/// without the walls. Blocks while it asks: call on a blocking thread, outside a transaction.
pub(crate) fn signed_in(config: &CliConfig, again: bool) -> Option<bool> {
    let home = home_of(config)?;
    let readiness = status::last(&home).filter(|readiness| readiness.ready)?;
    status::signed_in(&home, &own_program::path()?, &readiness.binary?, again)
}

/// Work directories a crash left behind. No run is active when the server starts.
pub(crate) fn clear_work(state_dir: &std::path::Path) {
    let _ = std::fs::remove_dir_all(state_dir.join("ai-cli").join("work"));
}
