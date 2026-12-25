//! One listener per run, inside our process, on 127.0.0.1 with a random port and secret.
//! `/hook` decides every tool call and leaves a one-time ticket; `/mcp` runs only a call that has a
//! matching fresh ticket; a CONNECT proxy reaches the provider. The gate also owns the run's process group.
use super::{
    http::{self, Bounds, Head},
    proxy,
};
use crate::ai::{
    chat::{
        connector::{Cancel, Host},
        harness::MAX_TOOL_CALLS,
    },
    mcp,
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::BufReader,
    net::{Ipv4Addr, Shutdown, TcpListener, TcpStream},
    process::{Child, ExitStatus},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

const MAX_CONNECTIONS: usize = 16;
/// Resolver threads a gate may have running at once. A lookup that outlives its request keeps its slot.
pub(crate) const MAX_RESOLVERS: usize = 4;
/// One absolute deadline for each local request, from its first byte to its answer.
pub(crate) const REQUEST_DEADLINE: Duration = Duration::from_secs(10);
/// How long a closed gate waits for its handlers to return.
const DRAIN: Duration = Duration::from_secs(2);
/// How long a one-time ticket stays valid after the hook allowed the call.
const TICKET_TTL: Duration = Duration::from_secs(60);
/// The name the CLI gives a tool of our MCP server: `mcp__<server>__<tool>`.
pub(crate) const TOOL_PREFIX: &str = "mcp__formalys__";

struct Ticket {
    tool: String,
    arguments: Value,
    at: Instant,
}

/// The state one run shares with its listener.
pub(crate) struct Gate {
    secret: String,
    host: Arc<dyn Host>,
    cancel: Cancel,
    /// The tools of the conversation's mode. No other tool is listed, allowed or run.
    tools: Value,
    /// The run's process group leader while it is unreaped. Signals go to the group only through here.
    leader: Mutex<Option<i32>>,
    boundary: AtomicBool,
    /// The run reached its limit of model or tool calls.
    limit: AtomicBool,
    tool_calls: AtomicU32,
    /// The one closed flag: set when the run ends. Admission, dispatch and tool calls all check it.
    stopped: AtomicBool,
    next_id: AtomicU64,
    /// Open sockets by id: accepted connections and the upstream sockets of tunnels. Clones are kept so
    /// `close` can shut every one of them down, which also wakes a blocked read or write.
    sockets: Mutex<HashMap<u64, TcpStream>>,
    /// Accepted connections whose handler is running. Only these count against `MAX_CONNECTIONS`.
    handlers: AtomicUsize,
    resolvers: AtomicUsize,
    tickets: Mutex<Vec<Ticket>>,
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Gate {
    /// Starts the listener. Returns the gate and the port the CLI must use.
    pub(crate) fn start(
        host: Arc<dyn Host>,
        cancel: Cancel,
        tools: Value,
    ) -> std::io::Result<(Arc<Self>, u16)> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = listener.local_addr()?.port();
        listener.set_nonblocking(true)?;
        let gate = Arc::new(Self {
            secret: random_secret()?,
            host,
            cancel,
            tools,
            leader: Mutex::new(None),
            boundary: AtomicBool::new(false),
            limit: AtomicBool::new(false),
            tool_calls: AtomicU32::new(0),
            stopped: AtomicBool::new(false),
            next_id: AtomicU64::new(0),
            sockets: Mutex::new(HashMap::new()),
            handlers: AtomicUsize::new(0),
            resolvers: AtomicUsize::new(0),
            tickets: Mutex::new(Vec::new()),
        });
        let accepting = Arc::clone(&gate);
        thread::spawn(move || accept_loop(&listener, &accepting));
        Ok((gate, port))
    }

    pub(crate) fn secret(&self) -> &str {
        &self.secret
    }

    /// Records the run's process group leader right after it is started.
    pub(crate) fn set_group(&self, leader: i32) {
        *locked(&self.leader) = Some(leader);
    }

    pub(crate) fn boundary(&self) -> bool {
        self.boundary.load(Ordering::SeqCst)
    }

    /// A call or connection left the boundary: the run ends now. The gate closes at once, then the group goes.
    pub(crate) fn end_as_boundary(&self) {
        self.boundary.store(true, Ordering::SeqCst);
        self.close();
        self.kill_group();
    }

    pub(crate) fn limit(&self) -> bool {
        self.limit.load(Ordering::SeqCst)
    }

    /// The run used up its model or tool calls: it ends as a boundary violation does.
    pub(crate) fn end_at_limit(&self) {
        self.limit.store(true, Ordering::SeqCst);
        self.close();
        self.kill_group();
    }

    /// Kills the run's process group while its leader is unreaped, so the id cannot have been reused.
    pub(crate) fn kill_group(&self) {
        if let Some(leader) = *locked(&self.leader) {
            unsafe { libc::killpg(leader, libc::SIGKILL) };
        }
    }

    /// Ends the group and reaps the leader, under the same lock as `kill_group`. No signal follows the reap.
    pub(crate) fn finish(&self, child: &mut Child) -> Option<ExitStatus> {
        let mut leader = locked(&self.leader);
        if let Some(pid) = *leader {
            unsafe { libc::killpg(pid, libc::SIGKILL) };
        }
        let status = child.wait().ok();
        *leader = None;
        status
    }

    /// Closes the gate at once: no new connection, no dispatch, no tool call, and every open socket is
    /// shut down, so blocked reads and writes return. Does not wait; safe to call from a handler.
    pub(crate) fn close(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        self.host.close();
        for socket in locked(&self.sockets).values() {
            let _ = socket.shutdown(Shutdown::Both);
        }
    }

    /// Closes the gate, then waits a bounded time for the handlers and tunnels to return.
    pub(crate) fn stop(&self) {
        self.close();
        let until = Instant::now() + DRAIN;
        while !locked(&self.sockets).is_empty() && Instant::now() < until {
            thread::sleep(Duration::from_millis(20));
        }
    }

    /// A resolver slot, or None when `MAX_RESOLVERS` lookups are already running for this gate.
    pub(crate) fn acquire_resolver(self: &Arc<Self>) -> Option<ResolverSlot> {
        self.resolvers
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |running| {
                (running < MAX_RESOLVERS).then_some(running + 1)
            })
            .ok()
            .map(|_| ResolverSlot(Arc::clone(self)))
    }

    /// Tracks an upstream socket, so closing the gate shuts it down. None when the gate is already closed.
    pub(crate) fn track(&self, stream: &TcpStream) -> Option<u64> {
        let copy = stream.try_clone().ok()?;
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        locked(&self.sockets).insert(id, copy);
        if self.stopped() {
            self.untrack(id);
            return None;
        }
        Some(id)
    }

    pub(crate) fn untrack(&self, id: u64) {
        locked(&self.sockets).remove(&id);
    }

    /// True once the run ended or was cancelled.
    pub(crate) fn stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst) || self.cancel.cancelled()
    }

    fn authorized(&self, head: &Head) -> bool {
        let expected = format!("Bearer {}", self.secret);
        head.header("authorization")
            .is_some_and(|given| constant_eq(given, &expected))
    }

    fn register(&self, stream: &TcpStream) -> Option<u64> {
        let mut sockets = locked(&self.sockets);
        if self.stopped() || self.handlers.load(Ordering::SeqCst) >= MAX_CONNECTIONS {
            return None;
        }
        let copy = stream.try_clone().ok()?;
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        sockets.insert(id, copy);
        self.handlers.fetch_add(1, Ordering::SeqCst);
        Some(id)
    }

    fn unregister(&self, id: u64) {
        locked(&self.sockets).remove(&id);
        self.handlers.fetch_sub(1, Ordering::SeqCst);
    }

    /// Adds a ticket for one call the hook allowed.
    fn allow(&self, tool: String, arguments: Value) {
        let mut tickets = locked(&self.tickets);
        tickets.retain(|ticket| ticket.at.elapsed() < TICKET_TTL);
        tickets.push(Ticket {
            tool,
            arguments,
            at: Instant::now(),
        });
    }

    /// Spends the ticket of a call: it must match the tool and its arguments and be fresh. One use only.
    fn spend(&self, tool: &str, arguments: &Value) -> bool {
        let mut tickets = locked(&self.tickets);
        tickets.retain(|ticket| ticket.at.elapsed() < TICKET_TTL);
        match tickets
            .iter()
            .position(|ticket| ticket.tool == tool && ticket.arguments == *arguments)
        {
            Some(index) => {
                tickets.remove(index);
                true
            }
            None => false,
        }
    }

    fn dispatch(&self, request: mcp::Request) -> Option<Value> {
        let id = request.id?;
        if self.stopped() {
            return Some(mcp::error(id, -32000, "Run closed"));
        }
        Some(match request.method.as_str() {
            "initialize" => mcp::result(id, initialize(&request.params)),
            "ping" => mcp::result(id, json!({})),
            "tools/list" => mcp::result(id, json!({"tools": self.tools})),
            "tools/call" => self.call(id, &request.params),
            _ => mcp::error(id, -32601, "Method not found"),
        })
    }

    fn offers(&self, name: &str) -> bool {
        self.tools
            .as_array()
            .is_some_and(|tools| tools.iter().any(|tool| tool["name"] == name))
    }

    fn call(&self, id: Value, params: &Value) -> Value {
        let Some(tool) = params["name"].as_str().filter(|name| self.offers(name)) else {
            return mcp::error(id, -32602, "Unknown tool");
        };
        let arguments = params
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));
        // The second wall: a call the hook did not approve, or approved for other arguments, ends the run.
        if !self.spend(tool, &arguments) {
            self.end_as_boundary();
            return mcp::error(id, -32001, "Not approved");
        }
        if self.tool_calls.fetch_add(1, Ordering::SeqCst) >= MAX_TOOL_CALLS {
            self.end_at_limit();
            return mcp::error(id, -32000, "Run closed");
        }
        match self.host.tool(tool, arguments) {
            Ok((payload, is_error)) => mcp::tool_result(id, payload, is_error),
            Err(_) => mcp::error(id, -32603, "Tool failed"),
        }
    }
}

/// One running resolver of a gate. Dropping it frees the slot.
pub(crate) struct ResolverSlot(Arc<Gate>);

impl Drop for ResolverSlot {
    fn drop(&mut self) {
        self.0.resolvers.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Waits until the process with this id has exited, without reaping it, or until the limit passes.
pub(crate) fn leader_exited(pid: i32, until: Instant) -> bool {
    loop {
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let rc = unsafe {
            libc::waitid(
                libc::P_PID,
                pid as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOWAIT | libc::WNOHANG,
            )
        };
        if rc == 0 && unsafe { info.si_pid() } != 0 {
            return true;
        }
        if Instant::now() >= until {
            return false;
        }
        thread::sleep(Duration::from_millis(20));
    }
}

/// Ends a group that has no gate: kill, then reap. Used where a run has no listener.
pub(crate) fn finish_group(child: &mut Child) -> Option<ExitStatus> {
    if let Ok(pid) = i32::try_from(child.id()) {
        unsafe { libc::killpg(pid, libc::SIGKILL) };
    }
    child.wait().ok()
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
    let mut stream = stream;
    let Some(id) = gate.register(&stream) else {
        let _ = http::respond(&mut stream, 503, "text/plain", b"");
        return;
    };
    let serving = Arc::clone(gate);
    thread::spawn(move || {
        serve(&serving, stream);
        serving.unregister(id);
    });
}

fn serve(gate: &Arc<Gate>, stream: TcpStream) {
    let until = Instant::now() + REQUEST_DEADLINE;
    http::poll_reads(&stream);
    let _ = stream.set_write_timeout(Some(REQUEST_DEADLINE));
    let Ok(mut writer) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(stream);
    let stop = || gate.stopped();
    let bounds = Bounds { until, stop: &stop };
    let head = match http::read_head(&mut reader, &bounds) {
        Ok(head) => head,
        Err(code) => return refuse(&mut writer, code),
    };
    if head.method == "CONNECT" {
        return proxy::connect(gate, &head, reader, writer, until);
    }
    let routed = match (head.method.as_str(), head.target.as_str()) {
        ("POST", "/mcp") => mcp_route(gate, &head, &mut reader, &mut writer, &bounds),
        ("POST", "/hook") => hook_route(gate, &head, &mut reader, &mut writer, &bounds),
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
    reader: &mut impl std::io::BufRead,
    writer: &mut impl std::io::Write,
    bounds: &Bounds,
) -> Result<(), u16> {
    if !gate.authorized(head) {
        return Err(401);
    }
    let body = http::read_body(reader, head, bounds)?;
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
    // The last look before a result leaves: a check may have cancelled the run meanwhile.
    if gate.cancel.cancelled() {
        return Ok(());
    }
    http::respond_json(writer, 200, &reply).map_err(|_| 500)
}

/// Every tool call of the CLI comes here first. Only our own tools pass, and each pass leaves a ticket;
/// anything else ends the run.
fn hook_route(
    gate: &Gate,
    head: &Head,
    reader: &mut impl std::io::BufRead,
    writer: &mut impl std::io::Write,
    bounds: &Bounds,
) -> Result<(), u16> {
    if !gate.authorized(head) || gate.stopped() {
        return Err(401);
    }
    let body = http::read_body(reader, head, bounds)?;
    let value: Value = serde_json::from_slice(&body).map_err(|_| 400u16)?;
    let known = value["tool_name"]
        .as_str()
        .and_then(|name| name.strip_prefix(TOOL_PREFIX))
        .filter(|name| gate.offers(name));
    let decision = match known {
        Some(tool) => {
            let arguments = value
                .get("tool_input")
                .cloned()
                .unwrap_or_else(|| json!({}));
            gate.allow(tool.to_string(), arguments);
            decision("allow", "Formalys tool")
        }
        None => decision("deny", "Outside the boundary"),
    };
    let answered = http::respond_json(writer, 200, &decision).map_err(|_| 500);
    if known.is_none() {
        // Answer first: ending the run closes this socket.
        gate.end_as_boundary();
    }
    answered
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

/// Compares every byte, whatever the first difference is. Shared by both local routes and CONNECT.
pub(crate) fn constant_eq(left: &str, right: &str) -> bool {
    let (left, right) = (left.as_bytes(), right.as_bytes());
    let mut difference = left.len() ^ right.len();
    for index in 0..left.len().max(right.len()) {
        let a = left.get(index).copied().unwrap_or(0);
        let b = right.get(index).copied().unwrap_or(0);
        difference |= usize::from(a ^ b);
    }
    difference == 0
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
        assert!(!constant_eq("", "a"));
    }

    fn start(definitions: Value) -> (Arc<Gate>, u16) {
        Gate::start(
            Arc::new(Silent),
            Cancel::default(),
            definitions["tools"].clone(),
        )
        .unwrap()
    }

    #[test]
    fn a_gate_offers_only_the_tools_of_its_mode() {
        let (design, _) = start(mcp::tools());
        let (assistant, _) = start(crate::ai::data::tools::definitions());
        assert!(design.offers("list_artifacts"));
        assert!(!design.offers("search_records"));
        assert!(assistant.offers("search_records"));
        assert!(!assistant.offers("list_artifacts"));
        for gate in [design, assistant] {
            assert!(!gate.offers("delete_everything"));
            assert!(!gate.offers("Bash"));
            gate.stop();
        }
    }

    /// Loses the right while the tool runs.
    struct Revoked(Cancel);

    impl Host for Revoked {
        fn text(&self, _delta: &str) {}

        fn tool(&self, _name: &str, _arguments: Value) -> Result<(Value, bool), Failure> {
            self.0.cancel();
            Ok((json!({"secret": "payload"}), false))
        }
    }

    #[test]
    fn no_tool_result_is_written_to_a_cancelled_run() {
        let cancel = Cancel::default();
        let (gate, port) = Gate::start(
            Arc::new(Revoked(cancel.clone())),
            cancel,
            mcp::tools()["tools"].clone(),
        )
        .unwrap();
        gate.allow("list_artifacts".into(), json!({}));
        let body = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"list_artifacts","arguments":{}}}"#;
        let request = format!(
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            gate.secret(),
            body.len()
        );
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        let mut answer = String::new();
        let _ = stream.read_to_string(&mut answer);
        assert!(!answer.contains("payload"), "{answer}");
        gate.stop();
    }

    #[test]
    fn a_boundary_decision_closes_the_gate_at_once() {
        let (gate, _port) = start(mcp::tools());
        assert!(!gate.stopped());
        gate.end_as_boundary();
        assert!(
            gate.stopped(),
            "the gate must be closed before any grace or drain"
        );
        assert!(gate.boundary());
    }

    #[test]
    fn at_most_four_resolvers_run_per_gate() {
        let (gate, _port) = start(mcp::tools());
        let slots: Vec<_> = (0..MAX_RESOLVERS)
            .map(|_| gate.acquire_resolver().expect("a slot"))
            .collect();
        assert!(gate.acquire_resolver().is_none());
        drop(slots);
        assert!(gate.acquire_resolver().is_some());
        gate.stop();
    }

    #[test]
    fn a_ticket_is_spent_once_and_only_for_the_same_arguments() {
        let (gate, _port) = start(mcp::tools());
        gate.allow("list_artifacts".into(), json!({"app": "x"}));
        assert!(!gate.spend("list_artifacts", &json!({"app": "y"})));
        assert!(gate.spend("list_artifacts", &json!({"app": "x"})));
        assert!(!gate.spend("list_artifacts", &json!({"app": "x"})));
        gate.stop();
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
        let (gate, port) = start(mcp::tools());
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
        let (gate, port) = start(mcp::tools());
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
        let (gate, port) = start(mcp::tools());
        let answer = connect_request(port, "api.anthropic.com:443", None);
        assert!(answer.starts_with("HTTP/1.1 407"), "{answer}");
        assert!(!gate.boundary());
        gate.stop();
    }
}
