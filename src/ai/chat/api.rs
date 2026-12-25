//! Connectors that call a provider with an API key. Each provider speaks its own
//! streamed format; the harness sees only `Turn` and `Reply`.
mod anthropic;
mod completions;
mod responses;
mod sse;
#[cfg(test)]
mod tests;
mod transport;

use super::connector::{ApiConfig, ApiKind, Cancel, Failure, Model, Reply, Turn, Usage};
use serde_json::{Value, json};
use std::time::Instant;

const ANTHROPIC_URL: &str = "https://api.anthropic.com";
const OPENAI_URL: &str = "https://api.openai.com";

pub(crate) fn model(config: ApiConfig) -> Result<Box<dyn Model>, Failure> {
    let base = match (config.kind, config.base_url) {
        (ApiKind::Anthropic, None) => ANTHROPIC_URL.to_owned(),
        (ApiKind::OpenAi, None) => OPENAI_URL.to_owned(),
        // The base address of an OpenAI-compatible server already ends in its version path.
        (ApiKind::OpenAiCompatible, None) => return Err(Failure::Other),
        (_, Some(url)) => url.trim_end_matches('/').to_owned(),
    };
    Ok(Box::new(Api {
        kind: config.kind,
        base,
        secret: config.secret,
    }))
}

/// The request one provider call sends.
pub(super) struct Request {
    pub url: String,
    pub headers: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
}

pub(super) enum Flow {
    Continue,
    Done,
}

/// The wire format of one provider. It only reads and writes; rights and limits sit elsewhere.
pub(super) trait Dialect: Send {
    fn path(&self) -> &'static str;
    fn headers(&self, secret: Option<&str>) -> Result<Vec<(&'static str, String)>, Failure>;
    fn body(&self, turn: &Turn) -> Value;
    fn event(&mut self, data: &Value, on_text: &mut dyn FnMut(&str)) -> Result<Flow, Failure>;
    /// Called once the stream has ended. `sent` is the request size in bytes.
    fn finish(&mut self, sent: usize) -> Result<Reply, Failure>;
    /// The tokens the stream has reported so far; zero for what it has not.
    fn usage(&self) -> Usage;
}

/// Holds the key. It has no Debug, so a key can never be printed through it.
struct Api {
    kind: ApiKind,
    base: String,
    secret: Option<String>,
}

impl Model for Api {
    fn call(
        &self,
        turn: &Turn,
        cancel: &Cancel,
        on_text: &mut dyn FnMut(&str),
        seen: &mut Usage,
    ) -> Result<Reply, Failure> {
        if cancel.cancelled() {
            return Err(Failure::Cancelled);
        }
        if Instant::now() >= turn.deadline {
            return Err(Failure::TimedOut);
        }
        let mut dialect = self.dialect();
        if self.secret.is_none() && self.kind != ApiKind::OpenAiCompatible {
            return Err(Failure::Auth);
        }
        let request = Request {
            url: format!("{}{}", self.base, dialect.path()),
            headers: dialect.headers(self.secret.as_deref())?,
            body: serde_json::to_vec(&dialect.body(turn)).map_err(|_| Failure::Other)?,
        };
        let result =
            transport::exchange(request, turn.deadline, cancel, dialect.as_mut(), on_text);
        *seen = dialect.usage();
        result
    }
}

impl Api {
    fn dialect(&self) -> Box<dyn Dialect> {
        match self.kind {
            ApiKind::Anthropic => Box::new(anthropic::Messages::default()),
            ApiKind::OpenAi => Box::new(responses::Responses::default()),
            ApiKind::OpenAiCompatible => Box::new(completions::Completions::default()),
        }
    }
}

/// A provider's error code or type, as far as it matters for the failure.
pub(super) fn code_failure(code: &str) -> Failure {
    match code {
        "authentication_error" | "permission_error" | "invalid_api_key" => Failure::Auth,
        "rate_limit_error" | "rate_limit_exceeded" => Failure::RateLimited,
        "overloaded_error" | "api_error" | "server_error" => Failure::Unavailable,
        _ => Failure::Other,
    }
}

/// The arguments of a finished tool call. Invalid JSON becomes `{}`, so the normal tool error follows.
pub(super) fn parse_arguments(text: &str) -> Option<Value> {
    if text.trim().is_empty() {
        return Some(json!({}));
    }
    serde_json::from_str(text).ok()
}
