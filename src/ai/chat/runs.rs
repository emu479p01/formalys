//! Live runs in this process: the events that long-polls read, the cancel flags, the slots and
//! the connection probes. Kept per state directory, like the metadata store.
//!
//! A run keeps its slot until its driver has finished: the connector has returned and every
//! write is done. Stop and the other reasons only ask the run to end; the driver ends it.
use super::{connector::Cancel, policy::Scope};
use crate::auth::crypto::now;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

pub(crate) const MAX_ACTIVE_PER_INSTANCE: usize = 2;
pub(crate) const MAX_PROBES: usize = 4;
/// Events kept for one run. Past this, events are left out and a resync event says so.
const MAX_EVENTS: usize = 20_000;
/// Bytes of events kept for one run.
const MAX_EVENT_BYTES: usize = 2 * 1024 * 1024;
/// Text deltas are joined into one event of about this size.
const TEXT_CHUNK: usize = 1024;
/// An ended run stays in memory this long for long-polls; its rows stay in the database.
const KEEP_ENDED: Duration = Duration::from_secs(120);
const TEST_EVERY: Duration = Duration::from_secs(10);
const PURGE_EVERY: Duration = Duration::from_secs(3600);

/// How a run ends. `reason` is one of the codes of the contract.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct End {
    pub status: &'static str,
    pub reason: &'static str,
}

impl End {
    pub(crate) fn because(reason: &'static str) -> Self {
        let status = match reason {
            "completed" => "done",
            "boundary_violation"
            | "provider_auth"
            | "provider_rate_limit"
            | "provider_unavailable"
            | "provider_refused"
            | "provider_error" => "failed",
            _ => "stopped",
        };
        Self { status, reason }
    }
}

#[derive(Default)]
struct Progress {
    events: Vec<Value>,
    bytes: usize,
    /// Text not yet written as an event. It is written before any other event and on read.
    pending: String,
    /// Events were left out, so the client must read the stored transcript again.
    dropped: bool,
    /// The reason asked for by stop, a lost right or a limit. The driver ends the run with it.
    wanted: Option<End>,
    end: Option<End>,
    ended_at: Option<Instant>,
    released: bool,
    charged: bool,
    /// The end could not be written yet; the run is kept until it is.
    unwritten: bool,
    /// Tokens a CLI has reported for the turn that is running.
    observed: i64,
    input: i64,
    output: i64,
    /// Tokens held for the model call in progress, counted against the daily budget.
    reserved: i64,
    /// Text of the model call in progress. Kept only so a stopped call can be stored.
    text: String,
}

pub(crate) struct Live {
    pub id: i64,
    pub scope: Scope,
    pub deadline: Instant,
    pub started_at: i64,
    pub cancel: Cancel,
    /// Wakes the watcher at once, after a write that may have taken a right away.
    pub recheck: tokio::sync::Notify,
    /// Set when the run's listener closes: no tool call starts after it.
    closed: std::sync::atomic::AtomicBool,
    progress: Mutex<Progress>,
}

fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Adds an event unless the run has ended. Past a cap the event is left out and marked.
fn admit(progress: &mut Progress, kind: &str, fields: Value) {
    if progress.end.is_some() {
        return;
    }
    let size = fields.to_string().len();
    // Two slots stay free for the resync and end events.
    if progress.events.len() + 2 > MAX_EVENTS || progress.bytes + size > MAX_EVENT_BYTES {
        progress.dropped = true;
        return;
    }
    push(progress, kind, fields);
}

fn push(progress: &mut Progress, kind: &str, fields: Value) {
    let mut event = fields;
    event["seq"] = json!(progress.events.len() + 1);
    event["type"] = json!(kind);
    progress.bytes += event.to_string().len();
    progress.events.push(event);
}

/// Writes the pending text as one event.
fn flush(progress: &mut Progress) {
    if progress.pending.is_empty() {
        return;
    }
    let text = std::mem::take(&mut progress.pending);
    admit(progress, "text", json!({ "text": text }));
}

impl Live {
    pub(crate) fn new(id: i64, scope: Scope, deadline: Instant) -> Self {
        Self {
            id,
            scope,
            deadline,
            started_at: now(),
            cancel: Cancel::default(),
            recheck: tokio::sync::Notify::new(),
            closed: std::sync::atomic::AtomicBool::new(false),
            progress: Mutex::new(Progress::default()),
        }
    }

    /// Appends one event. Nothing is added after the run has ended.
    pub(crate) fn event(&self, kind: &str, fields: Value) {
        let mut progress = locked(&self.progress);
        flush(&mut progress);
        admit(&mut progress, kind, fields);
    }

    pub(crate) fn push_text(&self, delta: &str) {
        let mut progress = locked(&self.progress);
        progress.text.push_str(delta);
        progress.pending.push_str(delta);
        if progress.pending.len() >= TEXT_CHUNK {
            flush(&mut progress);
        }
    }

    pub(crate) fn take_text(&self) -> String {
        std::mem::take(&mut locked(&self.progress).text)
    }

    /// Closes tool admission for this run. Only ever set, never cleared.
    pub(crate) fn close(&self) {
        self.closed.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.closed.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// The reason the run has ended, or the reason it must end.
    pub(crate) fn wanted(&self) -> Option<End> {
        let progress = locked(&self.progress);
        progress.end.or(progress.wanted)
    }

    pub(crate) fn end_state(&self) -> Option<End> {
        locked(&self.progress).end
    }

    pub(crate) fn is_ended(&self) -> bool {
        self.end_state().is_some()
    }

    /// Asks the run to end with this reason. The driver ends it at its next check, or when
    /// its connector returns. Only the first reason counts.
    pub(crate) fn request_end(&self, end: End) {
        {
            let mut progress = locked(&self.progress);
            if progress.end.is_none() && progress.wanted.is_none() {
                progress.wanted = Some(end);
            }
        }
        self.cancel.cancel();
    }

    /// Publishes the end. Called by the driver after its writes. Returns false when it had
    /// already ended.
    pub(crate) fn end(&self, end: End) -> bool {
        let first = {
            let mut progress = locked(&self.progress);
            if progress.end.is_some() {
                false
            } else {
                flush(&mut progress);
                if progress.dropped {
                    push(&mut progress, "resync", json!({}));
                }
                push(
                    &mut progress,
                    "end",
                    json!({"status": end.status, "reason": end.reason}),
                );
                progress.end = Some(end);
                progress.ended_at = Some(Instant::now());
                true
            }
        };
        self.cancel.cancel();
        first
    }

    /// Keeps the run in memory until its end has been written to the database.
    pub(crate) fn keep_unwritten(&self) {
        locked(&self.progress).unwritten = true;
    }

    /// Frees the slot. Called once, after the driver has finished every write.
    pub(crate) fn release(&self) {
        locked(&self.progress).released = true;
    }

    pub(crate) fn is_released(&self) -> bool {
        locked(&self.progress).released
    }

    /// Marks the run's totals as written to the database. Returns false when already marked.
    pub(crate) fn mark_charged(&self) -> bool {
        let mut progress = locked(&self.progress);
        progress.unwritten = false;
        !std::mem::replace(&mut progress.charged, true)
    }

    /// Holds tokens for the call that is about to start.
    pub(crate) fn reserve(&self, tokens: i64) {
        locked(&self.progress).reserved = tokens;
    }

    /// Ends the hold and adds the tokens the call used. A failed call passes an estimate.
    pub(crate) fn settle(&self, input: u64, output: u64) {
        let mut progress = locked(&self.progress);
        progress.reserved = 0;
        progress.observed = 0;
        progress.input = progress
            .input
            .saturating_add(i64::try_from(input).unwrap_or(i64::MAX));
        progress.output = progress
            .output
            .saturating_add(i64::try_from(output).unwrap_or(i64::MAX));
    }

    /// What the running turn has used so far. It stands for the hold from then on.
    pub(crate) fn observe(&self, input: u64, output: u64) {
        locked(&self.progress).observed =
            i64::try_from(input.saturating_add(output)).unwrap_or(i64::MAX);
    }

    pub(crate) fn usage(&self) -> (i64, i64) {
        let progress = locked(&self.progress);
        (progress.input, progress.output)
    }

    /// Tokens this run still counts against the daily budget: used or held, until written.
    pub(crate) fn pending_tokens(&self) -> i64 {
        let progress = locked(&self.progress);
        let running = match progress.observed {
            0 => progress.reserved,
            observed => observed,
        };
        Self::unposted(&progress, running)
    }

    /// Tokens used and not written yet, without the hold: what a run counts against itself.
    pub(crate) fn spent_tokens(&self) -> i64 {
        let progress = locked(&self.progress);
        Self::unposted(&progress, progress.observed)
    }

    fn unposted(progress: &Progress, running: i64) -> i64 {
        if progress.charged {
            0
        } else {
            progress
                .input
                .saturating_add(progress.output)
                .saturating_add(running)
        }
    }

    /// Events after `after`, at most `limit`, and the sequence number to ask for next.
    pub(crate) fn snapshot(&self, after: u64, limit: usize) -> (Vec<Value>, u64) {
        let mut progress = locked(&self.progress);
        flush(&mut progress);
        let events: Vec<Value> = progress
            .events
            .iter()
            .skip(usize::try_from(after).unwrap_or(usize::MAX))
            .take(limit)
            .cloned()
            .collect();
        let next = after + events.len() as u64;
        (events, next)
    }

    pub(crate) fn last_seq(&self) -> u64 {
        let mut progress = locked(&self.progress);
        flush(&mut progress);
        progress.events.len() as u64
    }

    fn stale(&self, now: Instant) -> bool {
        let progress = locked(&self.progress);
        progress.released
            && !progress.unwritten
            && progress
                .ended_at
                .is_some_and(|at| now.duration_since(at) > KEEP_ENDED)
    }
}

/// A connection test: its connection, the destination it was admitted with, and its cancel.
type Probe = (i64, (String, String), Cancel);

#[derive(Default)]
pub(crate) struct Runs {
    live: Mutex<HashMap<i64, Arc<Live>>>,
    probes: Mutex<HashMap<u64, Probe>>,
    next_probe: AtomicU64,
    tested: Mutex<HashMap<i64, Instant>>,
    purged: Mutex<Option<Instant>>,
    recovered: Mutex<bool>,
}

static STORES: Mutex<Option<HashMap<PathBuf, Arc<Runs>>>> = Mutex::new(None);

/// The live runs of one instance. The store lives as long as the process.
pub(crate) fn store_for(state_dir: &Path) -> Arc<Runs> {
    let mut guard = locked(&STORES);
    let map = guard.get_or_insert_with(HashMap::new);
    map.entry(state_dir.to_path_buf())
        .or_insert_with(|| Arc::new(Runs::default()))
        .clone()
}

impl Runs {
    pub(crate) fn find(&self, id: i64) -> Option<Arc<Live>> {
        locked(&self.live).get(&id).cloned()
    }

    /// Runs that still hold a slot: running, or ended but not yet finished.
    pub(crate) fn active(&self) -> Vec<Arc<Live>> {
        locked(&self.live)
            .values()
            .filter(|live| !live.is_released())
            .cloned()
            .collect()
    }

    /// True when this person or conversation has a run, or the instance is full.
    pub(crate) fn busy(&self, account: i64, conversation: i64) -> bool {
        let active = self.active();
        active.len() >= MAX_ACTIVE_PER_INSTANCE
            || active.iter().any(|live| {
                live.scope.account == account || live.scope.conversation == conversation
            })
    }

    pub(crate) fn register(&self, live: Arc<Live>) {
        locked(&self.live).insert(live.id, live);
    }

    /// Has every live run, or those of one app, check its rights now. Call it after the write
    /// has committed.
    pub(crate) fn recheck(&self, app: Option<&str>) {
        for live in self.active() {
            if app.is_none_or(|app| live.scope.app == app) {
                live.recheck.notify_one();
            }
        }
    }

    pub(crate) fn for_connection(&self, connection: i64) -> Vec<Arc<Live>> {
        self.active()
            .into_iter()
            .filter(|live| live.scope.connection == connection)
            .collect()
    }

    pub(crate) fn for_conversation(&self, conversation: i64) -> Option<Arc<Live>> {
        self.active()
            .into_iter()
            .find(|live| live.scope.conversation == conversation)
    }

    /// The account and the tokens each run on this connection still counts, an ended one whose
    /// totals are not written too. For the run `own`, only what it has used.
    pub(crate) fn pending_on(&self, connection: i64, own: Option<i64>) -> Vec<(i64, i64)> {
        locked(&self.live)
            .values()
            .filter(|live| live.scope.connection == connection)
            .map(|live| {
                let tokens = if own == Some(live.id) {
                    live.spent_tokens()
                } else {
                    live.pending_tokens()
                };
                (live.scope.account, tokens)
            })
            .collect()
    }

    /// Asks the runs on the connection to end, and cancels its probes. With `change`, only the
    /// runs and probes admitted with a different destination end. Each run ends itself.
    pub(crate) fn end_connection(
        &self,
        connection: i64,
        change: Option<(String, String)>,
        end: End,
    ) {
        let differs =
            |destination: &(String, String)| change.as_ref().is_none_or(|new| new != destination);
        for live in self.for_connection(connection) {
            if differs(&live.scope.destination) {
                live.request_end(end);
            }
        }
        let probes = locked(&self.probes);
        for (_, _, cancel) in probes
            .values()
            .filter(|(id, destination, _)| *id == connection && differs(destination))
        {
            cancel.cancel();
        }
    }

    /// Forgets ended runs after a while; their rows stay in the database.
    pub(crate) fn forget_stale(&self) {
        let at = Instant::now();
        locked(&self.live).retain(|_, live| !live.stale(at));
    }

    /// One connection test per connection every few seconds. Old entries are dropped.
    pub(crate) fn test_allowed(&self, connection: i64) -> bool {
        let mut tested = locked(&self.tested);
        let at = Instant::now();
        tested.retain(|_, last| at.duration_since(*last) < TEST_EVERY);
        match tested.get(&connection) {
            Some(_) => false,
            None => {
                tested.insert(connection, at);
                true
            }
        }
    }

    /// A slot for one connection test, or None when too many are running. The slot is held
    /// until `finish_probe`, so the caller must own it to the end, even if it is dropped.
    pub(crate) fn start_probe(
        &self,
        connection: i64,
        destination: (String, String),
    ) -> Option<(u64, Cancel)> {
        let mut probes = locked(&self.probes);
        if probes.len() >= MAX_PROBES {
            return None;
        }
        let id = self.next_probe.fetch_add(1, Ordering::SeqCst);
        let cancel = Cancel::default();
        probes.insert(id, (connection, destination, cancel.clone()));
        Some((id, cancel))
    }

    pub(crate) fn finish_probe(&self, id: u64) {
        locked(&self.probes).remove(&id);
    }

    /// True when the retention purge is due. The purge marks it done after it commits.
    pub(crate) fn purge_due(&self) -> bool {
        match *locked(&self.purged) {
            Some(last) => Instant::now().duration_since(last) >= PURGE_EVERY,
            None => true,
        }
    }

    pub(crate) fn mark_purged(&self) {
        *locked(&self.purged) = Some(Instant::now());
    }

    /// False until startup recovery has succeeded. Chat refuses until then.
    pub(crate) fn recovered(&self) -> bool {
        *locked(&self.recovered)
    }

    pub(crate) fn set_recovered(&self, value: bool) {
        *locked(&self.recovered) = value;
    }
}
