use crate::meta::Registry;
use formalys_js::{Limits, Program, ScriptError, Worker, WorkerCommand};
use serde_json::Value;

pub(super) fn program(registry: &Registry) -> Result<Program, ScriptError> {
    let mut artifacts = Vec::new();
    for kind in ["script", "function"] {
        let names: Vec<&str> = if kind == "script" {
            registry
                .all_scripts()
                .into_iter()
                .map(|script| script.name.as_str())
                .collect()
        } else {
            registry
                .all_functions()
                .into_iter()
                .map(|function| function.name.as_str())
                .collect()
        };
        for name in names {
            artifacts.extend(registry.customization_layers(kind, name));
        }
    }
    let tables = registry
        .all_tables()
        .into_iter()
        .map(serde_json::to_value)
        .collect::<Result<Vec<Value>, _>>()
        .map_err(|_| load_failed())?;
    let mut program = Program::new(tables, &artifacts).map_err(|_| load_failed())?;
    program.authorize_create = true;
    Ok(program)
}

pub(super) fn load(registry: &Registry) -> Result<Option<Worker>, ScriptError> {
    let program = program(registry)?;
    if program.scripts.is_empty() && program.functions.is_empty() {
        return Ok(None);
    }
    let command = WorkerCommand {
        program: std::env::current_exe().map_err(|_| load_failed())?,
        args: vec!["--js-worker".into()],
        time_zone: None,
    };
    let (worker, errors) = Worker::spawn(&command, &program, Limits::default())?;
    if let Some(error) = errors.first() {
        return Err(ScriptError::new(
            "ScriptLoadError",
            format!("{} '{}': {}", error.kind, error.name, error.error),
        ));
    }
    Ok(Some(worker))
}

fn load_failed() -> ScriptError {
    ScriptError::new("ScriptLoadError", "The script program could not be loaded")
}
