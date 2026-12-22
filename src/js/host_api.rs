use crate::data::{DataError, DataPolicy, Engine, FieldEncryption, nested};
use crate::meta::Registry;
use formalys_js::{Host, ScriptError, Worker};
use rusqlite::Connection;
use serde_json::{Value, json};

/// Database access bound to one actor and registry snapshot. RPC frames supply
/// operands only and are never used to construct a policy or a SQL statement.
pub struct DataHost<'a> {
    pub db: &'a Connection,
    pub registry: &'a Registry,
    pub policy: &'a DataPolicy<'a>,
    pub crypto: &'a FieldEncryption,
    level: u32,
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
            level: 0,
        }
    }

    fn savepoint(&mut self, rollback: bool) -> Result<(), ScriptError> {
        if self.level == 0 {
            return Err(ScriptError::new(
                "ProtocolError",
                "No script transaction is open",
            ));
        }
        let name = format!("js_tts_{}", self.level);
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
            .execute_batch(&format!("SAVEPOINT js_tts_{level}"))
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

    fn call(
        &mut self,
        _worker: &mut Worker,
        op: &str,
        params: Value,
    ) -> Result<Value, ScriptError> {
        let engine = Engine::new(self.db, self.registry, self.policy, self.crypto);
        match op {
            "query" | "count" | "existsBeyond" => engine.script_query(op, params),
            "insert" | "update" | "delete" => nested(self.db, |_| write(&engine, op, params)),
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

fn write(engine: &Engine<'_>, op: &str, params: Value) -> Result<Value, DataError> {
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
    if op == "insert" {
        return engine
            .create(table, &Value::Object(values))
            .map(|record| json!({"values": record}));
    }
    let id = values
        .get("id")
        .and_then(Value::as_i64)
        .ok_or(DataError::NotFound)?;
    if op == "delete" {
        engine.delete(table, id)?;
        return Ok(json!({"values": {}}));
    }

    let original = engine.get(table, id)?;
    values.retain(|key, value| key == "sys_version" || original.get(key) != Some(value));
    engine
        .update(table, id, &Value::Object(values))
        .map(|record| json!({"values": record}))
}

fn database_error(_: rusqlite::Error) -> ScriptError {
    ScriptError::new("DataError", DataError::Internal.message())
}

pub(super) fn script_data_error(error: DataError) -> ScriptError {
    let kind = match error {
        DataError::Forbidden | DataError::NotFound => "SecurityError",
        DataError::Invalid(_) | DataError::BadRequest(_) | DataError::Conflict(_) => {
            "ValidationError"
        }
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
