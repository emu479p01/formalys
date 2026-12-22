use crate::meta::Registry;
use formalys_js::{Limits, Program, ScriptError, Worker, WorkerCommand};
use std::{
    ops::{Deref, DerefMut},
    sync::atomic::{AtomicUsize, Ordering},
};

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
        counter
            .try_update(Ordering::AcqRel, Ordering::Acquire, |active| {
                (active < limit).then_some(active + 1)
            })
            .map_err(|_| ScriptError::new("WorkerBusy", "Script workers are busy"))?;
        Ok(Self(counter))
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

pub(crate) fn load(registry: &Registry, action: bool) -> Result<Option<WorkerLease>, ScriptError> {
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
    let slot = Slot::acquire(action)?;
    let executable = std::env::current_exe().map_err(|_| load_failed())?;
    // Integration test executables are in target/<profile>/deps. Cargo
    // also builds the real server binary in target/<profile>.
    let executable =
        if let Some(directory) = executable.parent().filter(|path| path.ends_with("deps")) {
            directory.with_file_name("formalys-web")
        } else {
            executable
        };
    let command = WorkerCommand {
        program: executable,
        args: vec!["--js-worker".into()],
        time_zone: None,
    };
    let limits = Limits {
        wall_ms: if action { 65_000 } else { 5_000 },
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

pub(crate) fn validate_publication(registry: &Registry) -> Result<(), crate::meta::HookRefusal> {
    load(registry, false)
        .map(drop)
        .map_err(|error| crate::meta::HookRefusal::conflict(error.message))
}

fn load_failed() -> ScriptError {
    ScriptError::new("ScriptLoadError", "The script program could not be loaded")
}
