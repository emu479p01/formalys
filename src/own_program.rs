//! How the server starts itself again: as the script worker and as the AI
//! command-line launcher.
//!
//! The server must not look for itself by path or name. The Home and Compose
//! runner starts it from a sealed memfd, which has no file at all, and a file
//! on disk may have been replaced since the server started. `/proc/self/exe`
//! is the running image itself. It is resolved by the process that calls
//! `exec`, the child right after `fork`, which still has the parent's image, so
//! the child runs exactly the bytes the server runs from.
use std::{
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
};

static IS_SERVER: AtomicBool = AtomicBool::new(false);

/// Called first by the `formalys-web` binary: this process is the server.
pub fn this_process_is_the_server() {
    IS_SERVER.store(true, Ordering::Relaxed);
}

/// The program to start for a server subcommand. `None` when this process is
/// not the server: only the `formalys-web` binary knows those subcommands.
pub(crate) fn path() -> Option<PathBuf> {
    IS_SERVER
        .load(Ordering::Relaxed)
        .then(|| "/proc/self/exe".into())
}
