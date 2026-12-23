//! Connectors that call a provider with an API key.
use super::connector::{ApiConfig, Failure, Model};

pub(crate) fn model(_config: ApiConfig) -> Result<Box<dyn Model>, Failure> {
    Err(Failure::Unavailable)
}
