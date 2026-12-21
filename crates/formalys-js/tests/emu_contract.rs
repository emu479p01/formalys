//! Each scenario in `fixtures/scenarios.json` must behave here as it does on
//! EmuFramework; `fixtures/emu-expected.json` holds what Emu itself answered
//! (see `oracle/emu.mts`).

mod support;

use formalys_js::{Dispatch, Limits, LoadError, Program, Worker};
use serde_json::{Value, json};
use support::{Memory, USER, command};

const SCENARIOS: &str = include_str!("fixtures/scenarios.json");
const EXPECTED: &str = include_str!("fixtures/emu-expected.json");

fn program(artifacts: &[Value]) -> Program {
    let models = artifacts[0]["models"].as_array().expect("app first");
    let resolved: Vec<Value> = artifacts
        .iter()
        .map(|artifact| {
            let mut artifact = artifact.clone();
            if let Some(model) = models.iter().find(|m| m["name"] == artifact["model"]) {
                artifact["layer"] = model["layer"].clone();
            }
            artifact
        })
        .collect();
    let tables = artifacts
        .iter()
        .filter(|a| a["kind"] == "table")
        .cloned()
        .collect();
    Program::new(tables, &resolved).expect("artifacts")
}

fn record(mut values: Value) -> Value {
    let object = values.as_object_mut().expect("record");
    object.remove("createdAt");
    object.remove("modifiedAt");
    for (alias, column) in [
        ("sys_createdBy", "createdBy"),
        ("sys_modifiedBy", "modifiedBy"),
    ] {
        object.insert(alias.into(), object[column].clone());
    }
    values
}

struct Run {
    worker: Worker,
    host: Memory,
    load: Vec<LoadError>,
}

impl Run {
    fn step(&mut self, step: &Value) -> Result<Value, String> {
        let table = step["table"].as_str().unwrap_or_default();
        let message = |e: formalys_js::ScriptError| e.message;
        match step["op"].as_str().expect("op") {
            "load" => Ok(json!(
                self.load
                    .iter()
                    .map(|e| json!({ "kind": e.kind, "name": e.name }))
                    .collect::<Vec<_>>()
            )),
            "count" => Ok(json!(self.host.count(table))),
            "insert" => self
                .insert(table, &step["values"])
                .map(record)
                .map_err(message),
            op @ ("update" | "delete" | "deleteLast") => {
                let id = step["id"].as_u64().unwrap_or(self.host.last_id);
                let mut values = self.host.row(table, id).expect("row");
                for (key, value) in step["values"].as_object().into_iter().flatten() {
                    values[key] = value.clone();
                }
                let op = if op == "update" { "update" } else { "delete" };
                let written = self
                    .host
                    .write(&mut self.worker, op, table, None, values)
                    .map_err(message)?;
                Ok(if op == "update" {
                    record(written)
                } else {
                    Value::Null
                })
            }
            "invoke" => {
                let name = step["name"].as_str().expect("name");
                let done = self
                    .worker
                    .invoke(&mut self.host, USER, name, &step["args"].to_string())
                    .map_err(message)?;
                Ok(done.value.map_or(Value::Null, |text| {
                    let value: Value = serde_json::from_str(&text).expect("json result");
                    if value.get("createdAt").is_some() {
                        record(value)
                    } else {
                        value
                    }
                }))
            }
            other => panic!("unknown step {other}"),
        }
    }

    /// `newRecord().setMany().insert()` inside one transaction, as Emu's REST
    /// insert does.
    fn insert(&mut self, table: &str, values: &Value) -> Result<Value, formalys_js::ScriptError> {
        use formalys_js::Host;
        self.host.begin()?;
        let result = self
            .worker
            .dispatch(
                &mut self.host,
                USER,
                Dispatch {
                    kind: "init",
                    event: None,
                    table,
                    handle: None,
                    values,
                },
            )
            .and_then(|values| {
                self.host
                    .write(&mut self.worker, "insert", table, None, values)
            });
        match &result {
            Ok(_) => self.host.commit()?,
            Err(_) => self.host.rollback()?,
        }
        result
    }
}

#[test]
fn scenarios_match_emu() {
    let scenarios: Value = serde_json::from_str(SCENARIOS).expect("scenarios");
    let expected: Value = serde_json::from_str(EXPECTED).expect("expected");
    let scenarios = scenarios["scenarios"].as_array().expect("list");
    let expected = expected["scenarios"].as_array().expect("list");
    assert_eq!(
        scenarios.len(),
        expected.len(),
        "regenerate emu-expected.json"
    );

    let mut differences = Vec::new();
    for (scenario, expected) in scenarios.iter().zip(expected) {
        let name = scenario["name"].as_str().expect("name");
        assert_eq!(expected["name"], name, "regenerate emu-expected.json");
        let program = program(scenario["artifacts"].as_array().expect("artifacts"));
        let (worker, mut load) =
            Worker::spawn(&command(), &program, Limits::default()).expect(name);
        // Emu lists script errors in execution order, then function errors.
        load.sort_by_key(|e| e.kind != "script");
        let mut run = Run {
            worker,
            host: Memory::new(&program.tables),
            load,
        };
        let steps = scenario["steps"].as_array().expect("steps");
        let wanted = expected["steps"].as_array().expect("steps");
        assert_eq!(steps.len(), wanted.len(), "{name}");
        for (index, (step, wanted)) in steps.iter().zip(wanted).enumerate() {
            let got = match run.step(step) {
                Ok(value) => json!({ "ok": value }),
                Err(message) => json!({ "error": message }),
            };
            if &got != wanted {
                differences.push(format!("{name} #{index}\n  emu: {wanted}\n  got: {got}"));
            }
            assert_eq!(
                run.host.depth(),
                0,
                "{name} #{index}: transaction left open"
            );
        }
    }
    assert!(differences.is_empty(), "\n{}", differences.join("\n"));
}
