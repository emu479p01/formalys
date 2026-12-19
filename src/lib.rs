//! Synthetic, local DEV sandbox. Actors are simulated, never authenticated.
mod package;
mod store;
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
