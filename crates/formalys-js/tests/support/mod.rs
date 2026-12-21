//! In-memory [`Host`] for tests. The record pipeline follows EmuFramework's
//! `DataContext` (`packages/core/src/data/context.ts`); the product pipeline
//! belongs to the data layer.

// Each test binary uses a different part of these helpers.
#![allow(dead_code)]

use formalys_js::{Dispatch, Host, ScriptError, Worker, WorkerCommand};
use serde_json::{Map, Value, json};

pub const USER: &str = "tester";

pub fn command() -> WorkerCommand {
    WorkerCommand {
        program: env!("CARGO_BIN_EXE_formalys-js-worker").into(),
        args: Vec::new(),
        time_zone: Some("Asia/Bangkok".into()),
    }
}

type Row = Map<String, Value>;

#[derive(Clone, Default)]
struct Data {
    rows: Vec<(String, Row)>,
    next_id: Vec<(String, u64)>,
}

#[derive(Default)]
pub struct Memory {
    pub tables: Vec<Value>,
    data: Data,
    saved: Vec<Data>,
    pub last_id: u64,
    pub services: Vec<(String, Value)>,
    /// A table the caller may not read.
    pub denied: Option<String>,
}

fn invalid(message: String) -> ScriptError {
    ScriptError::new("ValidationError", message)
}

fn order(a: &Value, b: &Value) -> std::cmp::Ordering {
    match (a.as_f64(), b.as_f64()) {
        (Some(a), Some(b)) => a.total_cmp(&b),
        _ => a.as_str().cmp(&b.as_str()),
    }
}

impl Memory {
    pub fn new(tables: &[Value]) -> Self {
        Self {
            tables: tables.to_vec(),
            ..Self::default()
        }
    }

    pub fn depth(&self) -> usize {
        self.saved.len()
    }

    pub fn count(&self, table: &str) -> usize {
        self.data.rows.iter().filter(|(t, _)| t == table).count()
    }

    pub fn row(&self, table: &str, id: u64) -> Option<Value> {
        self.index(table, id)
            .map(|i| Value::Object(self.data.rows[i].1.clone()))
    }

    fn index(&self, table: &str, id: u64) -> Option<usize> {
        self.data
            .rows
            .iter()
            .position(|(t, row)| t == table && row.get("id") == Some(&json!(id)))
    }

    fn fields(&self, table: &str) -> Vec<Value> {
        self.tables
            .iter()
            .find(|t| t["name"] == table)
            .and_then(|t| t["fields"].as_array().cloned())
            .unwrap_or_default()
    }

    fn transaction<T>(
        &mut self,
        work: impl FnOnce(&mut Self) -> Result<T, ScriptError>,
    ) -> Result<T, ScriptError> {
        self.begin()?;
        let result = work(self);
        match result {
            Ok(value) => self.commit().map(|()| value),
            Err(error) => {
                self.rollback()?;
                Err(error)
            }
        }
    }

    /// One hook or event round; the record values may come back changed.
    fn run(
        &mut self,
        worker: &mut Worker,
        (kind, event): (&str, Option<&str>),
        table: &str,
        handle: Option<u64>,
        values: &mut Value,
    ) -> Result<(), ScriptError> {
        *values = worker.dispatch(
            self,
            USER,
            Dispatch {
                kind,
                event,
                table,
                handle,
                values,
            },
        )?;
        Ok(())
    }

    /// Insert, update or delete as the product data layer would.
    pub fn write(
        &mut self,
        worker: &mut Worker,
        op: &str,
        table: &str,
        handle: Option<u64>,
        mut values: Value,
    ) -> Result<Value, ScriptError> {
        self.transaction(|host| {
            if op != "delete" {
                for field in host.fields(table) {
                    let value = &values[field["name"].as_str().unwrap_or_default()];
                    if field["mandatory"] == true && (value.is_null() || value == "") {
                        return Err(invalid(format!(
                            "{table}.{} is mandatory",
                            field["name"].as_str().unwrap_or_default()
                        )));
                    }
                }
            }
            let (checks, before, after): (&[(&str, Option<&str>)], _, _) = match op {
                "insert" => (
                    &[("event", Some("onValidating")), ("validateWrite", None)],
                    "onInserting",
                    "onInserted",
                ),
                "update" => (
                    &[("event", Some("onValidating")), ("validateWrite", None)],
                    "onUpdating",
                    "onUpdated",
                ),
                _ => (&[("validateDelete", None)], "onDeleting", "onDeleted"),
            };
            for check in checks {
                host.run(worker, *check, table, handle, &mut values)?;
            }
            host.run(worker, ("event", Some(before)), table, handle, &mut values)?;
            let mut row = values.as_object().cloned().unwrap_or_default();
            match op {
                "insert" => {
                    let next = match host.data.next_id.iter_mut().find(|(t, _)| t == table) {
                        Some((_, next)) => next,
                        None => {
                            host.data.next_id.push((table.into(), 0));
                            &mut host.data.next_id.last_mut().expect("just added").1
                        }
                    };
                    *next += 1;
                    host.last_id = *next;
                    row.insert("id".into(), json!(*next));
                    for key in ["createdBy", "modifiedBy"] {
                        row.insert(key.into(), json!(USER));
                    }
                    for key in ["createdAt", "modifiedAt"] {
                        row.insert(key.into(), json!("2026-01-01T00:00:00.000Z"));
                    }
                    host.data.rows.push((table.into(), row.clone()));
                }
                _ => {
                    let id = row.get("id").and_then(Value::as_u64).unwrap_or(0);
                    let index = host
                        .index(table, id)
                        .ok_or_else(|| invalid(format!("{table}: record {id} no longer exists")))?;
                    if op == "update" {
                        host.data.rows[index].1 = row.clone();
                    } else {
                        host.data.rows.remove(index);
                    }
                }
            }
            values = Value::Object(row);
            host.run(worker, ("event", Some(after)), table, handle, &mut values)?;
            Ok(values.clone())
        })
    }

    fn select(&self, spec: &Value) -> Vec<Row> {
        let table = spec["table"].as_str().unwrap_or_default();
        let mut rows: Vec<Row> = self
            .data
            .rows
            .iter()
            .filter(|(t, _)| t == table)
            .map(|(_, row)| row.clone())
            .filter(|row| {
                spec["conditions"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .all(|c| {
                        let value = &row
                            .get(c["field"].as_str().unwrap_or_default())
                            .cloned()
                            .unwrap_or(Value::Null);
                        match c["op"].as_str() {
                            Some("=") => order(value, &c["value"]).is_eq(),
                            Some("IN") => c["value"]
                                .as_array()
                                .is_some_and(|list| list.contains(value)),
                            other => panic!("operator {other:?} is not used by the tests"),
                        }
                    })
            })
            .collect();
        for by in spec["order"].as_array().into_iter().flatten().rev() {
            let field = by["field"].as_str().unwrap_or_default();
            rows.sort_by(|a, b| {
                let null = Value::Null;
                let found = order(a.get(field).unwrap_or(&null), b.get(field).unwrap_or(&null));
                if by["dir"] == "desc" {
                    found.reverse()
                } else {
                    found
                }
            });
        }
        rows
    }
}

impl Host for Memory {
    fn begin(&mut self) -> Result<(), ScriptError> {
        self.saved.push(self.data.clone());
        Ok(())
    }

    fn commit(&mut self) -> Result<(), ScriptError> {
        self.saved.pop().expect("open transaction");
        Ok(())
    }

    fn rollback(&mut self) -> Result<(), ScriptError> {
        self.data = self.saved.pop().expect("open transaction");
        Ok(())
    }

    fn call(&mut self, worker: &mut Worker, op: &str, params: Value) -> Result<Value, ScriptError> {
        match op {
            "insert" | "update" | "delete" => {
                let table = params["table"].as_str().unwrap_or_default().to_owned();
                let values = self.write(
                    worker,
                    op,
                    &table,
                    params["handle"].as_u64(),
                    params["values"].clone(),
                )?;
                Ok(json!({ "values": values }))
            }
            "query" => {
                let offset = params["offset"].as_u64().unwrap_or(0) as usize;
                let limit = params["limit"].as_u64().unwrap_or(u64::MAX) as usize;
                Ok(json!(
                    self.select(&params)
                        .into_iter()
                        .skip(offset)
                        .take(limit)
                        .collect::<Vec<_>>()
                ))
            }
            "count" => {
                let table = params["table"].as_str().unwrap_or_default();
                if self.denied.as_deref() == Some(table) {
                    let message = format!("Access denied: read on '{table}'");
                    return Err(ScriptError::new("SecurityError", message));
                }
                Ok(json!(self.select(&params).len()))
            }
            "existsBeyond" => Ok(json!(
                self.select(&params).len() > params["cap"].as_u64().unwrap_or(0) as usize
            )),
            "http" => {
                self.services.push((op.into(), params.clone()));
                Ok(
                    json!({ "status": 200, "ok": true, "headers": {}, "text": "",
                           "json": { "url": params["url"] } }),
                )
            }
            "email" => {
                self.services.push((op.into(), params));
                Ok(json!({ "messageId": "message-1", "accepted": [], "rejected": [] }))
            }
            _ => Err(invalid(format!("unexpected operation {op}"))),
        }
    }
}
