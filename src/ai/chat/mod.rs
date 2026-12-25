//! Chat in the Designer. A connector reaches an AI; the harness decides what it may see and do.
pub(crate) mod api;
pub(crate) mod cli;
pub(crate) mod connector;
#[cfg(feature = "js-test-seam")]
pub(crate) mod fake;
pub(crate) mod harness;
pub(crate) mod policy;
pub(crate) mod runs;
pub(crate) mod store;

use connector::{ApiConfig, ApiKind, CliConfig, Connector, Failure};
use std::path::Path;

/// The one place that picks the connector for a connection. The test fake is only in
/// builds with `js-test-seam`, and only when the test asks for it.
pub(crate) fn connector_for(
    state_dir: &Path,
    row: &store::ConnectionRow,
    secret: Option<String>,
) -> Result<Connector, Failure> {
    if let Some(fake) = fake_for(row) {
        return Ok(fake);
    }
    let base_url = row.base_url.clone();
    match row.provider.as_str() {
        "anthropic" => api::model(ApiConfig {
            kind: ApiKind::Anthropic,
            base_url,
            secret,
        })
        .map(Connector::Model),
        "openai" => api::model(ApiConfig {
            kind: ApiKind::OpenAi,
            base_url,
            secret,
        })
        .map(Connector::Model),
        "openai_compatible" => api::model(ApiConfig {
            kind: ApiKind::OpenAiCompatible,
            base_url,
            secret,
        })
        .map(Connector::Model),
        "claude_cli" => cli::claude(CliConfig {
            home: state_dir.join("ai-cli"),
        })
        .map(Connector::Agent),
        _ => Err(Failure::Unavailable),
    }
}

#[cfg(feature = "js-test-seam")]
fn fake_for(row: &store::ConnectionRow) -> Option<Connector> {
    fake::enabled(row.base_url.as_deref()).then(|| {
        if row.base_url.as_deref() == Some(fake::AGENT_URL) {
            Connector::Agent(Box::new(fake::FakeCli))
        } else {
            Connector::Model(Box::new(fake::Fake))
        }
    })
}

#[cfg(not(feature = "js-test-seam"))]
fn fake_for(_row: &store::ConnectionRow) -> Option<Connector> {
    None
}
