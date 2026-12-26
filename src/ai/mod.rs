//! Scoped service credentials and proposals for metadata design.
pub(crate) mod tokens;

pub(crate) mod bearer;
#[allow(dead_code)] // Removed when the harness uses every part.
pub(crate) mod chat;
pub mod data;
pub(crate) mod mcp;
pub(crate) mod proposals;
pub(crate) mod results;
pub(crate) mod schemas;
