use crate::data::secrets::SecretScope;
use crate::data::{DataError, DataOp, DataPolicy, Engine, FieldEncryption, nested};
use crate::meta::Registry;
use formalys_js::{Host, ScriptError, Worker};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicU64, Ordering};

use super::hooks::HookTarget;

static SAVEPOINT_ID: AtomicU64 = AtomicU64::new(1);

/// Database access bound to one actor and registry snapshot. RPC frames supply
/// operands only and are never used to construct a policy or a SQL statement.
pub struct DataHost<'a> {
    pub db: &'a Connection,
    pub registry: &'a Registry,
    pub policy: &'a DataPolicy<'a>,
    pub crypto: &'a FieldEncryption,
    /// Named encrypted fields of the calling function. None for hooks and scripts.
    pub secrets: Option<&'a SecretScope<'a>>,
    level: u32,
    savepoint_id: u64,
}

impl<'a> DataHost<'a> {
    pub fn new(
        db: &'a Connection,
        registry: &'a Registry,
        policy: &'a DataPolicy<'a>,
        crypto: &'a FieldEncryption,
    ) -> Self {
        Self {
            db,
            registry,
            policy,
            crypto,
            secrets: None,
            level: 0,
            savepoint_id: SAVEPOINT_ID.fetch_add(1, Ordering::Relaxed),
        }
    }

    /// Binds the encrypted fields one function call may use.
    pub fn with_secrets(mut self, secrets: &'a SecretScope<'a>) -> Self {
        self.secrets = Some(secrets);
        self
    }

    fn savepoint(&mut self, rollback: bool) -> Result<(), ScriptError> {
        if self.level == 0 {
            return Err(ScriptError::new(
                "ProtocolError",
                "No script transaction is open",
            ));
        }
        let name = format!("js_{}_{}", self.savepoint_id, self.level);
        if rollback {
            self.db
                .execute_batch(&format!("ROLLBACK TO {name}"))
                .map_err(database_error)?;
        }
        self.db
            .execute_batch(&format!("RELEASE {name}"))
            .map_err(database_error)?;
        self.level -= 1;
        Ok(())
    }
}

impl Host for DataHost<'_> {
    fn begin(&mut self) -> Result<(), ScriptError> {
        let level = self.level + 1;
        self.db
            .execute_batch(&format!("SAVEPOINT js_{}_{level}", self.savepoint_id))
            .map_err(database_error)?;
        self.level = level;
        Ok(())
    }

    fn commit(&mut self) -> Result<(), ScriptError> {
        self.savepoint(false)
    }

    fn rollback(&mut self) -> Result<(), ScriptError> {
        self.savepoint(true)
    }

    fn call(&mut self, worker: &mut Worker, op: &str, params: Value) -> Result<Value, ScriptError> {
        let mut engine = Engine::new(self.db, self.registry, self.policy, self.crypto);
        if matches!(op, "query" | "count" | "existsBeyond") {
            return engine
                .script_query(op, params, self.secrets)
                .map_err(script_data_error);
        }
        if matches!(op, "insert" | "update")
            && let Some(refusal) =
                refuse_unnamed_secret(self.registry, self.policy, self.secrets, &params)
        {
            return Err(refusal);
        }
        let target = params
            .get("handle")
            .and_then(Value::as_u64)
            .and_then(|handle| {
                Some(HookTarget {
                    table: params.get("table")?.as_str()?,
                    id: params
                        .get("values")
                        .and_then(|values| values.get("id"))
                        .and_then(Value::as_i64),
                    handle,
                })
            });
        engine.script_hooks.bind(worker, target);
        match op {
            "authorizeRead" | "authorizeCreate" => params
                .get("table")
                .and_then(Value::as_str)
                .ok_or(DataError::Forbidden)
                .and_then(|table| {
                    engine.enter(
                        table,
                        if op == "authorizeRead" {
                            DataOp::Read
                        } else {
                            DataOp::Create
                        },
                    )
                })
                .map(|_| Value::Null),
            "insert" | "update" | "delete" => {
                nested(self.db, |_| write(&engine, op, &params, self.secrets))
            }
            _ => {
                return Err(ScriptError::new(
                    "ScriptUnsupportedError",
                    "Service unavailable",
                ));
            }
        }
        .map_err(script_data_error)
    }
}

impl Drop for DataHost<'_> {
    fn drop(&mut self) {
        while self.level > 0 {
            if self.savepoint(true).is_err() {
                break;
            }
        }
    }
}

/// A write that carries a non-null encrypted value for a field the function was
/// not named for is refused before any row is touched. The owner is told which
/// field is missing; everyone else gets the same answer as for a denied write.
fn refuse_unnamed_secret(
    registry: &Registry,
    policy: &DataPolicy<'_>,
    secrets: Option<&SecretScope<'_>>,
    params: &Value,
) -> Option<ScriptError> {
    let table = params.get("table")?.as_str()?;
    let meta = registry.table(table)?;
    let values = params.get("values")?.as_object()?;
    for field in meta.fields.iter().filter(|field| field.is_encrypted()) {
        let present = values
            .get(&field.name)
            .is_some_and(|value| !value.is_null());
        if !present || secrets.is_some_and(|scope| scope.allows(table, &field.name)) {
            continue;
        }
        return Some(match secrets {
            Some(scope) if policy.owner => ScriptError::new(
                "SecurityError",
                format!(
                    "Encrypted field '{table}.{}' is not named for function '{}'",
                    field.name, scope.function
                ),
            ),
            _ => ScriptError::new("SecurityError", "Access denied"),
        });
    }
    None
}

fn write(
    engine: &Engine<'_>,
    op: &str,
    params: &Value,
    secrets: Option<&SecretScope<'_>>,
) -> Result<Value, DataError> {
    let table = params
        .get("table")
        .and_then(Value::as_str)
        .ok_or(DataError::Forbidden)?;
    let mut values = params
        .get("values")
        .and_then(Value::as_object)
        .cloned()
        .ok_or_else(|| DataError::Invalid("Record values must be an object".into()))?;
    // The record RPC is for one record. Header and line changes must go through
    // their own policy-checked calls and receive their own worker handles.
    values.remove(crate::data::LINES_KEY);
    let permission = match op {
        "insert" => DataOp::Create,
        "update" => DataOp::Update,
        _ => DataOp::Delete,
    };
    let metadata = engine.enter(table, permission)?;
    for field in metadata.fields.iter().filter(|field| field.is_encrypted()) {
        // Named fields keep their value. Other encrypted fields are never written by a
        // function; any non-null value for them was refused before this point.
        if secrets.is_some_and(|scope| scope.allows(table, &field.name)) {
            continue;
        }
        values.remove(&field.name);
    }
    if op == "insert" {
        return engine
            .script_insert(table, &Value::Object(values))
            .map(|record| json!({"values": without_encrypted(metadata, record)}));
    }
    let id = values
        .get("id")
        .and_then(Value::as_i64)
        .ok_or(DataError::NotFound)?;
    if op == "delete" {
        engine.delete(table, id)?;
        return Ok(json!({"values": {}}));
    }

    // Only what the script set since it loaded or saved the record.
    let changed = params.get("changed").and_then(Value::as_array);
    let original = engine.get(table, id)?;
    values.retain(|key, value| {
        key == "sys_version"
            || (changed.is_none_or(|list| list.iter().any(|name| name.as_str() == Some(key)))
                && original.get(key) != Some(value))
    });
    engine
        .script_update(table, id, &Value::Object(values))
        .map(|record| json!({"values": without_encrypted(metadata, record)}))
}

fn without_encrypted(
    metadata: &crate::meta::TableMeta,
    mut record: crate::data::Record,
) -> crate::data::Record {
    for field in &metadata.fields {
        if field.is_encrypted() {
            record.remove(&field.name);
        }
    }
    record
}

fn database_error(_: rusqlite::Error) -> ScriptError {
    ScriptError::new("DataError", DataError::Internal.message())
}

pub(super) fn script_data_error(error: DataError) -> ScriptError {
    let kind = match error {
        DataError::Forbidden | DataError::NotFound => "SecurityError",
        DataError::Invalid(_)
        | DataError::BadRequest(_)
        | DataError::Conflict(_)
        | DataError::License(_) => "ValidationError",
        DataError::Internal | DataError::Key(_) => "DataError",
    };
    let message = if matches!(error, DataError::Forbidden | DataError::NotFound) {
        "Access denied"
    } else if matches!(error, DataError::Key(_)) {
        DataError::Internal.message()
    } else {
        error.message()
    };
    ScriptError::new(kind, message)
}
