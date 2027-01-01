//! Length-prefixed JSON frames between the parent and the worker.

use std::collections::HashSet;
use std::io::{Read, Write};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Limits {
    /// QuickJS heap limit.
    pub memory_bytes: usize,
    /// QuickJS stack limit. Keep well below the process main-thread stack.
    pub stack_bytes: usize,
    /// CPU time of the worker for one request, excluding time spent in the parent.
    pub cpu_ms: u64,
    /// CPU time to load the program, before the first request.
    pub load_cpu_ms: u64,
    /// Elapsed time to load the program, enforced by the parent.
    pub load_wall_ms: u64,
    /// Total elapsed time for one request, enforced by the parent.
    pub wall_ms: u64,
    /// Largest single frame in either direction.
    pub frame_bytes: usize,
    /// Data and service calls allowed in one request.
    pub host_calls: u32,
    /// Script -> data -> script nesting allowed in one request. The parent
    /// recurses once per level, so it is capped at [`Limits::MAX_DEPTH`].
    pub depth: u32,
}

impl Limits {
    pub const MAX_DEPTH: u32 = 64;
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            memory_bytes: 64 << 20,
            stack_bytes: 4 << 20,
            cpu_ms: 2_000,
            load_cpu_ms: 2_000,
            load_wall_ms: 30_000,
            wall_ms: 30_000,
            frame_bytes: 8 << 20,
            host_calls: 10_000,
            depth: 32,
        }
    }
}

/// What the loaded scripts registered for. A write nothing here names runs no
/// handler, so it needs no worker.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Listens {
    /// The keys of `events.on`, as `table.event`.
    events: HashSet<String>,
    /// The tables of `hooks.register`.
    hooks: HashSet<String>,
}

impl Listens {
    /// Whether a dispatch for `table` runs a handler: the event of that name, or
    /// without one its `initValue` and `validate` hooks.
    pub fn handles(&self, table: &str, event: Option<&str>) -> bool {
        match event {
            Some(event) => self.events.contains(&format!("{table}.{event}")),
            None => self.hooks.contains(table),
        }
    }
}

/// An error as seen by scripts. `name` selects the JavaScript class.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ScriptError {
    pub name: String,
    pub message: String,
    /// Identifies the original thrown object so the worker can rethrow it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token: Option<u64>,
}

impl ScriptError {
    pub fn new(name: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            message: message.into(),
            token: None,
        }
    }
}

impl std::fmt::Display for ScriptError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.name, self.message)
    }
}

impl std::error::Error for ScriptError {}

pub(crate) fn write_frame(out: &mut impl Write, body: &[u8]) -> std::io::Result<()> {
    let length = u32::try_from(body.len())
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidData, "frame too large"))?;
    out.write_all(&length.to_le_bytes())?;
    out.write_all(body)?;
    out.flush()
}

pub(crate) fn read_frame(input: &mut impl Read, limit: usize) -> std::io::Result<Vec<u8>> {
    let mut length = [0; 4];
    input.read_exact(&mut length)?;
    let length = u32::from_le_bytes(length) as usize;
    if length > limit {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "frame exceeds limit",
        ));
    }
    let mut body = vec![0; length];
    input.read_exact(&mut body)?;
    Ok(body)
}
