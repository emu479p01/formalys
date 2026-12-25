//! Shared Formalys services and the legacy DEV simulator.
pub mod access;
pub(crate) mod ai;
pub mod auth;
pub mod data;
pub mod http;
pub mod js;
pub mod meta;
pub mod origin;
pub mod output;
mod own_program;
mod package;
pub mod schema;
pub mod server;
mod store;
pub mod system;
/// The hidden `ai-launch` subcommand: runs an AI command-line tool inside its walls.
pub use ai::chat::cli::launcher::run as run_ai_launcher;
/// The AI assistant's data policy, tools and record proposals.
pub use ai::data as ai_data;
pub use own_program::this_process_is_the_server;
pub use store::Store;

/// Validate both fields before displaying DEV context or opening a database.
pub fn validate_context(instance: &str, url: &str) -> Result<(), String> {
    package::ident(instance)?;
    package::validate_url(url)
}

/// The same lowercase identifier grammar applies to CLI and web principals.
pub fn validate_identifier(name: &str) -> Result<(), String> {
    package::ident(name)
}
