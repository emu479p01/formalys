//! Record read and write path. Encrypted values never enter history or errors.
use super::crypto::{ENCRYPTED_FIELD_MASK, FieldEncryption};
use super::files::{self, DbFiles};
use super::grants::{DataOp, DataPolicy};
use super::hooks::{DataEvent, EventBus, FileRefs, NoEvents, NoHooks, TableHooks};
use crate::access::Decision;
use crate::meta::{FieldMeta, Registry, TableMeta, is_system_field};
use rusqlite::{Connection, params};
use serde_json::{Map, Value, json};
use std::collections::HashSet;
use std::path::Path;

#[derive(Debug)]
pub enum DataError {
    Forbidden,
    NotFound,
    Conflict(String),
    Invalid(String),
    Internal,
    Key(String),
    BadRequest(String),
    /// A licence makes the app read-only.
    License(String),
}

impl DataError {
    pub fn message(&self) -> &str {
        match self {
            Self::Forbidden => "Access denied",
            Self::License(message) => message,
            Self::NotFound => "Not found",
            Self::Conflict(message) | Self::Invalid(message) => message,
            Self::Internal => "The server could not complete the request",
            Self::Key(message) | Self::BadRequest(message) => message,
        }
    }
}

pub type Record = Map<String, Value>;

/// Who names the values of a save. A script may set read-only fields; a client may not.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Writer {
    Client,
    Script,
}

/// Whether `table.field` is open.
pub(crate) type FieldOpen<'a> = dyn Fn(&str, &str) -> bool + 'a;

pub struct Engine<'a> {
    pub db: &'a Connection,
    pub registry: &'a Registry,
    pub policy: &'a DataPolicy<'a>,
    pub crypto: &'a FieldEncryption,
    pub hooks: &'a dyn TableHooks,
    pub(crate) script_hooks: crate::js::hooks::ScriptHooks<'a>,
    pub events: &'a dyn EventBus,
    pub files: &'a dyn FileRefs,
    /// Set for a save made for the AI: whether `table.field` is open to it. A lookup filter or
    /// copy rule then runs only over open data. Ordinary saves leave it unset.
    pub(crate) reference_gate: Option<&'a FieldOpen<'a>>,
}

impl<'a> Engine<'a> {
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
            hooks: &NoHooks,
            events: &NoEvents,
            script_hooks: crate::js::hooks::ScriptHooks::new(db, registry, policy, crypto),
            files: &DbFiles,
            reference_gate: None,
        }
    }

    fn table(&self, name: &str) -> Result<&TableMeta, DataError> {
        if name.starts_with("FW_") {
            return Err(DataError::NotFound);
        }
        self.registry.table(name).ok_or(DataError::NotFound)
    }

    /// One gate for every data entry. Unknown tables and refused tables both
    /// become Forbidden so the HTTP layer cannot tell them apart. Query text
    /// is not inspected until this returns.
    pub(crate) fn enter(&self, table: &str, op: DataOp) -> Result<&TableMeta, DataError> {
        let meta = self
            .registry
            .table(table)
            .filter(|_| !table.starts_with("FW_"));
        if let Some(meta) = meta
            && self
                .policy
                .decide(self.db, self.owning_app(table), table, op)
                != Decision::Deny
        {
            // Only a caller who may write learns why the app is read-only.
            if op != DataOp::Read
                && let Err(error) = crate::meta::assert_app_writable(
                    self.db,
                    &self.registry.loaded_apps(),
                    meta.app.as_deref(),
                    crate::meta::license::now_ms(),
                )
            {
                self.audit(table, op, "denied")?;
                return Err(DataError::License(error.message));
            }
            return Ok(meta);
        }
        self.audit(table, op, "denied")?;
        Err(DataError::Forbidden)
    }

    fn owning_app(&self, table: &str) -> &str {
        self.registry
            .table(table)
            .and_then(|meta| meta.app.as_deref())
            .unwrap_or("")
    }

    fn require_write_tx(&self) -> Result<(), DataError> {
        if self.db.is_autocommit() {
            return Err(DataError::Internal);
        }
        Ok(())
    }

    fn finish_audit(&self, table: &str, op: DataOp) -> Result<(), DataError> {
        if self.policy.owner {
            self.audit(table, op, "success")?;
        }
        Ok(())
    }

    fn audit(&self, table: &str, op: DataOp, outcome: &str) -> Result<(), DataError> {
        let operation = match op {
            DataOp::Read => "data.read",
            DataOp::Create => "data.create",
            DataOp::Update => "data.update",
            DataOp::Delete => "data.delete",
        };
        let (app, operation) = if outcome == "denied" {
            ("", operation.to_string())
        } else {
            (self.owning_app(table), format!("{operation}:{table}"))
        };
        crate::access::record_audit(
            self.db,
            Some(self.policy.account_id),
            self.policy.via,
            app,
            &operation,
            outcome,
        )
        .map_err(|_| DataError::Internal)?;
        Ok(())
    }

    /// Parses a record id from a route after the table gate, so a refused
    /// caller with a malformed id is denied and audited like any other.
    pub fn route_id(&self, table: &str, op: DataOp, raw: &str) -> Result<i64, DataError> {
        self.enter(table, op)?;
        raw.parse().map_err(|_| DataError::NotFound)
    }

    pub fn get(&self, table: &str, id: i64) -> Result<Record, DataError> {
        let meta = self.enter(table, DataOp::Read)?;
        let record = self.load_plain(meta, id)?.ok_or(DataError::NotFound)?;
        self.assert_row_scope(meta, &record)?;
        let public = self.public(meta, record)?;
        self.finish_audit(table, DataOp::Read)?;
        Ok(public)
    }

    /// Checks proposed values without running hooks or scripts and returns them coerced.
    /// Only `fields` take part, so no message names another field. `original` is the current
    /// record of an update. Reference targets are not read here; the save checks them.
    pub fn check_values(
        &self,
        table: &str,
        fields: &[String],
        values: &Map<String, Value>,
        original: Option<&Record>,
    ) -> Result<Record, DataError> {
        let creating = original.is_none();
        let op = if creating {
            DataOp::Create
        } else {
            DataOp::Update
        };
        let meta = self.enter(table, op)?;
        let copied: HashSet<&str> = meta
            .fields
            .iter()
            .filter_map(|field| field.reference.as_ref()?.copy_fields.as_ref())
            .flatten()
            .map(|copy| copy.to.as_str())
            .collect();
        let mut narrow = meta.clone();
        narrow
            .fields
            .retain(|field| fields.contains(&field.name) && !field.is_encrypted());
        for field in &mut narrow.fields {
            // The save fills these, so a proposal cannot be asked for them.
            if !field_editable(field, creating) || copied.contains(field.name.as_str()) {
                field.mandatory = None;
            }
            field.reference = None;
        }
        let mut record = match original {
            Some(record) => record.clone(),
            None => narrow
                .fields
                .iter()
                .map(|field| {
                    let default = field.default.clone().unwrap_or(Value::Null);
                    (field.name.clone(), default)
                })
                .collect(),
        };
        self.apply_body(
            &narrow,
            &mut record,
            &Value::Object(values.clone()),
            creating,
            Writer::Client,
        )?;
        if creating {
            default_booleans(&narrow, &mut record);
        }
        self.validate_write(&narrow, &record, original)?;
        Ok(values
            .keys()
            .map(|key| {
                let value = record.get(key).cloned().unwrap_or(Value::Null);
                (key.clone(), value)
            })
            .collect())
    }

    pub fn create(&self, table: &str, body: &Value) -> Result<Record, DataError> {
        self.require_write_tx()?;
        let meta = self.enter(table, DataOp::Create)?;
        let record = self.prepare_record(meta, body, true, Writer::Client)?;
        self.persist_create(meta, record, body)
    }

    pub(crate) fn persist_create(
        &self,
        meta: &TableMeta,
        mut record: Record,
        body: &Value,
    ) -> Result<Record, DataError> {
        self.assert_row_scope(meta, &record)?;
        self.insert(meta, &mut record)?;
        self.save_lines(meta, &record, body)?;
        let public = self.saved(meta, record)?;
        self.finish_audit(&meta.name, DataOp::Create)?;
        Ok(public)
    }

    pub fn update(&self, table: &str, id: i64, body: &Value) -> Result<Record, DataError> {
        self.update_as(table, id, body, Writer::Client)
    }

    pub(crate) fn script_update(
        &self,
        table: &str,
        id: i64,
        body: &Value,
    ) -> Result<Record, DataError> {
        self.update_as(table, id, body, Writer::Script)
    }

    fn update_as(
        &self,
        table: &str,
        id: i64,
        body: &Value,
        writer: Writer,
    ) -> Result<Record, DataError> {
        self.require_write_tx()?;
        let meta = self.enter(table, DataOp::Update)?;
        if self.policy.owner {
            self.audit(table, DataOp::Update, "success")?;
        }
        let mut record = self.load_plain(meta, id)?.ok_or(DataError::NotFound)?;
        self.assert_row_scope(meta, &record)?;
        let expected = body
            .get("sys_version")
            .and_then(Value::as_i64)
            .ok_or_else(|| DataError::Conflict("Record version is required".into()))?;
        let current = record
            .get("sys_version")
            .and_then(Value::as_i64)
            .unwrap_or(1);
        // A script's record may be older than what its own call wrote since, for
        // example in an event handler. Its fields then go on top of the row.
        if expected != current
            && !(writer == Writer::Script
                && self.script_hooks.wrote_since(table, expected, &record))
        {
            return Err(DataError::Conflict(
                "Record was changed by someone else".into(),
            ));
        }
        let original = record.clone();
        self.apply_body(meta, &mut record, body, false, writer)?;
        self.apply_reference_rules(meta, &mut record)?;
        self.assert_row_scope(meta, &record)?;
        self.write_update(meta, &mut record, &original)?;
        self.save_lines(meta, &record, body)?;
        self.saved(meta, record)
    }

    /// The answer to a save: the row as stored after its events and lines.
    fn saved(&self, table: &TableMeta, record: Record) -> Result<Record, DataError> {
        let id = record.get("id").and_then(Value::as_i64).unwrap_or(0);
        let record = match self.load_plain(table, id)? {
            Some(stored) if self.assert_row_scope(table, &stored).is_ok() => stored,
            _ => record,
        };
        self.public(table, record)
    }

    pub fn delete(&self, table: &str, id: i64) -> Result<(), DataError> {
        self.require_write_tx()?;
        let meta = self.enter(table, DataOp::Delete)?;
        if self.policy.owner {
            self.audit(table, DataOp::Delete, "success")?;
        }
        let record = self.load_plain(meta, id)?.ok_or(DataError::NotFound)?;
        self.assert_row_scope(meta, &record)?;
        self.delete_record(meta, &record, &mut HashSet::new())
    }

    pub(crate) fn new_record(&self, table: &TableMeta, body: &Value) -> Result<Record, DataError> {
        self.prepare_record(table, body, true, Writer::Client)
    }

    pub(crate) fn script_insert(&self, table: &str, body: &Value) -> Result<Record, DataError> {
        self.require_write_tx()?;
        let meta = self.enter(table, DataOp::Create)?;
        let record = self.prepare_record(meta, body, false, Writer::Script)?;
        self.persist_create(meta, record, body)
    }

    fn prepare_record(
        &self,
        table: &TableMeta,
        body: &Value,
        init: bool,
        writer: Writer,
    ) -> Result<Record, DataError> {
        let mut record = Map::new();
        for field in &table.fields {
            if let Some(default) = &field.default {
                record.insert(field.name.clone(), default.clone());
            } else {
                record.insert(field.name.clone(), Value::Null);
            }
        }
        self.apply_body(table, &mut record, body, true, writer)?;
        if init {
            self.hooks.init_value(&table.name, &mut record);
            self.script_hooks
                .dispatch("init", None, &table.name, &mut record)?;
        }
        self.apply_reference_rules(table, &mut record)?;
        Ok(record)
    }

    fn apply_body(
        &self,
        table: &TableMeta,
        record: &mut Record,
        body: &Value,
        creating: bool,
        writer: Writer,
    ) -> Result<(), DataError> {
        let Some(object) = body.as_object() else {
            return Err(DataError::Invalid("Record body must be an object".into()));
        };
        for (key, value) in object {
            if key == LINES_KEY || key == "sys_version" || is_system_field(key) || key == "id" {
                continue;
            }
            let Some(field) = table.fields.iter().find(|field| field.name == *key) else {
                return Err(DataError::Invalid(format!(
                    "Table '{}' has no field '{key}'",
                    table.name
                )));
            };
            if field.is_encrypted() && value.as_str() == Some(ENCRYPTED_FIELD_MASK) {
                if creating {
                    return Err(DataError::Invalid(format!(
                        "{}.{}: configured-value mask is not a valid new secret",
                        table.name, field.name
                    )));
                }
                continue;
            }
            if field.is_encrypted() && (value.is_null() || value.as_str() == Some("")) {
                if creating {
                    record.insert(key.clone(), Value::Null);
                }
                continue;
            }
            if writer == Writer::Client && !field_editable(field, creating) {
                return Err(DataError::Invalid(format!(
                    "{}.{} cannot be edited {}",
                    table.name,
                    field.name,
                    if creating {
                        "during creation"
                    } else {
                        "after creation"
                    }
                )));
            }
            record.insert(key.clone(), coerce(field, value)?);
        }
        Ok(())
    }

    fn apply_reference_rules(
        &self,
        table: &TableMeta,
        record: &mut Record,
    ) -> Result<(), DataError> {
        for field in &table.fields {
            if field.field_type != "reference" {
                continue;
            }
            let Some(reference) = &field.reference else {
                continue;
            };
            let Some(id) = record.get(&field.name).and_then(Value::as_i64) else {
                continue;
            };
            // Checked before anything is read, so no answer depends on closed data.
            let gated = self.reference_gate.filter(|_| {
                reference.filters.iter().any(|list| !list.is_empty())
                    || reference.copy_fields.iter().any(|list| !list.is_empty())
            });
            if let Some(open) = gated
                && !rules_open(open, table, &field.name, reference)
            {
                return Err(closed_rule());
            }
            let read = self.read_reference(&reference.table, id);
            if gated.is_some() && !matches!(read, Ok((_, Some(_)))) {
                return Err(closed_rule());
            }
            let (target_meta, target) = read?;
            let Some(target) = target else {
                return Err(DataError::Invalid(format!(
                    "{}.{} references a missing record",
                    table.name, field.name
                )));
            };
            if let Some(filters) = &reference.filters {
                for filter in filters {
                    if !self.filter_matches(table, record, target_meta, &target, filter)? {
                        return Err(DataError::Invalid(format!(
                            "{}.{} does not match the lookup filter",
                            table.name, field.name
                        )));
                    }
                }
            }
            if let Some(copies) = &reference.copy_fields {
                for copy in copies {
                    if target_meta
                        .fields
                        .iter()
                        .any(|item| item.name == copy.from && item.is_encrypted())
                    {
                        return Err(DataError::Invalid(format!(
                            "{}.{} cannot copy an encrypted field",
                            table.name, field.name
                        )));
                    }
                    let value = target.get(&copy.from).cloned().unwrap_or(Value::Null);
                    record.insert(copy.to.clone(), value);
                }
            }
        }
        Ok(())
    }

    fn filter_matches(
        &self,
        table: &TableMeta,
        record: &Record,
        target_meta: &TableMeta,
        target: &Record,
        filter: &Value,
    ) -> Result<bool, DataError> {
        let field = filter.get("field").and_then(Value::as_str).unwrap_or("");
        assert_reference_filter_field(target_meta, field)?;
        let operator = filter
            .get("operator")
            .and_then(Value::as_str)
            .unwrap_or("eq");
        let expected = self.resolve_filter_value(table, record, filter.get("value"))?;
        let actual = if field == "id" {
            target.get("id").cloned().unwrap_or(Value::Null)
        } else {
            target.get(field).cloned().unwrap_or(Value::Null)
        };
        Ok(compare_filter(&actual, operator, &expected))
    }

    fn resolve_filter_value(
        &self,
        table: &TableMeta,
        record: &Record,
        value: Option<&Value>,
    ) -> Result<Value, DataError> {
        let Some(value) = value else {
            return Ok(Value::Null);
        };
        let Some(object) = value.as_object() else {
            return Ok(value.clone());
        };
        let source = object.get("source").and_then(Value::as_str).unwrap_or("");
        let field = object.get("field").and_then(Value::as_str).unwrap_or("");
        match source {
            "record" => {
                assert_reference_filter_field(table, field)?;
                Ok(record.get(field).cloned().unwrap_or(Value::Null))
            }
            "lookup" => {
                let lookup_field = object
                    .get("lookupField")
                    .and_then(Value::as_str)
                    .unwrap_or("id");
                let Some(source_field) = table.fields.iter().find(|item| item.name == field) else {
                    return Ok(Value::Null);
                };
                let Some(reference) = &source_field.reference else {
                    return Ok(Value::Null);
                };
                let Some(id) = record.get(field).and_then(Value::as_i64) else {
                    return Ok(Value::Null);
                };
                let (meta, source_record) = self.read_reference(&reference.table, id)?;
                assert_reference_filter_field(meta, lookup_field)?;
                let Some(source_record) = source_record else {
                    return Ok(Value::Null);
                };
                Ok(source_record
                    .get(lookup_field)
                    .cloned()
                    .unwrap_or(Value::Null))
            }
            _ => Ok(value.clone()),
        }
    }

    fn read_reference(
        &self,
        table: &str,
        id: i64,
    ) -> Result<(&TableMeta, Option<Record>), DataError> {
        let meta = self.enter(table, DataOp::Read)?;
        let record = self.load_plain(meta, id)?;
        if let Some(row) = &record {
            self.assert_row_scope(meta, row)?;
            self.finish_audit(table, DataOp::Read)?;
        } else if self.policy.row_scope(self.db, table).is_some() {
            return Err(DataError::NotFound);
        }
        Ok((meta, record))
    }

    fn assert_row_scope(&self, table: &TableMeta, record: &Record) -> Result<(), DataError> {
        if let Some((field, value)) = self.policy.row_scope(self.db, &table.name)
            && !scope_matches(record.get(&field).unwrap_or(&Value::Null), &value)
        {
            return Err(DataError::NotFound);
        }
        Ok(())
    }

    fn insert(&self, table: &TableMeta, record: &mut Record) -> Result<(), DataError> {
        self.validate_write(table, record, None)?;
        self.emit(table, DataEvent::OnValidating, record)?;
        self.hooks
            .validate_write(&table.name, record)
            .map_err(DataError::Invalid)?;
        self.script_hooks
            .dispatch("validateWrite", None, &table.name, record)?;
        self.emit(table, DataEvent::OnInserting, record)?;
        self.apply_reference_rules(table, record)?;
        self.validate_write(table, record, None)?;
        default_booleans(table, record);
        let now = now_iso();
        record.insert("createdAt".into(), json!(now));
        record.insert("createdBy".into(), json!(self.policy.email));
        record.insert("modifiedAt".into(), json!(now));
        record.insert("modifiedBy".into(), json!(self.policy.email));
        record.insert("sys_version".into(), json!(1));
        self.assert_row_scope(table, record)?;
        let ident = quote(&table.name)?;
        let mut columns = vec![
            "createdAt",
            "createdBy",
            "modifiedAt",
            "modifiedBy",
            ROW_VERSION,
        ];
        let field_names: Vec<&str> = table
            .fields
            .iter()
            .map(|field| field.name.as_str())
            .collect();
        columns.extend(field_names.iter().copied());
        let placeholders = (1..=columns.len())
            .map(|index| format!("?{index}"))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "INSERT INTO {ident} ({}) VALUES ({placeholders})",
            columns
                .iter()
                .map(|name| quote(name))
                .collect::<Result<Vec<_>, _>>()?
                .join(", ")
        );
        let values = columns
            .iter()
            .map(|name| {
                let value = if *name == ROW_VERSION {
                    record.get("sys_version")
                } else {
                    record.get(*name)
                };
                storage_value(table, name, value, self.crypto)
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.db
            .execute(&sql, rusqlite::params_from_iter(values))
            .map_err(map_db)?;
        let id = self.db.last_insert_rowid();
        record.insert("id".into(), json!(id));
        let saved = record.clone();
        self.emit(table, DataEvent::OnInserted, record)?;
        self.history(table, &saved, "insert")?;
        Ok(())
    }

    fn write_update(
        &self,
        table: &TableMeta,
        record: &mut Record,
        original: &Record,
    ) -> Result<(), DataError> {
        let id = original.get("id").and_then(Value::as_i64).unwrap_or(0);
        let current = original
            .get("sys_version")
            .and_then(Value::as_i64)
            .unwrap_or(1);
        self.validate_write(table, record, Some(original))?;
        self.emit(table, DataEvent::OnValidating, record)?;
        self.hooks
            .validate_write(&table.name, record)
            .map_err(DataError::Invalid)?;
        self.script_hooks
            .dispatch("validateWrite", None, &table.name, record)?;
        self.emit(table, DataEvent::OnUpdating, record)?;
        self.apply_reference_rules(table, record)?;
        self.validate_write(table, record, Some(original))?;
        record.insert("id".into(), json!(id));
        if let Some(value) = original.get("createdAt").cloned() {
            record.insert("createdAt".into(), value);
        }
        if let Some(value) = original.get("createdBy").cloned() {
            record.insert("createdBy".into(), value);
        }
        default_booleans(table, record);
        let now = now_iso();
        record.insert("modifiedAt".into(), json!(now));
        record.insert("modifiedBy".into(), json!(self.policy.email));
        let next_version = current + 1;
        record.insert("sys_version".into(), json!(next_version));
        self.assert_row_scope(table, record)?;
        let ident = quote(&table.name)?;
        let mut assignments = vec![
            "modifiedAt = ?1".into(),
            "modifiedBy = ?2".into(),
            format!("{ROW_VERSION} = ?3"),
        ];
        let mut values: Vec<rusqlite::types::Value> = vec![
            storage_value(table, "modifiedAt", record.get("modifiedAt"), self.crypto)?,
            storage_value(table, "modifiedBy", record.get("modifiedBy"), self.crypto)?,
            rusqlite::types::Value::Integer(next_version),
        ];
        for (index, field) in table.fields.iter().enumerate() {
            assignments.push(format!("{} = ?{}", quote(&field.name)?, index + 4));
            values.push(storage_value(
                table,
                &field.name,
                record.get(&field.name),
                self.crypto,
            )?);
        }
        let id = record.get("id").and_then(Value::as_i64).unwrap_or(0);
        values.push(rusqlite::types::Value::Integer(id));
        values.push(rusqlite::types::Value::Integer(current));
        let sql = format!(
            "UPDATE {ident} SET {} WHERE id = ?{} AND {ROW_VERSION} = ?{}",
            assignments.join(", "),
            values.len() - 1,
            values.len()
        );
        let changed = self
            .db
            .execute(&sql, rusqlite::params_from_iter(values))
            .map_err(map_db)?;
        if changed == 0 {
            return Err(DataError::Conflict(
                "Record was changed by someone else".into(),
            ));
        }
        let saved = record.clone();
        if let Some(stored) = self.load_plain(table, id)? {
            self.script_hooks.note_write(&table.name, original, &stored);
        }
        self.emit(table, DataEvent::OnUpdated, record)?;
        self.history(table, &saved, "update")?;
        Ok(())
    }

    fn delete_record(
        &self,
        table: &TableMeta,
        record: &Record,
        seen: &mut HashSet<String>,
    ) -> Result<(), DataError> {
        let id = record.get("id").and_then(Value::as_i64).unwrap_or(0);
        let key = format!("{}:{id}", table.name);
        if !seen.insert(key) {
            return Ok(());
        }
        let mut working = record.clone();
        self.hooks
            .validate_delete(&table.name, &working)
            .map_err(DataError::Invalid)?;
        self.script_hooks
            .dispatch("validateDelete", None, &table.name, &mut working)?;
        self.emit(table, DataEvent::OnDeleting, &mut working)?;
        for child in self.registry.all_tables() {
            for field in &child.fields {
                if field.field_type != "reference"
                    || field.reference.as_ref().map(|item| item.table.as_str()) != Some(&table.name)
                {
                    continue;
                }
                let behavior = field
                    .reference
                    .as_ref()
                    .and_then(|item| item.on_delete.as_deref())
                    .unwrap_or("restrict");
                let op = match behavior {
                    "setNull" => DataOp::Update,
                    "cascade" => DataOp::Delete,
                    _ => DataOp::Read,
                };
                self.enter(&child.name, op)?;
                let ident = quote(&child.name)?;
                let column = quote(&field.name)?;
                let mut stmt = self
                    .db
                    .prepare(&format!("SELECT id FROM {ident} WHERE {column} = ?1"))
                    .map_err(|_| DataError::Internal)?;
                let ids: Vec<i64> = stmt
                    .query_map(params![id], |row| row.get(0))
                    .map_err(|_| DataError::Internal)?
                    .collect::<Result<_, _>>()
                    .map_err(|_| DataError::Internal)?;
                if ids.is_empty() {
                    continue;
                }
                let mut records = Vec::with_capacity(ids.len());
                for child_id in ids {
                    let row = self
                        .load_plain(child, child_id)?
                        .ok_or(DataError::NotFound)?;
                    self.assert_row_scope(child, &row)?;
                    records.push(row);
                }
                match behavior {
                    "restrict" => {
                        return Err(DataError::Invalid(format!(
                            "Cannot delete {} {id}: {} record(s) in {}.{} still reference it",
                            table.name,
                            records.len(),
                            child.name,
                            field.name
                        )));
                    }
                    "setNull" => {
                        if field.mandatory == Some(true) {
                            return Err(DataError::Invalid(format!(
                                "{}.{}: mandatory references cannot use onDelete 'setNull'",
                                child.name, field.name
                            )));
                        }
                        for mut row in records {
                            let original = row.clone();
                            row.insert(field.name.clone(), Value::Null);
                            self.assert_row_scope(child, &row)?;
                            self.write_update(child, &mut row, &original)?;
                            self.finish_audit(&child.name, op)?;
                        }
                    }
                    "cascade" => {
                        for row in records {
                            self.delete_record(child, &row, seen)?;
                            self.finish_audit(&child.name, op)?;
                        }
                    }
                    other => {
                        return Err(DataError::Invalid(format!(
                            "{}.{} has an unsupported onDelete '{other}'",
                            child.name, field.name
                        )));
                    }
                }
            }
        }
        // Attachments go with the record, in this transaction. Their files are retired, not
        // removed, so a rolled back delete keeps both the rows and the files.
        for file in self.files.files_for(self.db, &table.name, id) {
            files::remove_row(self.db, &file.id, files::now_secs())?;
        }
        self.db
            .execute(
                &format!("DELETE FROM {} WHERE id = ?1", quote(&table.name)?),
                params![id],
            )
            .map_err(|_| DataError::Internal)?;
        self.emit(table, DataEvent::OnDeleted, &mut working)?;
        self.history(table, record, "delete")?;
        Ok(())
    }

    fn save_lines(
        &self,
        header: &TableMeta,
        record: &Record,
        body: &Value,
    ) -> Result<(), DataError> {
        let Some(lines) = body.get(LINES_KEY).and_then(Value::as_object) else {
            return Ok(());
        };
        let header_id = record.get("id").and_then(Value::as_i64).unwrap_or(0);
        for (table_name, rows) in lines {
            let deleting = rows.as_array().is_some_and(|items| {
                items
                    .iter()
                    .any(|item| item.get("_delete") == Some(&Value::Bool(true)))
            });
            let updating = rows.as_array().is_some_and(|items| {
                items.iter().any(|item| {
                    item.get("id").and_then(Value::as_i64).is_some()
                        && item.get("_delete") != Some(&Value::Bool(true))
                })
            });
            let creating = rows.as_array().is_some_and(|items| {
                items.iter().any(|item| {
                    item.get("id").and_then(Value::as_i64).is_none()
                        && item.get("_delete") != Some(&Value::Bool(true))
                })
            });
            if deleting {
                self.enter(table_name, DataOp::Delete)?;
            }
            if updating {
                self.enter(table_name, DataOp::Update)?;
            }
            if creating {
                self.enter(table_name, DataOp::Create)?;
            }
            // Every key is entered before any table lookup, including empty
            // arrays and non-array values, so unknown and refused tables fail
            // the same way and each denial is audited.
            if !(deleting || updating || creating) {
                self.enter(table_name, DataOp::Read)?;
            }
            let line_table = self.table(table_name)?;
            let ref_field = line_table
                .fields
                .iter()
                .find(|field| {
                    field.field_type == "reference"
                        && field.reference.as_ref().map(|item| item.table.as_str())
                            == Some(header.name.as_str())
                })
                .ok_or_else(|| {
                    DataError::Invalid(format!(
                        "Line table '{table_name}' has no reference to '{}'",
                        header.name
                    ))
                })?;
            let Some(items) = rows.as_array() else {
                return Err(DataError::Invalid("lines must be arrays of records".into()));
            };
            for item in items {
                let mut row = item.clone();
                if let Some(object) = row.as_object_mut() {
                    object.remove("_delete");
                }
                if let Some(id) = item.get("id").and_then(Value::as_i64) {
                    let existing = self
                        .load_plain(line_table, id)?
                        .ok_or(DataError::NotFound)?;
                    self.assert_row_scope(line_table, &existing)?;
                    if existing.get(&ref_field.name).and_then(Value::as_i64) != Some(header_id) {
                        return Err(DataError::NotFound);
                    }
                    if item.get("_delete") == Some(&Value::Bool(true)) {
                        self.delete(table_name, id)?;
                    } else {
                        if row.get("sys_version").and_then(Value::as_i64).is_none() {
                            return Err(DataError::Conflict("Record version is required".into()));
                        }
                        if let Some(object) = row.as_object_mut() {
                            object.remove(&ref_field.name);
                        }
                        self.update(table_name, id, &row)?;
                    }
                } else if item.get("_delete") == Some(&Value::Bool(true)) {
                    continue;
                } else {
                    if let Some(object) = row.as_object_mut() {
                        object.insert(ref_field.name.clone(), json!(header_id));
                    }
                    self.create(table_name, &row)?;
                }
            }
        }
        Ok(())
    }

    fn validate_write(
        &self,
        table: &TableMeta,
        record: &Record,
        original: Option<&Record>,
    ) -> Result<(), DataError> {
        for field in &table.fields {
            if let Some(original) = original
                && original.get(&field.name) == record.get(&field.name)
            {
                continue;
            }
            let value = record.get(&field.name).cloned().unwrap_or(Value::Null);
            if field.mandatory == Some(true) && (value.is_null() || value.as_str() == Some("")) {
                return Err(DataError::Invalid(format!(
                    "{}.{} is mandatory",
                    table.name, field.name
                )));
            }
            if value.is_null() {
                continue;
            }
            match field.field_type.as_str() {
                "int" | "enum" | "reference" => {
                    if value.as_i64().is_none() {
                        return Err(DataError::Invalid(format!(
                            "{}.{} expects a number",
                            table.name, field.name
                        )));
                    }
                }
                "real" => {
                    if value.as_f64().is_none() {
                        return Err(DataError::Invalid(format!(
                            "{}.{} expects a number",
                            table.name, field.name
                        )));
                    }
                }
                "boolean" => {
                    if !(value.is_boolean() || value.as_i64().is_some()) {
                        return Err(DataError::Invalid(format!(
                            "{}.{} expects a boolean",
                            table.name, field.name
                        )));
                    }
                }
                _ => {
                    if !value.is_string() {
                        return Err(DataError::Invalid(format!(
                            "{}.{} expects text",
                            table.name, field.name
                        )));
                    }
                    if let Some(max) = field.max_length
                        && value
                            .as_str()
                            .is_some_and(|text| text.chars().count() as i64 > max)
                    {
                        return Err(DataError::Invalid(format!(
                            "{}.{} exceeds maximum length {max}",
                            table.name, field.name
                        )));
                    }
                    if field.field_type == "date"
                        && value.as_str().is_some_and(|text| !valid_date(text))
                    {
                        return Err(DataError::Invalid(format!(
                            "{}.{} expects a date",
                            table.name, field.name
                        )));
                    }
                    if field.field_type == "datetime"
                        && value.as_str().is_some_and(|text| !valid_datetime(text))
                    {
                        return Err(DataError::Invalid(format!(
                            "{}.{} expects a datetime",
                            table.name, field.name
                        )));
                    }
                }
            }
            if field.field_type == "enum"
                && let Some(enum_name) = &field.enum_name
            {
                let Some(entry) = self.registry.enum_def(enum_name) else {
                    return Err(DataError::Invalid(format!(
                        "{}.{} has an invalid enum value",
                        table.name, field.name
                    )));
                };
                let number = value.as_i64().unwrap_or(i64::MIN);
                if !entry.values.iter().any(|item| item.value == number) {
                    return Err(DataError::Invalid(format!(
                        "{}.{} has an invalid enum value",
                        table.name, field.name
                    )));
                }
            }
            if field.field_type == "reference"
                && let Some(reference) = &field.reference
            {
                let id = value.as_i64().unwrap_or(0);
                let (_, target) = self.read_reference(&reference.table, id)?;
                if target.is_none() {
                    return Err(DataError::Invalid(format!(
                        "{}.{} references a missing record",
                        table.name, field.name
                    )));
                }
            }
        }
        Ok(())
    }

    fn load_plain(&self, table: &TableMeta, id: i64) -> Result<Option<Record>, DataError> {
        let ident = quote(&table.name)?;
        let mut stmt = self
            .db
            .prepare(&format!("SELECT * FROM {ident} WHERE id = ?1"))
            .map_err(|_| DataError::Internal)?;
        let mut rows = stmt.query(params![id]).map_err(|_| DataError::Internal)?;
        let Some(row) = rows.next().map_err(|_| DataError::Internal)? else {
            return Ok(None);
        };
        hydrate(table, row, self.crypto).map(Some)
    }

    pub fn public(&self, table: &TableMeta, mut record: Record) -> Result<Record, DataError> {
        for field in &table.fields {
            if field.is_encrypted() {
                let empty = record
                    .get(&field.name)
                    .is_none_or(|value| value.is_null() || value.as_str() == Some(""));
                record.insert(
                    field.name.clone(),
                    if empty {
                        Value::Null
                    } else {
                        json!(ENCRYPTED_FIELD_MASK)
                    },
                );
            }
        }
        for (alias, column) in [
            ("sys_createdBy", "createdBy"),
            ("sys_createdAt", "createdAt"),
            ("sys_modifiedBy", "modifiedBy"),
            ("sys_modifiedAt", "modifiedAt"),
        ] {
            if let Some(value) = record.get(column).cloned() {
                record.insert(alias.into(), value);
            }
        }
        if let Some(value) = record.get("sys_version").cloned() {
            record.insert("sys_version".into(), value);
        }
        Ok(record)
    }

    fn history(
        &self,
        table: &TableMeta,
        record: &Record,
        operation: &str,
    ) -> Result<(), DataError> {
        let public = self.public(table, record.clone())?;
        self.db
            .execute(
                "INSERT INTO FW_RecordHistory(tableName, recordId, version, operation, account_id, snapshot) VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    table.name,
                    record.get("id").and_then(Value::as_i64).unwrap_or(0),
                    record
                        .get("sys_version")
                        .and_then(Value::as_i64)
                        .unwrap_or(1),
                    operation,
                    self.policy.account_id,
                    Value::Object(public).to_string()
                ],
            )
            .map_err(|_| DataError::Internal)?;
        Ok(())
    }

    pub(crate) fn require_write_tx_public(&self) -> Result<(), DataError> {
        self.require_write_tx()
    }
    pub(crate) fn owning_app_public(&self, table: &str) -> &str {
        self.owning_app(table)
    }
    pub(crate) fn apply_body_public(
        &self,
        table: &TableMeta,
        record: &mut Record,
        body: &Value,
        creating: bool,
    ) -> Result<(), DataError> {
        self.apply_body(table, record, body, creating, Writer::Client)
    }
    pub(crate) fn apply_reference_rules_public(
        &self,
        table: &TableMeta,
        record: &mut Record,
    ) -> Result<(), DataError> {
        self.apply_reference_rules(table, record)
    }
    pub(crate) fn finish_audit_public(&self, table: &str, op: DataOp) -> Result<(), DataError> {
        self.finish_audit(table, op)
    }
    pub(crate) fn assert_row_scope_public(
        &self,
        table: &TableMeta,
        record: &Record,
    ) -> Result<(), DataError> {
        self.assert_row_scope(table, record)
    }

    fn emit(
        &self,
        table: &TableMeta,
        event: DataEvent,
        record: &mut Record,
    ) -> Result<(), DataError> {
        self.events
            .emit(&table.name, event, record)
            .map_err(|cancel| DataError::Invalid(cancel.0))?;
        self.script_hooks
            .dispatch("event", Some(event), &table.name, record)?;
        Ok(())
    }
}

pub fn open_crypto(state_dir: &Path, db: &Connection) -> Result<FieldEncryption, DataError> {
    FieldEncryption::open(state_dir, Some(db)).map_err(DataError::Key)
}

pub(crate) fn hydrate_row(
    table: &TableMeta,
    row: &rusqlite::Row<'_>,
    crypto: &FieldEncryption,
) -> Result<Record, DataError> {
    hydrate(table, row, crypto)
}

fn hydrate(
    table: &TableMeta,
    row: &rusqlite::Row<'_>,
    crypto: &FieldEncryption,
) -> Result<Record, DataError> {
    let mut record = Map::new();
    record.insert("id".into(), json!(row.get::<_, i64>("id").unwrap_or(0)));
    record.insert(
        "sys_version".into(),
        json!(
            row.get::<_, i64>(ROW_VERSION)
                .or_else(|_| row.get::<_, i64>("version"))
                .unwrap_or(1)
        ),
    );
    for name in ["createdAt", "createdBy", "modifiedAt", "modifiedBy"] {
        record.insert(
            name.into(),
            row.get::<_, Option<String>>(name)
                .ok()
                .flatten()
                .map(Value::String)
                .unwrap_or(Value::Null),
        );
    }
    for field in &table.fields {
        let mut value = read_column(row, field, crypto)?;
        if field.field_type == "boolean"
            && value.is_null()
            && !unique_boolean_field(table, &field.name)
        {
            value = json!(false);
        }
        record.insert(field.name.clone(), value);
    }
    Ok(record)
}

fn unique_boolean_field(table: &TableMeta, name: &str) -> bool {
    table
        .indexes
        .iter()
        .flatten()
        .any(|index| index.unique == Some(true) && index.fields.iter().any(|field| field == name))
}

fn compare_filter(actual: &Value, operator: &str, expected: &Value) -> bool {
    let left = normalize_cmp(actual);
    let right = normalize_cmp(expected);
    match operator {
        "eq" => left == right,
        "ne" => left != right,
        "contains" => left.contains(&right),
        "gt" | "gte" | "lt" | "lte" => {
            let ordering = left.partial_cmp(&right);
            matches!(
                (operator, ordering),
                ("gt", Some(std::cmp::Ordering::Greater))
                    | (
                        "gte",
                        Some(std::cmp::Ordering::Greater | std::cmp::Ordering::Equal)
                    )
                    | ("lt", Some(std::cmp::Ordering::Less))
                    | (
                        "lte",
                        Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal)
                    )
            )
        }
        _ => false,
    }
}

fn normalize_cmp(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::Bool(flag) => {
            if *flag {
                "1".into()
            } else {
                "0".into()
            }
        }
        Value::Number(number) => number.to_string(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn read_column(
    row: &rusqlite::Row<'_>,
    field: &FieldMeta,
    crypto: &FieldEncryption,
) -> Result<Value, DataError> {
    match field.field_type.as_str() {
        "int" | "enum" | "reference" | "boolean" => Ok(row
            .get::<_, Option<i64>>(field.name.as_str())
            .ok()
            .flatten()
            .map(|number| {
                if field.field_type == "boolean" {
                    json!(number != 0)
                } else {
                    json!(number)
                }
            })
            .unwrap_or(Value::Null)),
        "real" => Ok(row
            .get::<_, Option<f64>>(field.name.as_str())
            .ok()
            .flatten()
            .map(|number| json!(number))
            .unwrap_or(Value::Null)),
        _ => {
            let text = row
                .get::<_, Option<String>>(field.name.as_str())
                .ok()
                .flatten();
            match text {
                Some(value) if field.is_encrypted() && crypto.is_encrypted(&value) => crypto
                    .decrypt(&value)
                    .map(Value::String)
                    .map_err(|_| DataError::Internal),
                Some(value) => Ok(Value::String(value)),
                None => Ok(Value::Null),
            }
        }
    }
}

pub(crate) fn coerce(field: &FieldMeta, value: &Value) -> Result<Value, DataError> {
    if value.is_null() {
        return Ok(Value::Null);
    }
    match field.field_type.as_str() {
        "boolean" => match value {
            Value::Bool(flag) => Ok(json!(flag)),
            Value::Number(number) if number.as_i64() == Some(0) => Ok(json!(false)),
            Value::Number(number) if number.as_i64() == Some(1) => Ok(json!(true)),
            _ => Err(DataError::Invalid(format!(
                "{} expects a boolean",
                field.name
            ))),
        },
        "int" | "enum" | "reference" => value
            .as_i64()
            .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
            .map(|number| json!(number))
            .ok_or_else(|| DataError::Invalid(format!("{} expects a number", field.name))),
        "real" => {
            let number = value
                .as_f64()
                .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
                .ok_or_else(|| DataError::Invalid(format!("{} expects a number", field.name)))?;
            if !number.is_finite() {
                return Err(DataError::Invalid(format!(
                    "{} expects a number",
                    field.name
                )));
            }
            Ok(json!(number))
        }
        "datetime" => {
            let text = value
                .as_str()
                .ok_or_else(|| DataError::Invalid(format!("{} expects text", field.name)))?;
            Ok(json!(normalize_datetime(text)?))
        }
        _ => value
            .as_str()
            .map(|text| json!(text))
            .ok_or_else(|| DataError::Invalid(format!("{} expects text", field.name))),
    }
}

fn storage_value(
    table: &TableMeta,
    name: &str,
    value: Option<&Value>,
    crypto: &FieldEncryption,
) -> Result<rusqlite::types::Value, DataError> {
    let value = value.cloned().unwrap_or(Value::Null);
    if value.is_null() {
        return Ok(rusqlite::types::Value::Null);
    }
    if let Some(field) = table.fields.iter().find(|field| field.name == name)
        && field.is_encrypted()
        && let Some(text) = value.as_str()
    {
        let encrypted = crypto.encrypt(text).map_err(|_| DataError::Internal)?;
        return Ok(rusqlite::types::Value::Text(encrypted));
    }
    Ok(match value {
        Value::Bool(flag) => rusqlite::types::Value::Integer(if flag { 1 } else { 0 }),
        Value::Number(number) if number.is_i64() => {
            rusqlite::types::Value::Integer(number.as_i64().unwrap())
        }
        Value::Number(number) => rusqlite::types::Value::Real(number.as_f64().unwrap_or(0.0)),
        Value::String(text) => rusqlite::types::Value::Text(text),
        _ => rusqlite::types::Value::Null,
    })
}

fn default_booleans(table: &TableMeta, record: &mut Record) {
    let unique: HashSet<String> = table
        .indexes
        .iter()
        .flatten()
        .filter(|index| index.unique == Some(true))
        .flat_map(|index| index.fields.clone())
        .collect();
    for field in &table.fields {
        if field.field_type == "boolean"
            && !unique.contains(&field.name)
            && record.get(&field.name).is_none_or(Value::is_null)
        {
            record.insert(field.name.clone(), json!(false));
        }
    }
}

fn quote(name: &str) -> Result<String, DataError> {
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(DataError::Invalid("Invalid identifier".into()));
    }
    Ok(format!("\"{name}\""))
}

fn now_iso() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = now.as_secs() as i64;
    let millis = now.subsec_millis();
    format_utc(secs, millis)
}

pub(crate) fn format_utc_public(secs: i64, millis: u32) -> String {
    format_utc(secs, millis)
}

fn format_utc(secs: i64, millis: u32) -> String {
    let days = secs.div_euclid(86_400);
    let tod = secs.rem_euclid(86_400) as u32;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{millis:03}Z",
        tod / 3600,
        (tod % 3600) / 60,
        tod % 60
    )
}

fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u32;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i32 + era as i32 * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m, d)
}

pub(crate) fn valid_date(text: &str) -> bool {
    let bytes = text.as_bytes();
    if !(text.is_ascii()
        && bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && text[..4].chars().all(|c| c.is_ascii_digit())
        && text[5..7].chars().all(|c| c.is_ascii_digit())
        && text[8..].chars().all(|c| c.is_ascii_digit()))
    {
        return false;
    }
    let year: i32 = text[..4].parse().unwrap_or(0);
    let month: u32 = text[5..7].parse().unwrap_or(0);
    let day: u32 = text[8..].parse().unwrap_or(0);
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let dim = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => 0,
    };
    day >= 1 && day <= dim
}

fn valid_datetime(text: &str) -> bool {
    normalize_datetime(text).is_ok()
}

fn normalize_datetime(text: &str) -> Result<String, DataError> {
    let invalid = || DataError::Invalid("datetime expects an ISO-8601 value".into());
    let value = text.trim();
    let (date, rest) = value.split_once(['T', 't', ' ']).ok_or_else(invalid)?;
    if !valid_date(date) {
        return Err(invalid());
    }
    let (time, offset_secs) = if let Some(time) = rest.strip_suffix(['Z', 'z']) {
        (time, 0)
    } else if let Some(index) = rest.find(['+', '-']) {
        let (time, offset) = rest.split_at(index);
        let (hour, minute) = offset[1..].split_once(':').ok_or_else(invalid)?;
        let hour = clock_part(hour, 23).ok_or_else(invalid)?;
        let minute = clock_part(minute, 59).ok_or_else(invalid)?;
        let sign = if offset.starts_with('-') { -1 } else { 1 };
        (time, sign * (hour * 3600 + minute * 60))
    } else {
        // A local date-time without an offset is interpreted as UTC.
        (rest, 0)
    };
    let (hms, millis) = if let Some((hms, fraction)) = time.split_once('.') {
        if fraction.is_empty() || !fraction.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(invalid());
        }
        let millis = fraction
            .bytes()
            .chain(std::iter::repeat(b'0'))
            .take(3)
            .fold(0, |value, digit| value * 10 + u32::from(digit - b'0'));
        (hms, millis)
    } else {
        (time, 0)
    };
    let mut parts = hms.split(':');
    let hour = parts
        .next()
        .and_then(|part| clock_part(part, 23))
        .ok_or_else(invalid)?;
    let minute = parts
        .next()
        .and_then(|part| clock_part(part, 59))
        .ok_or_else(invalid)?;
    let second = parts
        .next()
        .and_then(|part| clock_part(part, 59))
        .ok_or_else(invalid)?;
    if parts.next().is_some() {
        return Err(invalid());
    }
    let days = days_from_civil(
        date[..4].parse().map_err(|_| invalid())?,
        date[5..7].parse().map_err(|_| invalid())?,
        date[8..].parse().map_err(|_| invalid())?,
    );
    let seconds = days * 86_400 + hour * 3600 + minute * 60 + second - offset_secs;
    if !(0..=9999).contains(&civil_from_days(seconds.div_euclid(86_400)).0) {
        return Err(invalid());
    }
    Ok(format_utc(seconds, millis))
}

fn clock_part(text: &str, max: i64) -> Option<i64> {
    if text.len() != 2 || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse::<i64>().ok().filter(|value| *value <= max)
}

fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u32;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    (era as i64) * 146097 + doe as i64 - 719468
}

fn closed_rule() -> DataError {
    DataError::Invalid("A rule on this record uses data that is not open to the assistant".into())
}

/// Whether everything the filters and copies of one reference read or write is open.
fn rules_open(
    open: &FieldOpen<'_>,
    table: &TableMeta,
    reference_field: &str,
    reference: &crate::meta::FieldReference,
) -> bool {
    let own = |field: &str| open(&table.name, field);
    let target = |field: &str| open(&reference.table, field);
    let copies = reference.copy_fields.iter().flatten();
    let filters = reference.filters.iter().flatten();
    own(reference_field)
        && target("id")
        && copies
            .into_iter()
            .all(|copy| target(&copy.from) && own(&copy.to))
        && filters.into_iter().all(|filter| {
            let name = |value: &Value, key: &str| {
                value.get(key).and_then(Value::as_str).map(str::to_string)
            };
            let Some(field) = name(filter, "field") else {
                return false;
            };
            let value = filter.get("value").unwrap_or(&Value::Null);
            target(&field)
                && match name(value, "source").as_deref() {
                    Some("record") => name(value, "field").is_some_and(|field| own(&field)),
                    Some("lookup") => name(value, "field").is_some_and(|field| {
                        let lookup = name(value, "lookupField").unwrap_or_else(|| "id".into());
                        own(&field)
                            && table
                                .fields
                                .iter()
                                .find(|item| item.name == field)
                                .and_then(|item| item.reference.as_ref())
                                .is_some_and(|source| open(&source.table, &lookup))
                    }),
                    _ => true,
                }
        })
}

fn assert_reference_filter_field(table: &TableMeta, name: &str) -> Result<(), DataError> {
    if table
        .fields
        .iter()
        .any(|field| field.name == name && field.is_encrypted())
    {
        return Err(DataError::Invalid(
            "Reference filters cannot use encrypted fields".into(),
        ));
    }
    Ok(())
}

fn scope_matches(actual: &Value, expected: &str) -> bool {
    match actual {
        Value::Bool(flag) => {
            (*flag && (expected == "true" || expected == "1"))
                || (!*flag && (expected == "false" || expected == "0"))
        }
        Value::Number(number) => number.to_string() == expected,
        Value::String(text) => text == expected,
        Value::Null => expected.is_empty() || expected == "null",
        Value::Array(_) | Value::Object(_) => false,
    }
}

fn field_editable(field: &FieldMeta, creating: bool) -> bool {
    if field.is_read_only() {
        return false;
    }
    if creating {
        field.allow_edit_on_create != Some(false)
    } else {
        field.allow_edit != Some(false)
    }
}

pub const ROW_VERSION: &str = "FW_RowVersion";
pub const LINES_KEY: &str = "_fw_lines";

fn map_db(err: rusqlite::Error) -> DataError {
    let text = err.to_string();
    if text.contains("UNIQUE") {
        DataError::Conflict("A unique value already exists".into())
    } else {
        DataError::Internal
    }
}
