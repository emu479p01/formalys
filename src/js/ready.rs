//! Loads the worker of a write before it takes the database lock, so that no
//! other request waits for a load.
use super::worker::{self, Budget, ScriptCache, WorkerLease};
use crate::access::{Decision, PolicyGrants};
use crate::auth::Caller;
use crate::data::{DataOp, LINES_KEY};
use crate::http::error::{ApiError, ApiResult};
use crate::http::state::AppState;
use crate::meta::Registry;
use formalys_js::ScriptError;
use rusqlite::Connection;
use serde_json::Value;
use std::collections::HashSet;
use std::sync::Arc;
use tokio::sync::Semaphore;

/// One worker at a time is loaded ahead of a write, and the write holds the turn
/// until its worker is gone. Others queue here, without the database lock and
/// without a time limit. Nothing that holds the lock waits for the turn.
static TURN: Semaphore = Semaphore::const_new(1);

/// How often a worker is loaded again because code was published meanwhile.
const RELOADS: usize = 2;

/// A worker loaded ahead of a write, or why there is none.
pub(crate) struct Ready {
    cache: Arc<ScriptCache>,
    worker: Result<Option<WorkerLease>, ScriptError>,
}

impl Ready {
    /// Whether the worker has the code of this registry.
    pub(crate) fn fits(&self, registry: &Registry) -> bool {
        Arc::ptr_eq(&self.cache, registry.script_cache())
    }

    pub(crate) fn into_worker(self) -> Result<Option<WorkerLease>, ScriptError> {
        self.worker
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum WriteOp {
    Create,
    Update,
    /// Creates or updates, as an import finds the record.
    Save,
    Delete,
    /// A new record that is not saved yet: only `initValue` runs.
    Draft,
}

impl WriteOp {
    fn events(self) -> &'static [&'static str] {
        match self {
            Self::Create => &["onValidating", "onInserting", "onInserted"],
            Self::Update => &["onValidating", "onUpdating", "onUpdated"],
            Self::Save => &[
                "onValidating",
                "onInserting",
                "onInserted",
                "onUpdating",
                "onUpdated",
            ],
            Self::Delete => &["onDeleting", "onDeleted"],
            Self::Draft => &[],
        }
    }
}

/// The writes a request asks for: the record and its lines.
pub(crate) fn writes(table: &str, op: WriteOp, body: Option<&Value>) -> Vec<(String, WriteOp)> {
    let mut out = vec![(table.to_string(), op)];
    let lines = body.and_then(|body| body.get(LINES_KEY)?.as_object());
    for (table, rows) in lines.into_iter().flatten() {
        for row in rows.as_array().into_iter().flatten() {
            let op = if row.get("_delete") == Some(&Value::Bool(true)) {
                WriteOp::Delete
            } else if row.get("id").and_then(Value::as_i64).is_some() {
                WriteOp::Update
            } else {
                WriteOp::Create
            };
            out.extend(writes(table, op, Some(row)));
        }
    }
    out
}

/// Whether a script may listen to one of these writes, or to what a delete does
/// to the records that reference it. Not known before a first load.
pub(crate) fn listened(registry: &Registry, writes: &[(String, WriteOp)]) -> bool {
    if registry.all_scripts().is_empty() {
        return false;
    }
    let Some(listens) = registry.script_cache().listens() else {
        return true;
    };
    let mut seen = HashSet::new();
    let mut open: Vec<(&str, WriteOp)> = writes
        .iter()
        .map(|(table, op)| (table.as_str(), *op))
        .collect();
    while let Some((table, op)) = open.pop() {
        if !seen.insert((table, op)) {
            continue;
        }
        if listens.handles(table, None)
            || op.events().iter().any(|e| listens.handles(table, Some(e)))
        {
            return true;
        }
        if op != WriteOp::Delete {
            continue;
        }
        for child in registry.all_tables() {
            for field in &child.fields {
                let Some(reference) = field.reference.as_ref().filter(|r| r.table == table) else {
                    continue;
                };
                match reference.on_delete.as_deref() {
                    Some("cascade") => open.push((&child.name, WriteOp::Delete)),
                    Some("setNull") => open.push((&child.name, WriteOp::Update)),
                    _ => {}
                }
            }
        }
    }
    false
}

/// Whether the engine's gate will let the caller write. It records nothing: a
/// refusal is answered and audited by the write itself.
fn may_write(
    db: &Connection,
    state: &AppState,
    caller: &Caller,
    registry: &Registry,
    (table, op): &(String, WriteOp),
) -> bool {
    let grants = PolicyGrants { registry };
    let Ok(policy) = crate::http::routes::data::policy(db, state, caller, &grants) else {
        return false;
    };
    // A save goes on with either right.
    let ops: &[DataOp] = match op {
        WriteOp::Create | WriteOp::Draft => &[DataOp::Create],
        WriteOp::Update => &[DataOp::Update],
        WriteOp::Save => &[DataOp::Create, DataOp::Update],
        WriteOp::Delete => &[DataOp::Delete],
    };
    let Some(meta) = registry.table(table).filter(|_| !table.starts_with("FW_")) else {
        return false;
    };
    let app = meta.app.as_deref().unwrap_or("");
    ops.iter()
        .any(|op| policy.decide(db, app, table, *op) != Decision::Deny)
        && crate::meta::assert_app_writable(
            db,
            &registry.loaded_apps(),
            meta.app.as_deref(),
            crate::meta::license::now_ms(),
        )
        .is_ok()
}

/// Runs `work` under the database lock with a worker for the hooks and events of
/// `writes`, if the caller may do the first of them and a script may listen.
pub(crate) async fn write<T: Send + 'static>(
    state: &AppState,
    caller: &Caller,
    writes: Vec<(String, WriteOp)>,
    work: impl FnOnce(&mut Connection, Option<Ready>) -> ApiResult<T> + Send + 'static,
) -> ApiResult<T> {
    if !listened(&state.meta.snapshot(), &writes) {
        return state.db(move |db| work(db, None)).await;
    }
    let (db_state, caller) = (state.clone(), caller.clone());
    let needs = move |db: &Connection| {
        let registry = crate::data::live_registry(&db_state.instance.state_dir, db).ok()?;
        (listened(&registry, &writes)
            && may_write(db, &db_state, &caller, &registry, writes.first()?))
        .then_some(registry)
    };
    db(state, Budget::Hook, needs, work).await
}

/// Runs `work` under the database lock, with a worker loaded before it if
/// `needs` names the registry to load. `needs` only reads.
pub(crate) async fn db<T: Send + 'static>(
    state: &AppState,
    budget: Budget,
    needs: impl Fn(&Connection) -> Option<Arc<Registry>> + Send + Sync + 'static,
    mut work: impl FnOnce(&mut Connection, Option<Ready>) -> ApiResult<T> + Send + 'static,
) -> ApiResult<T> {
    let needs = Arc::new(needs);
    let mut reloads = 0;
    loop {
        let ready = prepare(state, budget, needs.clone()).await?;
        let state_dir = state.instance.state_dir.clone();
        let done = state
            .db(move |db| {
                if reloads < RELOADS
                    && let Some(ready) = &ready
                    && crate::data::live_registry(&state_dir, db)
                        .is_ok_and(|registry| !ready.fits(&registry))
                {
                    return Ok(Err(work));
                }
                work(db, ready).map(Ok)
            })
            .await?;
        match done {
            Ok(value) => return Ok(value),
            Err(unused) => work = unused,
        }
        reloads += 1;
    }
}

async fn prepare(
    state: &AppState,
    budget: Budget,
    needs: Arc<impl Fn(&Connection) -> Option<Arc<Registry>> + Send + Sync + 'static>,
) -> ApiResult<Option<Ready>> {
    let ask = || {
        let needs = needs.clone();
        state.db(move |db| Ok(needs(db)))
    };
    // A request that needs no worker does not queue.
    let turn = match TURN.try_acquire() {
        Ok(turn) => turn,
        Err(_) => {
            if ask().await?.is_none() {
                return Ok(None);
            }
            TURN.acquire().await.map_err(|_| ApiError::internal())?
        }
    };
    // Asked now: code may be published, or known better, since the turn was free.
    let Some(registry) = ask().await? else {
        return Ok(None);
    };
    #[cfg(feature = "js-test-seam")]
    let state_dir = state.instance.state_dir.clone();
    tokio::task::spawn_blocking(move || {
        let worker = worker::load_ahead(&registry, budget, turn);
        #[cfg(feature = "js-test-seam")]
        super::test_seam::when_ready(&state_dir);
        Some(Ready {
            cache: registry.script_cache().clone(),
            worker,
        })
    })
    .await
    .map_err(|_| ApiError::internal())
}
