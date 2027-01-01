//! Isolated JavaScript worker for Formalys scripts and functions (plan D7).
//!
//! The parent ([`Worker`]) owns data, transactions and policy. The child
//! ([`worker_main`]) runs QuickJS inside a sandbox and can only ask the parent.

mod client;
mod program;
mod protocol;
pub mod sandbox;
mod source_check;
mod web_url;
mod worker;

pub use client::{Dispatch, Host, Invocation, LOAD_BYTES, LoadError, Worker, WorkerCommand};
pub use program::{Function, Mode, Prepared, Program, Script, compare_names};
pub use protocol::{Limits, Listens, ScriptError};
pub use worker::worker_main;
