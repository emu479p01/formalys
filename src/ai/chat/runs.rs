//! Live runs in this process: the events that long-polls read, the cancel flag and the
//! concurrency limits. Kept per state directory, like the metadata store.
use super::{connector::Cancel, policy::Scope};
use crate::auth::crypto::now;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

pub(crate) const MAX_ACTIVE_PER_INSTANCE: usize = 2;
const MAX_EVENTS: usize = 20_000;
const KEEP_ENDED: Duration = Duration::from_secs(600);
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
    end: Option<End>,
    ended_at: Option<Instant>,
    input: i64,
    output: i64,
    /// Text of the model call in progress. Kept only so a stopped call can be stored.
    text: String,
}

pub(crate) struct Live {
    pub id: i64,
    pub scope: Scope,
    pub deadline: Instant,
    pub started_at: i64,
    pub cancel: Cancel,
    progress: Mutex<Progress>,
}

fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Live {
    pub(crate) fn new(id: i64, scope: Scope, deadline: Instant) -> Self {
        Self {
            id,
            scope,
            deadline,
            started_at: now(),
            cancel: Cancel::default(),
            progress: Mutex::new(Progress::default()),
        }
    }

    /// Appends one event. Nothing is added after the run has ended.
    pub(crate) fn event(&self, kind: &str, fields: Value) {
        let mut progress = locked(&self.progress);
        if progress.end.is_some() || progress.events.len() >= MAX_EVENTS {
            return;
        }
        let mut event = fields;
        event["seq"] = json!(progress.events.len() + 1);
        event["type"] = json!(kind);
        progress.events.push(event);
    }

    pub(crate) fn push_text(&self, delta: &str) {
        locked(&self.progress).text.push_str(delta);
        self.event("text", json!({"text": delta}));
    }

    pub(crate) fn take_text(&self) -> String {
        std::mem::take(&mut locked(&self.progress).text)
    }

    pub(crate) fn end_state(&self) -> Option<End> {
        locked(&self.progress).end
    }

    pub(crate) fn is_ended(&self) -> bool {
        self.end_state().is_some()
    }

    /// Ends the run once. Returns false when it had already ended.
    pub(crate) fn end(&self, end: End) -> bool {
        let first = {
            let mut progress = locked(&self.progress);
            if progress.end.is_some() {
                false
            } else {
                progress.end = Some(end);
                progress.ended_at = Some(Instant::now());
                let seq = progress.events.len() + 1;
                progress.events.push(json!({
                    "seq": seq, "type": "end", "status": end.status, "reason": end.reason,
                }));
                true
            }
        };
        self.cancel.cancel();
        first
    }

    pub(crate) fn add_usage(&self, input: u64, output: u64) {
        let mut progress = locked(&self.progress);
        progress.input = progress
            .input
            .saturating_add(i64::try_from(input).unwrap_or(i64::MAX));
        progress.output = progress
            .output
            .saturating_add(i64::try_from(output).unwrap_or(i64::MAX));
    }

    pub(crate) fn usage(&self) -> (i64, i64) {
        let progress = locked(&self.progress);
        (progress.input, progress.output)
    }

    /// Events after `after`, at most `limit`, and the sequence number to ask for next.
    pub(crate) fn snapshot(&self, after: u64, limit: usize) -> (Vec<Value>, u64) {
        let progress = locked(&self.progress);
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
        locked(&self.progress).events.len() as u64
    }

    fn stale(&self, now: Instant) -> bool {
        locked(&self.progress)
            .ended_at
            .is_some_and(|at| now.duration_since(at) > KEEP_ENDED)
    }
}

#[derive(Default)]
pub(crate) struct Runs {
    live: Mutex<HashMap<i64, Arc<Live>>>,
    tested: Mutex<HashMap<i64, Instant>>,
    purged: Mutex<Option<Instant>>,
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

    pub(crate) fn active(&self) -> Vec<Arc<Live>> {
        locked(&self.live)
            .values()
            .filter(|live| !live.is_ended())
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

    /// Forgets ended runs after a while; their rows stay in the database.
    pub(crate) fn forget_stale(&self) {
        let at = Instant::now();
        locked(&self.live).retain(|_, live| !live.stale(at));
    }

    /// One connection test per connection every few seconds.
    pub(crate) fn test_allowed(&self, connection: i64) -> bool {
        let mut tested = locked(&self.tested);
        let at = Instant::now();
        match tested.get(&connection) {
            Some(last) if at.duration_since(*last) < TEST_EVERY => false,
            _ => {
                tested.insert(connection, at);
                true
            }
        }
    }

    /// Retention purge runs at most once an hour while chat is used.
    pub(crate) fn purge_due(&self) -> bool {
        let mut purged = locked(&self.purged);
        let at = Instant::now();
        match *purged {
            Some(last) if at.duration_since(last) < PURGE_EVERY => false,
            _ => {
                *purged = Some(at);
                true
            }
        }
    }
}
