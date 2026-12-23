use crate::meta::Registry;
use formalys_js::{Limits, Program, ScriptError, Worker, WorkerCommand};
use std::{
    ops::{Deref, DerefMut},
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

/// How long a request waits for a free worker before it is refused.
const SLOT_WAIT: Duration = Duration::from_secs(10);

static ACTIONS: AtomicUsize = AtomicUsize::new(0);
static LIFECYCLE: AtomicUsize = AtomicUsize::new(0);

/// The spike saw 2.1 MiB RSS and a 3.3 ms start on four cores. Run up to
/// three action workers and reserve one slot for record hooks or publication.
/// The QuickJS heap cap is 64 MiB per process. A fresh worker per request
/// keeps JavaScript globals from carrying caller data into another request.
pub(crate) struct WorkerLease {
    worker: Worker,
    _slot: Slot,
}

impl Deref for WorkerLease {
    type Target = Worker;
    fn deref(&self) -> &Worker {
        &self.worker
    }
}

impl DerefMut for WorkerLease {
    fn deref_mut(&mut self) -> &mut Worker {
        &mut self.worker
    }
}

struct Slot(&'static AtomicUsize);

impl Slot {
    fn acquire(action: bool) -> Result<Self, ScriptError> {
        let (counter, limit) = if action {
            (&ACTIONS, 3)
        } else {
            (&LIFECYCLE, 1)
        };
        // A busy slot is normal under load: wait briefly for one, then refuse.
        let started = std::time::Instant::now();
        loop {
            let taken = counter.try_update(Ordering::AcqRel, Ordering::Acquire, |active| {
                (active < limit).then_some(active + 1)
            });
            if taken.is_ok() {
                return Ok(Self(counter));
            }
            if started.elapsed() >= SLOT_WAIT {
                return Err(ScriptError::new("WorkerBusy", "Script workers are busy"));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn program(registry: &Registry) -> Result<Program, ScriptError> {
    let artifacts: Vec<_> = registry
        .sources()
        .iter()
        .filter(|artifact| {
            matches!(
                artifact.get("kind").and_then(serde_json::Value::as_str),
                Some("script" | "scriptExtension" | "function" | "functionExtension")
            )
        })
        .cloned()
        .collect();
    if artifacts.is_empty() {
        return Ok(Program::default());
    }
    let tables = registry
        .all_tables()
        .into_iter()
        .map(serde_json::to_value)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| load_failed())?;
    let mut program = Program::new(tables, &artifacts).map_err(|_| load_failed())?;
    program.authorize_create = true;
    Ok(program)
}

/// What one worker request may hold while it runs. The budget is the wall-clock
/// limit of that request, and it follows from whether the request holds the
/// database write lock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Budget {
    /// Record hooks and publication checks. They run inside the caller's own
    /// write transaction, so they get the short limit.
    Hook,
    /// A function that does not call outside services. The worker runs it inside
    /// one transaction from start to finish, so it holds the write lock for the
    /// whole call. A long call would block every other writer, so the limit is short.
    Transaction,
    /// An async function. It starts outside any transaction and may call outside
    /// services, which can take most of a minute, so it gets the long limit. The
    /// worker refuses services while a transaction it opened is open.
    Async,
}

impl Budget {
    pub(crate) const fn wall_ms(self) -> u64 {
        match self {
            Self::Hook => 5_000,
            Self::Transaction => 10_000,
            Self::Async => 65_000,
        }
    }

    /// Action budgets draw from the action slots, not the lifecycle slot.
    fn is_action(self) -> bool {
        self != Self::Hook
    }
}

pub(crate) fn load(
    registry: &Registry,
    budget: Budget,
) -> Result<Option<WorkerLease>, ScriptError> {
    let program = program(registry)?;
    if !program
        .scripts
        .iter()
        .chain(program.functions.iter().flat_map(|f| f.extensions.iter()))
        .any(|script| !script.code.is_empty())
        && !program
            .functions
            .iter()
            .any(|function| !function.code.is_empty())
    {
        return Ok(None);
    }
    let slot = Slot::acquire(budget.is_action())?;
    let command = WorkerCommand {
        program: worker_program()?,
        args: vec!["--js-worker".into()],
        time_zone: None,
    };
    let limits = Limits {
        wall_ms: budget.wall_ms(),
        ..Limits::default()
    };
    let (worker, errors) = Worker::spawn(&command, &program, limits).map_err(|_| load_failed())?;
    if let Some(error) = errors.first() {
        return Err(ScriptError::new("ScriptLoadError", &error.error));
    }
    Ok(Some(WorkerLease {
        worker,
        _slot: slot,
    }))
}

/// Refuses a publication whose script code does not load. The message names
/// the artifact and the line, as the script loader reports it.
pub(crate) fn validate_publication(registry: &Registry) -> Result<(), String> {
    load(registry, Budget::Hook)
        .map(drop)
        .map_err(|error| error.message)
}

/// The binary that serves the worker protocol. The server runs as
/// `formalys-web`, so its own executable is the worker. Test executables live
/// under `target/<profile>/deps` or in a build output directory; Cargo puts
/// the server binary in `target/<profile>`, a few levels up.
fn worker_program() -> Result<PathBuf, ScriptError> {
    let current = std::env::current_exe().map_err(|_| load_failed())?;
    if current
        .file_stem()
        .is_some_and(|name| name == "formalys-web")
    {
        return Ok(current);
    }
    current
        .ancestors()
        .skip(1)
        .take(5)
        .map(|dir| dir.join("formalys-web"))
        .find(|candidate| candidate.is_file())
        .ok_or_else(load_failed)
}

fn load_failed() -> ScriptError {
    ScriptError::new("ScriptLoadError", "The script program could not be loaded")
}

#[cfg(test)]
mod tests {
    use super::Budget;

    #[test]
    fn only_a_call_outside_a_transaction_gets_the_long_budget() {
        assert_eq!(Budget::Async.wall_ms(), 65_000);
        assert_eq!(Budget::Transaction.wall_ms(), 10_000);
        assert_eq!(Budget::Hook.wall_ms(), 5_000);
        assert!(Budget::Transaction.is_action() && Budget::Async.is_action());
        assert!(!Budget::Hook.is_action());
    }
}
