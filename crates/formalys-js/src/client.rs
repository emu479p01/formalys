//! Parent side: starts a worker and serves its requests through a [`Host`].

use std::collections::HashSet;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel, sync_channel};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::value::RawValue;
use serde_json::{Value, json};

use crate::protocol::{read_frame, write_frame};
use crate::{Limits, Listens, Mode, Prepared, Program, ScriptError};

/// How to start the worker: normally the current binary with a hidden argument.
#[derive(Clone, Debug)]
pub struct WorkerCommand {
    pub program: PathBuf,
    pub args: Vec<String>,
    /// The only environment variable passed on.
    pub time_zone: Option<String>,
}

/// Data and services of one request, already bound to the caller's session and
/// policy. The worker never supplies an identity.
pub trait Host {
    fn begin(&mut self) -> Result<(), ScriptError>;
    fn commit(&mut self) -> Result<(), ScriptError>;
    fn rollback(&mut self) -> Result<(), ScriptError>;
    /// `insert`, `update`, `delete`, `query`, `count`, `existsBeyond`, `http`
    /// or `email`. `worker` lets the data pipeline run hooks and events.
    fn call(&mut self, worker: &mut Worker, op: &str, params: Value) -> Result<Value, ScriptError>;
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct LoadError {
    pub kind: String,
    pub name: String,
    pub error: String,
}

/// Run a hook or event for a record written outside a script.
#[derive(Debug)]
pub struct Dispatch<'a> {
    /// `init`, `validateWrite`, `validateDelete` or `event`.
    pub kind: &'a str,
    pub event: Option<&'a str>,
    pub table: &'a str,
    /// Ties a nested dispatch to the script's record object.
    pub handle: Option<u64>,
    pub values: &'a Value,
}

/// Result of a function call.
#[derive(Debug)]
pub struct Invocation {
    /// JSON text; `None` for `undefined` or `null`.
    pub value: Option<String>,
    pub logs: Vec<String>,
}

#[derive(Deserialize)]
struct Action {
    name: String,
    mode: Mode,
}

#[derive(Deserialize)]
struct Frame {
    t: String,
    #[serde(default)]
    ok: bool,
    #[serde(default)]
    value: Option<Box<RawValue>>,
    #[serde(default)]
    error: Option<ScriptError>,
    #[serde(default)]
    op: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    params: Value,
    #[serde(default)]
    errors: Vec<LoadError>,
    #[serde(default)]
    actions: Vec<Action>,
    #[serde(default)]
    listens: Option<Listens>,
    #[serde(default)]
    logs: Vec<String>,
}

struct Running {
    deadline: Instant,
    host_calls: u32,
    depth: u32,
    mode: Mode,
    /// Transactions opened by the script, and the level it may not close below.
    open: u32,
    floor: u32,
}

pub struct Worker {
    child: Child,
    to_worker: Option<Sender<Outgoing>>,
    program: Arc<Prepared>,
    from_worker: Receiver<std::io::Result<Vec<u8>>>,
    limits: Limits,
    user: String,
    running: Option<Running>,
    /// Actions that run without a surrounding transaction.
    asynchronous: HashSet<String>,
    actions: Vec<String>,
    listens: Option<Listens>,
    dead: bool,
    /// Rows written during this request, keyed by table, id and row version:
    /// a fingerprint of the row before and after that write.
    pub writes: Journal,
}

type Row = (String, i64, i64);

/// The writes of one request. A rolled back level takes its entries with it.
#[derive(Default)]
pub struct Journal {
    entries: std::collections::HashMap<Row, (u64, u64)>,
    undo: Vec<(Row, Option<(u64, u64)>)>,
    /// Where each open script transaction began.
    levels: Vec<usize>,
}

impl Journal {
    pub fn insert(&mut self, row: Row, fingerprints: (u64, u64)) {
        let before = self.entries.insert(row.clone(), fingerprints);
        self.undo.push((row, before));
    }

    pub fn get(&self, row: &Row) -> Option<&(u64, u64)> {
        self.entries.get(row)
    }

    fn rewind(&mut self, to: usize) {
        while self.undo.len() > to {
            match self.undo.pop() {
                Some((row, Some(before))) => self.entries.insert(row, before),
                Some((row, None)) => self.entries.remove(&row),
                None => None,
            };
        }
    }
}

/// Largest script program the worker accepts: the code limit of an instance as
/// JSON text, with room for escapes and table definitions.
pub const LOAD_BYTES: usize = 256 << 20;

enum Outgoing {
    Frame(String),
    Program(Arc<Prepared>),
}

fn fatal(name: &str, message: impl Into<String>) -> ScriptError {
    ScriptError::new(name, message)
}

impl Worker {
    /// Starts a worker for one metadata revision. Load errors name the failing
    /// artifacts; the caller decides whether the revision may activate.
    pub fn spawn(
        command: &WorkerCommand,
        program: &Program,
        limits: Limits,
    ) -> Result<(Self, Vec<LoadError>), ScriptError> {
        Self::start_prepared(command, Arc::new(Prepared::to_check(program)), limits)
    }

    /// [`Self::spawn`] for a program that is already written out.
    pub fn start_prepared(
        command: &WorkerCommand,
        program: Arc<Prepared>,
        mut limits: Limits,
    ) -> Result<(Self, Vec<LoadError>), ScriptError> {
        limits.depth = limits.depth.min(Limits::MAX_DEPTH);
        let mut process = Command::new(&command.program);
        process
            .args(&command.args)
            .env_clear()
            .current_dir("/")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if let Some(zone) = &command.time_zone {
            process.env("TZ", zone);
        }
        let mut child = process
            .spawn()
            .map_err(|e| fatal("WorkerError", format!("start worker: {e}")))?;

        // Threads so that neither direction can block past the deadline.
        let mut stdin = child.stdin.take().expect("piped");
        let mut stdout = child.stdout.take().expect("piped");
        let (to_worker, outgoing) = channel::<Outgoing>();
        std::thread::spawn(move || {
            for frame in outgoing {
                let body = match &frame {
                    Outgoing::Frame(text) => text.as_bytes(),
                    Outgoing::Program(program) => program.wire.as_bytes(),
                };
                if write_frame(&mut stdin, body).is_err() || stdin.flush().is_err() {
                    break;
                }
            }
        });
        let (incoming, from_worker) = sync_channel(1);
        let frame_bytes = limits.frame_bytes;
        std::thread::spawn(move || {
            loop {
                let frame = read_frame(&mut stdout, frame_bytes);
                let failed = frame.is_err();
                if incoming.send(frame).is_err() || failed {
                    break;
                }
            }
        });

        let mut worker = Self {
            child,
            to_worker: Some(to_worker),
            program: program.clone(),
            from_worker,
            limits,
            user: String::new(),
            running: None,
            asynchronous: HashSet::new(),
            actions: Vec::new(),
            listens: None,
            dead: false,
            writes: Default::default(),
        };
        // The program comes from the metadata store, not from a request, so it
        // has its own, larger bound.
        if program.wire.len() > LOAD_BYTES {
            return Err(worker.kill(fatal("RangeError", "scripts exceed the load limit")));
        }
        worker.deliver(Outgoing::Frame(json!(limits).to_string()))?;
        worker.deliver(Outgoing::Program(program))?;
        worker.start(Mode::Transactional);
        if let Some(running) = worker.running.as_mut() {
            running.deadline = Instant::now() + Duration::from_millis(limits.load_wall_ms);
        }
        let loaded = worker.receive();
        worker.running = None;
        let loaded = loaded?;
        if loaded.t != "loaded" {
            return Err(worker.kill(fatal("ProtocolError", "worker did not load")));
        }
        worker.listens = loaded.listens;
        for action in loaded.actions {
            // Without a transaction only if the metadata says async and the
            // worker registered that very function.
            let declared = worker.program.modes.get(&action.name) == Some(&Mode::Async);
            if declared && action.mode == Mode::Async {
                worker.asynchronous.insert(action.name.clone());
            }
            worker.actions.push(action.name);
        }
        Ok((worker, loaded.errors))
    }

    /// False after a limit violation or crash; start a new worker.
    pub fn is_alive(&self) -> bool {
        !self.dead
    }

    /// Whether the process of a worker that waited for its request is gone.
    pub fn has_exited(&mut self) -> bool {
        self.dead || !matches!(self.child.try_wait(), Ok(None))
    }

    pub fn remaining_time(&self) -> Duration {
        self.running.as_ref().map_or(Duration::ZERO, |request| {
            request.deadline.saturating_duration_since(Instant::now())
        })
    }

    /// The elapsed time of the next request, for a worker loaded ahead of it.
    pub fn set_wall_ms(&mut self, wall_ms: u64) {
        self.limits.wall_ms = wall_ms;
    }

    pub fn actions(&self) -> &[String] {
        &self.actions
    }

    /// What the scripts listen to. `None` if loading does not tell.
    pub fn listens(&self) -> Option<&Listens> {
        self.listens.as_ref()
    }

    pub fn id(&self) -> u32 {
        self.child.id()
    }

    /// Calls a function or script action. A transactional one runs in one
    /// transaction that rolls back on any failure, including a dead worker.
    pub fn invoke(
        &mut self,
        host: &mut dyn Host,
        user: &str,
        name: &str,
        args: &str,
    ) -> Result<Invocation, ScriptError> {
        let args: &RawValue =
            serde_json::from_str(args).map_err(|e| fatal("ValidationError", e.to_string()))?;
        let mode = if self.asynchronous.contains(name) {
            Mode::Async
        } else {
            Mode::Transactional
        };
        // Built as text so the caller's key order reaches the script.
        let frame = format!(
            r#"{{"t":"invoke","user":{},"name":{},"args":{}}}"#,
            json!(user),
            json!(name),
            args.get()
        );
        self.top(host, user, mode, mode == Mode::Transactional, frame)
            .map(|done| Invocation {
                value: done
                    .value
                    .map(|v| v.get().to_owned())
                    .filter(|v| v != "null"),
                logs: done.logs,
            })
    }

    /// Runs hooks or events and returns the record values after them. Inside a
    /// host call this joins the running request; otherwise it is its own
    /// request, and the caller owns the surrounding transaction.
    pub fn dispatch(
        &mut self,
        host: &mut dyn Host,
        user: &str,
        dispatch: Dispatch<'_>,
    ) -> Result<Value, ScriptError> {
        let nested = self.running.is_some();
        let frame = json!({
            "t": "dispatch",
            "user": if nested { &self.user } else { user },
            "kind": dispatch.kind,
            "event": dispatch.event,
            "table": dispatch.table,
            "handle": dispatch.handle,
            "values": dispatch.values,
        })
        .to_string();
        let done = if nested {
            let running = self.running.as_mut().expect("nested");
            if running.depth >= self.limits.depth {
                return Err(ScriptError::new(
                    "RangeError",
                    "script nesting limit exceeded",
                ));
            }
            running.depth += 1;
            let floor = std::mem::replace(&mut running.floor, running.open);
            self.send(frame)?;
            let done = self.serve(host);
            // Savepoints a failed handler could not close go before the
            // caller's own transaction does.
            while self.running.as_ref().is_some_and(|r| r.open > r.floor) {
                host.rollback()?;
                if let Some(running) = self.running.as_mut() {
                    running.open -= 1;
                }
            }
            if let Some(running) = self.running.as_mut() {
                running.depth -= 1;
                running.floor = floor;
            }
            done?
        } else {
            self.top(host, user, Mode::Transactional, false, frame)?
        };
        let values = done
            .value
            .ok_or_else(|| fatal("ProtocolError", "missing values"))?;
        serde_json::from_str(values.get()).map_err(|e| fatal("ProtocolError", e.to_string()))
    }

    fn start(&mut self, mode: Mode) {
        self.running = Some(Running {
            deadline: Instant::now() + Duration::from_millis(self.limits.wall_ms),
            host_calls: 0,
            depth: 0,
            mode,
            open: 0,
            floor: 0,
        });
    }

    fn top(
        &mut self,
        host: &mut dyn Host,
        user: &str,
        mode: Mode,
        transaction: bool,
        frame: String,
    ) -> Result<Frame, ScriptError> {
        if self.dead {
            return Err(fatal("WorkerError", "worker is no longer running"));
        }
        if transaction {
            host.begin()?;
        }
        self.user = user.to_owned();
        self.start(mode);
        let mut result = self.send(frame).and_then(|()| self.serve(host));
        let left_open = self.running.take().map_or(0, |r| r.open);
        if left_open > 0 && result.is_ok() {
            result = Err(self.kill(fatal("ProtocolError", "script left a transaction open")));
        }
        for _ in 0..left_open {
            host.rollback()?;
        }
        if transaction {
            match &result {
                Ok(_) => host.commit()?,
                Err(_) => host.rollback()?,
            }
        }
        result
    }

    /// Serves host calls until the worker reports the result of the last frame.
    fn serve(&mut self, host: &mut dyn Host) -> Result<Frame, ScriptError> {
        loop {
            let frame = self.receive()?;
            match frame.t.as_str() {
                "done" if frame.ok => return Ok(frame),
                "done" => {
                    return Err(frame
                        .error
                        .unwrap_or_else(|| fatal("ProtocolError", "missing error")));
                }
                "host" => {
                    let reply = self.host_call(host, &frame.op, frame.params);
                    // Even if the host swallowed the failure of a nested run.
                    if self.dead {
                        return Err(reply
                            .err()
                            .unwrap_or_else(|| fatal("WorkerError", "worker stopped")));
                    }
                    let reply = match reply {
                        Ok(value) => json!({ "t": "reply", "ok": true, "value": value }),
                        Err(error) => json!({ "t": "reply", "ok": false, "error": error }),
                    };
                    self.send(reply.to_string())?;
                }
                "code" => {
                    let code = self.program.on_demand.get(&frame.name).cloned();
                    let Some(code) = code else {
                        return Err(self.kill(fatal("ProtocolError", "unknown function")));
                    };
                    self.deliver(Outgoing::Frame(code))?;
                }
                _ => return Err(self.kill(fatal("ProtocolError", "unexpected frame"))),
            }
        }
    }

    fn host_call(
        &mut self,
        host: &mut dyn Host,
        op: &str,
        params: Value,
    ) -> Result<Value, ScriptError> {
        let limit = self.limits.host_calls;
        let running = self.running.as_mut().expect("serving a request");
        running.host_calls += 1;
        if running.host_calls > limit {
            return Err(self.kill(fatal("Timeout", "host call limit exceeded")));
        }
        match op {
            "tts.begin" => {
                host.begin()?;
                self.writes.levels.push(self.writes.undo.len());
                self.running.as_mut().expect("running").open += 1;
                Ok(Value::Null)
            }
            "tts.commit" | "tts.rollback" => {
                if running.open <= running.floor {
                    return Err(self.kill(fatal("ProtocolError", "unbalanced transaction")));
                }
                running.open -= 1;
                let began = self.writes.levels.pop();
                if op == "tts.rollback"
                    && let Some(began) = began
                {
                    self.writes.rewind(began);
                }
                if op == "tts.commit" {
                    host.commit()?;
                } else {
                    host.rollback()?;
                }
                Ok(Value::Null)
            }
            "http" | "email" if running.mode != Mode::Async || running.depth > 0 => {
                Err(ScriptError::new(
                    "ScriptUnsupportedError",
                    "services are only available in async functions, outside transactions",
                ))
            }
            "http" | "email" if running.open > 0 => Err(ScriptError::new(
                "ScriptUnsupportedError",
                "services are only available in async functions, outside transactions",
            )),
            "authorizeRead" | "authorizeCreate" | "insert" | "update" | "delete" | "query"
            | "count" | "existsBeyond" | "http" | "email" => {
                // A refused write is rolled back, with what its handlers wrote.
                let began = self.writes.undo.len();
                let reply = host.call(self, op, params);
                if reply.is_err() {
                    self.writes.rewind(began);
                }
                reply
            }
            _ => Err(self.kill(fatal("ProtocolError", "unknown host operation"))),
        }
    }

    fn send(&mut self, frame: String) -> Result<(), ScriptError> {
        if frame.len() > self.limits.frame_bytes {
            return Err(self.kill(fatal("RangeError", "input exceeds the frame limit")));
        }
        self.deliver(Outgoing::Frame(frame))
    }

    fn deliver(&mut self, frame: Outgoing) -> Result<(), ScriptError> {
        let sent = self
            .to_worker
            .as_ref()
            .is_some_and(|to| to.send(frame).is_ok());
        if sent {
            Ok(())
        } else {
            Err(self.kill(fatal("WorkerError", "worker stopped")))
        }
    }

    fn receive(&mut self) -> Result<Frame, ScriptError> {
        if self.dead {
            return Err(fatal("WorkerError", "worker is no longer running"));
        }
        let deadline = self.running.as_ref().expect("running").deadline;
        let wait = deadline.saturating_duration_since(Instant::now());
        let bytes = match self.from_worker.recv_timeout(wait) {
            Ok(Ok(bytes)) => bytes,
            Err(RecvTimeoutError::Timeout) => {
                return Err(self.kill(fatal("Timeout", "elapsed time limit exceeded")));
            }
            Ok(Err(e)) if e.kind() == std::io::ErrorKind::InvalidData => {
                return Err(self.kill(fatal("RangeError", "output exceeds the frame limit")));
            }
            Ok(Err(_)) | Err(RecvTimeoutError::Disconnected) => {
                let status = self.reap().map_or_else(String::new, |s| s.to_string());
                return Err(self.kill(fatal("WorkerError", format!("worker stopped ({status})"))));
            }
        };
        let frame: Frame = match serde_json::from_slice(&bytes) {
            Ok(frame) => frame,
            Err(e) => return Err(self.kill(fatal("ProtocolError", e.to_string()))),
        };
        if frame.t == "fatal" {
            let error = frame
                .error
                .unwrap_or_else(|| fatal("WorkerError", "worker failed"));
            return Err(self.kill(error));
        }
        Ok(frame)
    }

    fn reap(&mut self) -> Option<ExitStatus> {
        self.child.wait().ok()
    }

    fn kill(&mut self, error: ScriptError) -> ScriptError {
        self.dead = true;
        self.to_worker = None;
        let _ = self.child.kill();
        let _ = self.child.wait();
        error
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.to_worker = None;
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
