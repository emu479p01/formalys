//! One listener per run, inside our process, on 127.0.0.1 with a random port and secret.
//! `/mcp` serves the tools, `/hook` decides every tool call, and a CONNECT proxy reaches the provider.
use super::{
    http::{self, Head},
    proxy,
};
use crate::ai::{
    chat::connector::{Cancel, Host},
    mcp::{self, Tool},
};
use serde_json::{Value, json};
use std::{
    io::{BufReader, Read},
    net::{Ipv4Addr, TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicI32, AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};

const MAX_CONNECTIONS: usize = 16;
/// The name the CLI gives a tool of our MCP server: `mcp__<server>__<tool>`.
pub(crate) const TOOL_PREFIX: &str = "mcp__formalys__";

/// The state one run shares with its listener.
pub(crate) struct Gate {
    secret: String,
    host: Arc<dyn Host>,
    cancel: Cancel,
    group: AtomicI32,
    boundary: AtomicBool,
    stopped: AtomicBool,
    connections: AtomicUsize,
}

impl Gate {
    /// Starts the listener. Returns the gate and the port the CLI must use.
    pub(crate) fn start(host: Arc<dyn Host>, cancel: Cancel) -> std::io::Result<(Arc<Self>, u16)> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = listener.local_addr()?.port();
        listener.set_nonblocking(true)?;
        let gate = Arc::new(Self {
            secret: random_secret()?,
            host,
            cancel,
            group: AtomicI32::new(0),
            boundary: AtomicBool::new(false),
            stopped: AtomicBool::new(false),
            connections: AtomicUsize::new(0),
        });
        let accepting = Arc::clone(&gate);
        thread::spawn(move || accept_loop(&listener, &accepting));
        Ok((gate, port))
    }

    pub(crate) fn secret(&self) -> &str {
        &self.secret
    }

    /// The process group of the run, so a violation can stop the whole group.
    pub(crate) fn set_group(&self, group: i32) {
        self.group.store(group, Ordering::SeqCst);
    }

    pub(crate) fn boundary(&self) -> bool {
        self.boundary.load(Ordering::SeqCst)
    }

    /// A call or connection left the boundary: the run ends now, with the whole group.
    pub(crate) fn end_as_boundary(&self) {
        self.boundary.store(true, Ordering::SeqCst);
        self.kill_group();
    }

    pub(crate) fn kill_group(&self) {
        let group = self.group.load(Ordering::SeqCst);
        if group > 0 {
            unsafe { libc::killpg(group, libc::SIGKILL) };
        }
    }

    pub(crate) fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
    }

    /// True once the run ended or was cancelled. Tunnels and the accept loop look at this.
    pub(crate) fn stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst) || self.cancel.cancelled()
    }

    fn authorized(&self, head: &Head) -> bool {
        let expected = format!("Bearer {}", self.secret);
        head.header("authorization")
            .is_some_and(|given| constant_eq(given, &expected))
    }

    fn dispatch(&self, request: mcp::Request) -> Option<Value> {
        let id = request.id?;
        Some(match request.method.as_str() {
            "initialize" => mcp::result(id, initialize(&request.params)),
            "ping" => mcp::result(id, json!({})),
            "tools/list" => mcp::result(id, mcp::tools()),
            "tools/call" => self.call(id, &request.params),
            _ => mcp::error(id, -32601, "Method not found"),
        })
    }

    fn call(&self, id: Value, params: &Value) -> Value {
        let Some(tool) = params["name"].as_str().and_then(Tool::from_name) else {
            return mcp::error(id, -32602, "Unknown tool");
        };
        let arguments = params
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));
        match self.host.tool(tool.name(), arguments) {
            Ok((payload, is_error)) => mcp::tool_result(id, payload, is_error),
            Err(_) => mcp::error(id, -32603, "Tool failed"),
        }
    }
}

fn accept_loop(listener: &TcpListener, gate: &Arc<Gate>) {
    while !gate.stopped() {
        match listener.accept() {
            Ok((stream, _)) => admit(gate, stream),
            Err(_) => thread::sleep(Duration::from_millis(20)),
        }
    }
}

fn admit(gate: &Arc<Gate>, stream: TcpStream) {
    let _ = stream.set_nonblocking(false);
    if gate.connections.load(Ordering::SeqCst) >= MAX_CONNECTIONS {
        let mut stream = stream;
        let _ = http::respond(&mut stream, 503, "text/plain", b"");
        return;
    }
    gate.connections.fetch_add(1, Ordering::SeqCst);
    let serving = Arc::clone(gate);
    thread::spawn(move || {
        serve(&serving, stream);
        serving.connections.fetch_sub(1, Ordering::SeqCst);
    });
}

fn serve(gate: &Arc<Gate>, stream: TcpStream) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let Ok(mut writer) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(stream);
    let head = match http::read_head(&mut reader) {
        Ok(head) => head,
        Err(code) => return refuse(&mut writer, code),
    };
    if head.method == "CONNECT" {
        return proxy::connect(gate, &head, reader, writer);
    }
    let routed = match (head.method.as_str(), head.target.as_str()) {
        ("POST", "/mcp") => mcp_route(gate, &head, &mut reader, &mut writer),
        ("POST", "/hook") => hook_route(gate, &head, &mut reader, &mut writer),
        _ => Err(404),
    };
    if let Err(code) = routed {
        refuse(&mut writer, code);
    }
}

fn refuse(writer: &mut impl std::io::Write, code: u16) {
    let _ = http::respond(writer, code, "text/plain", b"");
}

fn mcp_route(
    gate: &Gate,
    head: &Head,
    reader: &mut impl Read,
    writer: &mut impl std::io::Write,
) -> Result<(), u16> {
    if !gate.authorized(head) {
        return Err(401);
    }
    let body = http::read_body(reader, head)?;
    let reply = match serde_json::from_slice::<Value>(&body) {
        Err(_) => mcp::error(Value::Null, -32700, "Parse error"),
        Ok(value) => match mcp::Request::parse(value) {
            Err(reply) => reply,
            Ok(request) => match gate.dispatch(request) {
                Some(reply) => reply,
                None => return http::respond(writer, 202, "text/plain", b"").map_err(|_| 500),
            },
        },
    };
    http::respond_json(writer, 200, &reply).map_err(|_| 500)
}

/// Every tool call of the CLI comes here first. Only our own tools pass; anything else ends the run.
fn hook_route(
    gate: &Gate,
    head: &Head,
    reader: &mut impl Read,
    writer: &mut impl std::io::Write,
) -> Result<(), u16> {
    if !gate.authorized(head) {
        return Err(401);
    }
    let body = http::read_body(reader, head)?;
    let value: Value = serde_json::from_slice(&body).map_err(|_| 400u16)?;
    let known = value["tool_name"]
        .as_str()
        .and_then(|name| name.strip_prefix(TOOL_PREFIX))
        .and_then(Tool::from_name)
        .is_some();
    let decision = if known {
        decision("allow", "Formalys tool")
    } else {
        gate.end_as_boundary();
        decision("deny", "Outside the boundary")
    };
    http::respond_json(writer, 200, &decision).map_err(|_| 500)
}

fn decision(verdict: &str, reason: &str) -> Value {
    json!({"hookSpecificOutput": {
        "hookEventName": "PreToolUse",
        "permissionDecision": verdict,
        "permissionDecisionReason": reason,
    }})
}

fn initialize(params: &Value) -> Value {
    let requested = params["protocolVersion"].as_str().unwrap_or_default();
    let version = mcp::PROTOCOLS
        .into_iter()
        .find(|known| *known == requested)
        .unwrap_or(mcp::PROTOCOLS[0]);
    json!({
        "protocolVersion": version,
        "capabilities": {"tools": {}},
        "serverInfo": {"name": "formalys", "version": env!("CARGO_PKG_VERSION")},
    })
}

fn random_secret() -> std::io::Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| std::io::Error::other("random_unavailable"))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn constant_eq(left: &str, right: &str) -> bool {
    left.len() == right.len()
        && left
            .bytes()
            .zip(right.bytes())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::chat::connector::Failure;
    use base64::{Engine, engine::general_purpose::STANDARD};
    use std::io::{Read, Write};
    use std::net::Ipv4Addr;

    #[test]
    fn secrets_are_random_hex() {
        let first = random_secret().unwrap();
        assert_eq!(first.len(), 64);
        assert!(first.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_ne!(first, random_secret().unwrap());
    }

    #[test]
    fn constant_time_compare_matches_equality() {
        assert!(constant_eq("abc", "abc"));
        assert!(!constant_eq("abc", "abd"));
        assert!(!constant_eq("abc", "ab"));
    }

    #[test]
    fn only_our_tools_pass_the_hook() {
        let known = |name: &str| {
            name.strip_prefix(TOOL_PREFIX)
                .and_then(Tool::from_name)
                .is_some()
        };
        assert!(known("mcp__formalys__list_artifacts"));
        assert!(!known("mcp__formalys__delete_everything"));
        assert!(!known("Bash"));
        assert!(!known("mcp__other__list_artifacts"));
    }

    /// Records nothing: these tests only look at the boundary.
    struct Silent;

    impl Host for Silent {
        fn text(&self, _delta: &str) {}

        fn tool(&self, _name: &str, _arguments: Value) -> Result<(Value, bool), Failure> {
            Err(Failure::Other)
        }
    }

    fn connect_request(port: u16, target: &str, auth: Option<&str>) -> String {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        let header = auth.map_or(String::new(), |value| {
            format!("Proxy-Authorization: {value}\r\n")
        });
        stream
            .write_all(
                format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n{header}\r\n").as_bytes(),
            )
            .unwrap();
        let mut answer = String::new();
        let _ = stream.read_to_string(&mut answer);
        answer
    }

    #[test]
    fn a_connect_to_another_host_ends_the_run() {
        let (gate, port) = Gate::start(Arc::new(Silent), Cancel::default()).unwrap();
        let auth = format!(
            "Basic {}",
            STANDARD.encode(format!("formalys:{}", gate.secret()))
        );
        let answer = connect_request(port, "evil.example:443", Some(&auth));
        assert!(answer.starts_with("HTTP/1.1 403"), "{answer}");
        assert!(gate.boundary());
        gate.stop();
    }

    #[test]
    fn a_connect_to_another_port_ends_the_run() {
        let (gate, port) = Gate::start(Arc::new(Silent), Cancel::default()).unwrap();
        let auth = format!(
            "Basic {}",
            STANDARD.encode(format!("formalys:{}", gate.secret()))
        );
        let answer = connect_request(port, "api.anthropic.com:80", Some(&auth));
        assert!(answer.starts_with("HTTP/1.1 403"), "{answer}");
        assert!(gate.boundary());
        gate.stop();
    }

    #[test]
    fn a_connect_without_the_secret_is_refused_quietly() {
        let (gate, port) = Gate::start(Arc::new(Silent), Cancel::default()).unwrap();
        let answer = connect_request(port, "api.anthropic.com:443", None);
        assert!(answer.starts_with("HTTP/1.1 407"), "{answer}");
        assert!(!gate.boundary());
        gate.stop();
    }
}
