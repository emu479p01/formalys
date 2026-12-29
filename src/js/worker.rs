use crate::{meta::Registry, own_program};
use formalys_js::{Limits, LoadError, Program, ScriptError, Worker, WorkerCommand};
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
/// Publication checks run without the database lock, so they must not hold the
/// slot that record hooks wait for while they hold it.
static CHECKS: AtomicUsize = AtomicUsize::new(0);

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
        Self::wait(counter, limit)
    }

    fn wait(counter: &'static AtomicUsize, limit: usize) -> Result<Self, ScriptError> {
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
    /// Record hooks. They run inside the caller's own write transaction, so
    /// they get the short limit.
    Hook,
    /// The check of code before it is published.
    Publication,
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
            Self::Hook | Self::Publication => 5_000,
            Self::Transaction => 10_000,
            Self::Async => 65_000,
        }
    }

    /// Action budgets draw from the action slots, not the lifecycle slot.
    fn is_action(self) -> bool {
        matches!(self, Self::Transaction | Self::Async)
    }
}

pub(crate) fn load(
    registry: &Registry,
    budget: Budget,
) -> Result<Option<WorkerLease>, ScriptError> {
    match start(registry, budget)? {
        None => Ok(None),
        Some((worker, errors)) => match errors.first() {
            Some(error) => Err(ScriptError::new("ScriptLoadError", &error.error)),
            None => Ok(Some(worker)),
        },
    }
}

/// A worker for the registry's code, with what did not load. `None` without code.
fn start(
    registry: &Registry,
    budget: Budget,
) -> Result<Option<(WorkerLease, Vec<LoadError>)>, ScriptError> {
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
    let slot = match budget {
        Budget::Publication => Slot::wait(&CHECKS, 1),
        _ => Slot::acquire(budget.is_action()),
    }?;
    let command = WorkerCommand {
        program: worker_program()?,
        args: vec!["--js-worker".into()],
        time_zone: None,
    };
    let limits = Limits {
        wall_ms: budget.wall_ms(),
        ..Limits::default()
    };
    let (worker, errors) = Worker::spawn(&command, &program, limits).map_err(|error| {
        match error.name.as_str() {
            // The code itself ran too long while it loaded.
            "Timeout" => ScriptError::new("Timeout", "Scripts did not finish loading in time"),
            _ => load_failed(),
        }
    })?;
    Ok(Some((
        WorkerLease {
            worker,
            _slot: slot,
        },
        errors,
    )))
}

/// Whether these artifacts hold any script code.
pub(crate) fn has_code(artifacts: &[serde_json::Value]) -> bool {
    artifacts.iter().any(|artifact| {
        matches!(
            artifact.get("kind").and_then(serde_json::Value::as_str),
            Some("script" | "scriptExtension" | "function" | "functionExtension")
        ) && artifact
            .get("code")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|code| !code.is_empty())
    })
}

/// Why script code cannot be published.
#[derive(Clone)]
pub(crate) enum PublicationError {
    /// The code does not load. Each message names the artifact and the line, as
    /// the script loader reports it; the name is empty if no one artifact is to blame.
    Refused(Vec<LoadError>),
    /// No worker could check the code, so nothing is known about it.
    Unavailable,
}

/// Refuses a publication whose script code does not load.
pub(crate) fn validate_publication(registry: &Registry) -> Result<(), PublicationError> {
    match start(registry, Budget::Publication) {
        Ok(Some((_, errors))) if !errors.is_empty() => Err(PublicationError::Refused(errors)),
        Ok(_) => Ok(()),
        Err(error) if error.name == "Timeout" => Err(PublicationError::Refused(vec![LoadError {
            kind: "script".into(),
            name: String::new(),
            error: error.message,
        }])),
        Err(_) => Err(PublicationError::Unavailable),
    }
}

/// The binary that serves the worker protocol: the server's own image. Test
/// executables run the library in their own process. They live under
/// `target/<profile>/deps` or in a build output directory; Cargo puts the
/// server binary in `target/<profile>`, a few levels up.
fn worker_program() -> Result<PathBuf, ScriptError> {
    if let Some(server) = own_program::path() {
        return Ok(server);
    }
    std::env::current_exe()
        .map_err(|_| load_failed())?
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
    fn a_busy_worker_says_nothing_about_the_code() {
        let _taken = super::Slot::wait(&super::CHECKS, 1).unwrap();
        let registry = crate::meta::build_registry(&[
            serde_json::json!({"kind":"app","name":"sales","models":[{"name":"Base","layer":"DEV"}]}),
            serde_json::json!({"kind":"script","name":"SALES_Rules","app":"sales","model":"Base",
                "layer":"DEV","code":"const ok = 1;"}),
        ])
        .unwrap();
        assert!(matches!(
            super::validate_publication(&registry),
            Err(super::PublicationError::Unavailable)
        ));
    }

    #[test]
    fn only_a_call_outside_a_transaction_gets_the_long_budget() {
        assert_eq!(Budget::Async.wall_ms(), 65_000);
        assert_eq!(Budget::Transaction.wall_ms(), 10_000);
        assert_eq!(Budget::Hook.wall_ms(), 5_000);
        assert!(Budget::Transaction.is_action() && Budget::Async.is_action());
        assert!(!Budget::Hook.is_action() && !Budget::Publication.is_action());
    }
}
