//! What the harness and a connector agree on. A connector holds no permission rule.
//! Connectors are synchronous and run on a blocking thread.
use serde_json::Value;
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

/// Set by stop, sign-out, a lost right, a limit or server shutdown.
#[derive(Clone, Default)]
pub(crate) struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub(crate) fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub(crate) fn cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// One entry of the conversation, oldest first.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Message {
    User(String),
    Assistant {
        text: String,
        calls: Vec<ToolCall>,
        /// Provider data that must be returned unchanged on the next call of
        /// the same run, such as signed reasoning blocks. Never stored.
        opaque: Option<Value>,
    },
    ToolResult {
        call_id: String,
        content: String,
        is_error: bool,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Value,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
}

/// What a provider reported about one call, component by component, and how much it wrote.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Seen {
    pub input: Option<u64>,
    /// The final count only; an explicit zero is a count.
    pub output: Option<u64>,
    /// Bytes of generated text and tool arguments, finished or not.
    pub written: usize,
}

pub(crate) struct Turn {
    pub system: String,
    pub messages: Vec<Message>,
    /// The `tools` array of `mcp::tools()`: name, description, inputSchema.
    pub tools: Value,
    pub model: String,
    pub max_output_tokens: u32,
    pub deadline: Instant,
}

/// The complete answer of one model call.
#[derive(Debug, PartialEq)]
pub(crate) struct Reply {
    pub text: String,
    pub calls: Vec<ToolCall>,
    pub usage: Usage,
    pub opaque: Option<Value>,
}

/// Codes only. The provider's own text never leaves the connector.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Failure {
    Cancelled,
    TimedOut,
    Auth,
    RateLimited,
    Unavailable,
    /// The model declined to answer.
    Refused,
    /// The CLI tried something outside its boundary and was killed.
    Boundary,
    /// The CLI reached the limit of model or tool calls and was killed.
    Limit,
    Other,
}

/// An API provider: one model call. The harness runs the tool loop.
pub(crate) trait Model: Send {
    fn call(
        &self,
        turn: &Turn,
        cancel: &Cancel,
        on_text: &mut dyn FnMut(&str),
        // What the provider has reported so far, filled in also when the call fails.
        seen: &mut Seen,
    ) -> Result<Reply, Failure>;
}

/// What a CLI, which runs its own tool loop, may ask of the harness.
pub(crate) trait Host: Send + Sync {
    fn text(&self, delta: &str);
    /// Checks rights and limits, runs the tool, records it. `Ok((payload, is_error))`.
    fn tool(&self, name: &str, arguments: Value) -> Result<(Value, bool), Failure>;
    /// Called once when the run's listener closes. From then on no tool call may run.
    fn close(&self) {}
    /// The tokens of the run so far. Kept for a run that ends without a result.
    fn spent(&self, _usage: Usage) {}
}

/// An AI command-line tool on the server.
pub(crate) trait Agent: Send {
    fn run(&self, turn: &Turn, cancel: &Cancel, host: Arc<dyn Host>) -> Result<Usage, Failure>;
}

pub(crate) enum Connector {
    Model(Box<dyn Model>),
    Agent(Box<dyn Agent>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ApiKind {
    Anthropic,
    OpenAi,
    /// Chat Completions at an address the Master Admin entered.
    OpenAiCompatible,
}

pub(crate) struct ApiConfig {
    pub kind: ApiKind,
    /// Checked by the caller. `None` means the provider's own address.
    pub base_url: Option<String>,
    pub secret: Option<String>,
}

pub(crate) struct CliConfig {
    /// `<state_dir>/ai-cli`, private to this instance.
    pub home: PathBuf,
}
