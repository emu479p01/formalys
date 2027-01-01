use crate::{meta::Registry, own_program};
use formalys_js::{
    LOAD_BYTES, Limits, Listens, LoadError, Prepared, Program, ScriptError, Worker, WorkerCommand,
};
use std::{
    ops::{Deref, DerefMut},
    path::PathBuf,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    sync::{Arc, Mutex, OnceLock, Weak},
    time::Duration,
};
use tokio::sync::SemaphorePermit;

/// Script code of one instance, every app together.
const MAX_CODE_BYTES: usize = 100 << 20;
/// The engine's heap without any code, and what each byte of code may add: the
/// source, its compiled form and the text they arrive in.
const BASE_MEMORY: usize = 64 << 20;
const MEMORY_PER_CODE_BYTE: usize = 8;
/// From this much code that every worker must load, a start takes too long for a
/// save, so loaded workers are kept ready. About 70 ms for each MiB.
const SPARE_FROM_BYTES: usize = 1 << 20;
/// Workers kept ready for one revision. Each serves one request.
const SPARES: usize = 2;

/// How long a request waits for a free worker before it is refused.
const SLOT_WAIT: Duration = Duration::from_secs(10);

static ACTIONS: AtomicUsize = AtomicUsize::new(0);
static LIFECYCLE: AtomicUsize = AtomicUsize::new(0);
/// Publication checks run without the database lock, so they must not hold the
/// slot that record hooks wait for while they hold it.
static CHECKS: AtomicUsize = AtomicUsize::new(0);

/// The spike saw 2.1 MiB RSS and a 3.3 ms start on four cores. Run up to
/// three action workers and reserve one slot for record hooks or publication.
/// The QuickJS heap cap follows from the code. A fresh worker per request
/// keeps JavaScript globals from carrying caller data into another request.
pub(crate) struct WorkerLease {
    worker: Worker,
    /// A worker loaded ahead of a write holds the turn of that write instead.
    _slot: Option<Slot>,
    _turn: Option<SemaphorePermit<'static>>,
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

/// The written program of one metadata revision and the workers that loaded it
/// ahead of a request.
#[derive(Default)]
pub(crate) struct ScriptCache {
    program: OnceLock<Result<Option<Arc<Prepared>>, ScriptError>>,
    spares: Mutex<Vec<Worker>>,
    filling: AtomicBool,
    /// Known once a worker loaded all scripts.
    listens: OnceLock<Listens>,
}

impl std::fmt::Debug for ScriptCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ScriptCache")
    }
}

impl ScriptCache {
    fn spares(&self) -> std::sync::MutexGuard<'_, Vec<Worker>> {
        self.spares
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    /// What the scripts of this revision listen to, if a load has told.
    pub(crate) fn listens(&self) -> Option<&Listens> {
        self.listens.get()
    }

    /// For a revision whose scripts are those of a revision that told.
    pub(crate) fn keep_listens(&self, listens: Listens) {
        let _ = self.listens.set(listens);
    }

    /// Only a worker that loaded everything tells, and only where loaded workers
    /// are kept ready.
    fn learn(&self, worker: &Worker, errors: &[LoadError]) {
        if errors.is_empty()
            && let Some(listens) = worker.listens()
        {
            let _ = self.listens.set(listens.clone());
        }
    }

    /// A worker that has loaded and never served a request.
    fn take(&self) -> Option<Worker> {
        loop {
            let mut worker = self.spares().pop()?;
            if !worker.has_exited() {
                return Some(worker);
            }
        }
    }

    /// Loads replacements in the background, while the revision is in use.
    fn fill(cache: &Arc<Self>, command: WorkerCommand, program: Arc<Prepared>) {
        if cache.filling.swap(true, Ordering::AcqRel) {
            return;
        }
        let cache: Weak<Self> = Arc::downgrade(cache);
        std::thread::spawn(move || {
            while cache.upgrade().is_some_and(|c| c.spares().len() < SPARES) {
                let limits = limits(&program, Budget::Hook);
                let loaded = Worker::start_prepared(&command, program.clone(), limits);
                let (Some(cache), Ok((worker, errors))) = (cache.upgrade(), loaded) else {
                    break;
                };
                // A request loads for itself and reports what is wrong.
                if !errors.is_empty() {
                    break;
                }
                cache.learn(&worker, &errors);
                cache.spares().push(worker);
            }
            if let Some(cache) = cache.upgrade() {
                cache.filling.store(false, Ordering::Release);
            }
        });
    }
}

/// Loading may take longer than a request: the limits follow from the code.
fn limits(program: &Prepared, budget: Budget) -> Limits {
    let mib = |bytes: usize| (bytes >> 20) as u64;
    let load = mib(program.load_bytes());
    let (cpu_ms, wall_ms) = if budget == Budget::Publication {
        (10_000 + 400 * load, 30_000 + 1_000 * load)
    } else {
        (2_000 + 200 * load, budget.wall_ms() + 300 * load)
    };
    Limits {
        // All code, not only what loads: a request may ask for every function.
        memory_bytes: BASE_MEMORY + MEMORY_PER_CODE_BYTE * program.code_bytes(),
        load_cpu_ms: cpu_ms,
        load_wall_ms: wall_ms,
        wall_ms: budget.wall_ms(),
        ..Limits::default()
    }
}

fn mib(bytes: usize) -> f64 {
    bytes as f64 / (1 << 20) as f64
}

/// Refused before any engine starts, with the present size and the limit.
fn check_size(bytes: usize) -> Result<(), ScriptError> {
    if bytes <= MAX_CODE_BYTES {
        return Ok(());
    }
    Err(ScriptError::new(
        "ScriptSize",
        format!(
            "Script code of this instance would be {:.1} MiB; the limit is {} MiB",
            mib(bytes),
            MAX_CODE_BYTES >> 20
        ),
    ))
}

fn out_of_memory(bytes: usize, limits: Limits) -> ScriptError {
    ScriptError::new(
        "ScriptMemory",
        format!(
            "The script engine ran out of memory loading {:.1} MiB of code; its limit is {} MiB of memory",
            mib(bytes),
            limits.memory_bytes >> 20
        ),
    )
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
    loaded(start(registry, budget, None)?)
}

/// [`load`] before the request takes the database lock. It takes no slot: the
/// caller's turn bounds these workers, and waiting for it holds no lock.
pub(crate) fn load_ahead(
    registry: &Registry,
    budget: Budget,
    turn: SemaphorePermit<'static>,
) -> Result<Option<WorkerLease>, ScriptError> {
    loaded(start(registry, budget, Some(turn))?)
}

fn loaded(
    started: Option<(WorkerLease, Vec<LoadError>)>,
) -> Result<Option<WorkerLease>, ScriptError> {
    match started {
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
    turn: Option<SemaphorePermit<'static>>,
) -> Result<Option<(WorkerLease, Vec<LoadError>)>, ScriptError> {
    let cache = registry.script_cache();
    // The check compiles everything, and its registry is used once.
    let check = budget == Budget::Publication;
    let prepare = || prepare(registry, check);
    let program = if check {
        prepare()?
    } else {
        cache.program.get_or_init(prepare).clone()?
    };
    let Some(program) = program else {
        return Ok(None);
    };
    let slot = match budget {
        _ if turn.is_some() => None,
        Budget::Publication => Some(Slot::wait(&CHECKS, 1)?),
        _ => Some(Slot::acquire(budget.is_action())?),
    };
    let command = command()?;
    let keeps = !check && program.load_bytes() >= SPARE_FROM_BYTES;
    let ready = if keeps { cache.take() } else { None };
    let (worker, errors) = match ready {
        Some(mut worker) => {
            worker.set_wall_ms(budget.wall_ms());
            (worker, Vec::new())
        }
        None => spawn(&command, program.clone(), budget)?,
    };
    if keeps {
        // Only here: with less code every write loads its own worker, and what a
        // script registers may differ from one load to the next.
        cache.learn(&worker, &errors);
        ScriptCache::fill(cache, command, program);
    }
    Ok(Some((
        WorkerLease {
            worker,
            _slot: slot,
            _turn: turn,
        },
        errors,
    )))
}

fn command() -> Result<WorkerCommand, ScriptError> {
    Ok(WorkerCommand {
        program: worker_program()?,
        args: vec!["--js-worker".into()],
        time_zone: None,
    })
}

/// Loads the ready workers of a revision that keeps them before a request asks:
/// after a publication and at server start. It returns at once.
pub(crate) fn warm(registry: &Arc<Registry>) {
    let scripts: usize = registry
        .sources()
        .iter()
        .filter(|artifact| {
            matches!(
                artifact.get("kind").and_then(serde_json::Value::as_str),
                Some("script" | "scriptExtension")
            )
        })
        .filter_map(|artifact| artifact.get("code")?.as_str())
        .map(str::len)
        .sum();
    if scripts < SPARE_FROM_BYTES {
        return;
    }
    let registry = registry.clone();
    std::thread::spawn(move || {
        let cache = registry.script_cache();
        let program = cache.program.get_or_init(|| prepare(&registry, false));
        if let (Ok(Some(program)), Ok(command)) = (program.clone(), command()) {
            ScriptCache::fill(cache, command, program);
        }
    });
}

fn prepare(registry: &Registry, check: bool) -> Result<Option<Arc<Prepared>>, ScriptError> {
    let program = program(registry)?;
    let code: usize = program
        .scripts
        .iter()
        .chain(program.functions.iter().flat_map(|f| f.extensions.iter()))
        .map(|script| script.code.len())
        .chain(program.functions.iter().map(|function| function.code.len()))
        .sum();
    if code == 0 {
        return Ok(None);
    }
    check_size(code)?;
    let prepared = if check {
        Prepared::to_check(&program)
    } else {
        Prepared::to_serve(&program)
    };
    check_wire(code, prepared.wire_bytes())?;
    Ok(Some(Arc::new(prepared)))
}

/// Refused like [`check_size`]: the engine takes the program only up to
/// [`LOAD_BYTES`], and no second try changes that.
fn check_wire(code: usize, wire: usize) -> Result<(), ScriptError> {
    if wire <= LOAD_BYTES {
        return Ok(());
    }
    Err(ScriptError::new(
        "ScriptSize",
        format!(
            "Script code of this instance is {:.1} MiB, but the script engine would receive it \
             as {:.1} MiB; the limit is {} MiB. A control character such as a vertical tab counts \
             as six bytes",
            mib(code),
            mib(wire),
            LOAD_BYTES >> 20
        ),
    ))
}

fn spawn(
    command: &WorkerCommand,
    program: Arc<Prepared>,
    budget: Budget,
) -> Result<(Worker, Vec<LoadError>), ScriptError> {
    let limits = limits(&program, budget);
    let bytes = program.code_bytes();
    let (worker, errors) = Worker::start_prepared(command, program, limits).map_err(|error| {
        match error.name.as_str() {
            // The code itself ran too long while it loaded.
            "Timeout" => ScriptError::new("Timeout", "Scripts did not finish loading in time"),
            _ if error.message.contains("out of memory") || error.message.contains("SIGABRT") => {
                out_of_memory(bytes, limits)
            }
            _ => load_failed(),
        }
    })?;
    // The engine names one script when it cannot hold the program.
    if errors.iter().any(|e| e.error.contains("out of memory")) {
        return Err(out_of_memory(bytes, limits));
    }
    Ok((worker, errors))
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

/// The `kind` of a refusal that no one script is to blame for.
pub(crate) const TOO_LARGE: &str = "size";
pub(crate) const OUT_OF_MEMORY: &str = "memory";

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
    let refused = |kind: &str, error: String| {
        PublicationError::Refused(vec![LoadError {
            kind: kind.into(),
            name: String::new(),
            error,
        }])
    };
    match start(registry, Budget::Publication, None) {
        Ok(Some((_, errors))) if !errors.is_empty() => Err(PublicationError::Refused(errors)),
        Ok(_) => Ok(()),
        Err(error) => Err(match error.name.as_str() {
            "Timeout" => refused("script", error.message),
            "ScriptSize" => refused(TOO_LARGE, error.message),
            "ScriptMemory" => refused(OUT_OF_MEMORY, error.message),
            _ => PublicationError::Unavailable,
        }),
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
    fn code_above_the_limit_is_refused_with_its_size_and_the_limit() {
        let code = format!("/*{}*/", "x".repeat(super::MAX_CODE_BYTES + (1 << 19)));
        let registry = crate::meta::build_registry(&[
            serde_json::json!({"kind":"app","name":"sales","models":[{"name":"Base","layer":"DEV"}]}),
            serde_json::json!({"kind":"script","name":"SALES_Rules","app":"sales","model":"Base",
                "layer":"DEV","code":code}),
        ])
        .unwrap();
        let Err(super::PublicationError::Refused(errors)) = super::validate_publication(&registry)
        else {
            panic!("too much code");
        };
        assert_eq!(errors[0].kind, super::TOO_LARGE);
        assert_eq!(
            errors[0].error,
            "Script code of this instance would be 100.5 MiB; the limit is 100 MiB"
        );
    }

    #[test]
    fn code_too_large_to_send_is_refused_with_its_size_and_the_limit() {
        // JSON writes a vertical tab as six bytes.
        let code = "\u{b}".repeat(44 << 20);
        let registry = crate::meta::build_registry(&[
            serde_json::json!({"kind":"app","name":"sales","models":[{"name":"Base","layer":"DEV"}]}),
            serde_json::json!({"kind":"script","name":"SALES_Rules","app":"sales","model":"Base",
                "layer":"DEV","code":code}),
        ])
        .unwrap();
        let Err(super::PublicationError::Refused(errors)) = super::validate_publication(&registry)
        else {
            panic!("too much to send");
        };
        assert_eq!(errors[0].kind, super::TOO_LARGE);
        assert_eq!(
            errors[0].error,
            "Script code of this instance is 44.0 MiB, but the script engine would receive it as \
             264.0 MiB; the limit is 256 MiB. A control character such as a vertical tab counts \
             as six bytes"
        );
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
