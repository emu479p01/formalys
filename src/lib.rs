//! Shared Formalys services and the legacy DEV simulator.
pub mod access;
pub mod auth;
pub mod data;
pub mod http;
pub mod js;
pub mod meta;
#[path = "web/origin.rs"]
pub mod origin;
pub mod output;
mod package;
pub mod schema;
pub mod server;
mod store;
pub mod system;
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
