//! Named encrypted fields for functions. Default: no script, hook, event handler
//! or function sees an encrypted field. The Master Admin names, per function, the
//! encrypted fields it may read (`get`, `toObject`, `find`, queries) and write
//! (`set`). The grant lives in its own table, so artifacts and packages never carry it.
//! Rights are read again on every host call, and a clear value never leaves the
//! server: results, errors and logs have the read values masked.
use super::crypto::ENCRYPTED_FIELD_MASK;
use crate::access::{ActorVia, record_audit};
use crate::meta::{ApplyHook, HookRefusal, Registry};
use rusqlite::{Connection, Transaction, params};
use serde_json::Value;
use std::cell::RefCell;

/// A read value shorter than this cannot be found in text reliably, so the net
/// does not mask it. Such values are still never returned by the host.
pub const MIN_MASK_LENGTH: usize = 4;

/// The encrypted fields one function call may use, plus the clear values it
/// has been given during this request so the result can be masked.
pub struct SecretScope<'a> {
    pub function: &'a str,
    pub account_id: i64,
    fields: Vec<(String, String)>,
    pub disclosed: &'a RefCell<Vec<String>>,
}

impl<'a> SecretScope<'a> {
    /// Reads the grants for `function` now. Only fields that are still encrypted
    /// in the live registry are kept.
    pub fn load(
        db: &Connection,
        registry: &Registry,
        account_id: i64,
        function: &'a str,
        disclosed: &'a RefCell<Vec<String>>,
    ) -> rusqlite::Result<Self> {
        let mut stmt = db.prepare(
            "SELECT table_name, field_name FROM FW_FunctionSecretField WHERE function_name=?1 ORDER BY table_name, field_name",
        )?;
        let fields = stmt
            .query_map(params![function], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
            .into_iter()
            .filter(|(table, field)| is_encrypted_in(registry, table, field))
            .collect();
        Ok(Self {
            function,
            account_id,
            fields,
            disclosed,
        })
    }

    /// A scope that grants nothing. Hooks run with this, so a field named for a
    /// function never reaches a hook it fires.
    pub fn none(function: &'a str, disclosed: &'a RefCell<Vec<String>>) -> Self {
        Self {
            function,
            account_id: 0,
            fields: Vec::new(),
            disclosed,
        }
    }

    pub fn allows(&self, table: &str, field: &str) -> bool {
        self.fields.iter().any(|(t, f)| t == table && f == field)
    }

    /// The named encrypted fields of one table, in a stable order.
    pub fn fields_of(&self, table: &str) -> Vec<String> {
        self.fields
            .iter()
            .filter(|(t, _)| t == table)
            .map(|(_, f)| f.clone())
            .collect()
    }

    /// Remembers a clear value handed to the function, so the net can mask it.
    pub fn disclose(&self, value: &str) {
        if let Ok(mut seen) = self.disclosed.try_borrow_mut()
            && !seen.iter().any(|item| item == value)
        {
            seen.push(value.to_string());
        }
    }
}

fn is_encrypted_in(registry: &Registry, table: &str, field: &str) -> bool {
    registry
        .table(table)
        .and_then(|meta| meta.fields.iter().find(|item| item.name == field))
        .is_some_and(|item| item.is_encrypted())
}

/// One audit row per call that read a clear value: the person, the function,
/// the table, the fields and the number of records. Never the value.
pub fn audit_disclosure(
    db: &Connection,
    scope: &SecretScope<'_>,
    app: &str,
    table: &str,
    fields: &[String],
    records: usize,
) -> rusqlite::Result<()> {
    record_audit(
        db,
        Some(scope.account_id),
        ActorVia::Script,
        app,
        &format!(
            "function.secret.read:{}:{table}:{}:{records}",
            scope.function,
            fields.join(",")
        ),
        "success",
    )
}

/// Replaces every disclosed value of at least `MIN_MASK_LENGTH` characters in `text`.
pub fn mask_text(text: &str, disclosed: &[String]) -> String {
    let mut masked = text.to_string();
    for value in disclosed {
        if value.chars().count() >= MIN_MASK_LENGTH {
            masked = masked.replace(value.as_str(), ENCRYPTED_FIELD_MASK);
        }
    }
    masked
}

/// Masks every string in a result value. Keys are business names and are kept.
pub fn mask_value(value: &mut Value, disclosed: &[String]) {
    match value {
        Value::String(text) => *text = mask_text(text, disclosed),
        Value::Array(items) => items
            .iter_mut()
            .for_each(|item| mask_value(item, disclosed)),
        Value::Object(map) => map
            .values_mut()
            .for_each(|item| mask_value(item, disclosed)),
        _ => {}
    }
}

/// Removes grants whose function, table or field no longer exists, or whose
/// field is no longer encrypted. It runs inside the metadata apply transaction,
/// so a function re-created later with the same name starts without grants.
pub struct PermissionHook;

impl ApplyHook for PermissionHook {
    fn apply(
        &self,
        tx: &Transaction<'_>,
        _before: &Registry,
        after: &Registry,
    ) -> Result<(), HookRefusal> {
        let rows: Vec<(String, String, String)> = {
            let mut stmt = tx
                .prepare("SELECT function_name, table_name, field_name FROM FW_FunctionSecretField")
                .map_err(|err| err.to_string())?;
            stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
                .map_err(|err| err.to_string())?
                .collect::<rusqlite::Result<_>>()
                .map_err(|err| err.to_string())?
        };
        for (function, table, field) in rows {
            if after.function(&function).is_none() || !is_encrypted_in(after, &table, &field) {
                tx.execute(
                    "DELETE FROM FW_FunctionSecretField WHERE function_name=?1 AND table_name=?2 AND field_name=?3",
                    params![function, table, field],
                )
                .map_err(|err| err.to_string())?;
            }
        }
        Ok(())
    }
}

/// Why a grant request was refused. The HTTP layer maps these to 404 and 422.
#[derive(Debug, PartialEq, Eq)]
pub enum GrantError {
    UnknownFunction,
    UnknownField,
    NotEncrypted,
}

/// Checks the request against the live registry before it is stored.
pub fn check_grant(
    registry: &Registry,
    function: &str,
    table: &str,
    field: &str,
) -> Result<(), GrantError> {
    if registry.function(function).is_none() {
        return Err(GrantError::UnknownFunction);
    }
    let meta = registry.table(table).ok_or(GrantError::UnknownField)?;
    let item = meta
        .fields
        .iter()
        .find(|item| item.name == field)
        .ok_or(GrantError::UnknownField)?;
    if !item.is_encrypted() {
        return Err(GrantError::NotEncrypted);
    }
    Ok(())
}

/// Stores one grant. Returns true when it was new.
pub fn store_grant(
    db: &Connection,
    account_id: i64,
    function: &str,
    table: &str,
    field: &str,
) -> rusqlite::Result<bool> {
    let changed = db.execute(
        "INSERT INTO FW_FunctionSecretField(function_name, table_name, field_name, granted_by) VALUES(?1, ?2, ?3, ?4) ON CONFLICT DO NOTHING",
        params![function, table, field, account_id],
    )?;
    Ok(changed == 1)
}

/// Removes one grant. Returns true when it existed.
pub fn remove_grant(
    db: &Connection,
    function: &str,
    table: &str,
    field: &str,
) -> rusqlite::Result<bool> {
    let changed = db.execute(
        "DELETE FROM FW_FunctionSecretField WHERE function_name=?1 AND table_name=?2 AND field_name=?3",
        params![function, table, field],
    )?;
    Ok(changed == 1)
}

/// The grants of one function, as (table, field, granted_at).
pub fn list_grants(
    db: &Connection,
    function: &str,
) -> rusqlite::Result<Vec<(String, String, i64)>> {
    let mut stmt = db.prepare(
        "SELECT table_name, field_name, granted_at FROM FW_FunctionSecretField WHERE function_name=?1 ORDER BY table_name, field_name",
    )?;
    let rows = stmt
        .query_map(params![function], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

/// Used by the owner routes to record the change in the audit trail.
pub fn audit_change(
    db: &Connection,
    account_id: i64,
    app: &str,
    operation: &str,
) -> rusqlite::Result<()> {
    record_audit(
        db,
        Some(account_id),
        ActorVia::Session,
        app,
        operation,
        "success",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_values_are_not_masked_and_long_ones_are() {
        let disclosed = vec!["abc".to_string(), "private-key".to_string()];
        assert_eq!(
            mask_text("abc and private-key", &disclosed),
            "abc and ••••••••"
        );
    }

    #[test]
    fn masking_walks_nested_strings_but_keeps_keys() {
        let mut value = serde_json::json!({"private-key": ["x private-key y", 1, null], "n": 3});
        mask_value(&mut value, &["private-key".to_string()]);
        assert_eq!(
            value,
            serde_json::json!({"private-key": ["x •••••••• y", 1, null], "n": 3})
        );
    }
}
