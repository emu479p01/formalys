//! P7 part 4: app data packages. An app's own tables are exported as a ZIP with a
//! manifest and one NDJSON file per table. Import is a two-step preview and replace,
//! and both steps re-validate the package. Only the Master Admin reaches these
//! functions; the route class enforces that.
use crate::data::exchange::{FileError, read_zip_entries, write_zip};
use crate::data::record::{DataError, format_utc_public};
use crate::meta::Registry;
use rusqlite::{Connection, OptionalExtension, params_from_iter, types::Value as Sql};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

pub const MAX_PACKAGE_BYTES: u64 = 512 * 1024 * 1024;
pub const PREVIEW_TTL_SECS: i64 = 10 * 60;
const MAX_ENTRIES: usize = 4096;
const REPLACE_WARNING: &str =
    "Replace import bypasses per-record business hooks and replaces all data owned by this app.";

/// Owned tables of an app, sorted by name. System (`FW_`) tables are never part of a package.
pub fn owned_tables(registry: &Registry, app: &str) -> Vec<String> {
    let mut names: Vec<String> = registry
        .all_tables()
        .into_iter()
        .filter(|table| !table.name.starts_with("FW_"))
        .filter(|table| registry.app_for_artifact(&table.name) == Some(app))
        .map(|table| table.name.clone())
        .collect();
    names.sort();
    names
}

/// Whether the app is loaded and is not the system app.
pub fn app_known(registry: &Registry, app: &str) -> bool {
    app != "system" && registry.app(app).is_some()
}

/// Hash of the table's structure, as Emu computes it: name, field shape and indexes.
pub fn schema_hash(registry: &Registry, table: &str) -> Option<String> {
    let meta = serde_json::to_value(registry.table(table)?).ok()?;
    let fields: Vec<Value> = meta
        .get("fields")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|field| {
                    json!({
                        "name": field.get("name"),
                        "type": field.get("type"),
                        "mandatory": field.get("mandatory"),
                        "enumName": field.get("enumName"),
                        "reference": {
                            "table": field.pointer("/reference/table"),
                            "onDelete": field.pointer("/reference/onDelete"),
                        },
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let canonical = json!({
        "name": table,
        "fields": fields,
        "indexes": meta.get("indexes").cloned().unwrap_or(Value::Null),
    });
    Some(hex(&Sha256::digest(canonical.to_string().as_bytes())))
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Physical column names of a table, in declaration order.
pub(crate) fn columns_of(db: &Connection, table: &str) -> Result<Vec<String>, DataError> {
    let mut stmt = db
        .prepare(&format!("PRAGMA table_info(\"{}\")", safe_ident(table)?))
        .map_err(|_| DataError::Internal)?;
    let names = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|_| DataError::Internal)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| DataError::Internal)?;
    Ok(names)
}

pub(crate) fn safe_ident(name: &str) -> Result<&str, DataError> {
    if !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        Ok(name)
    } else {
        Err(DataError::Internal)
    }
}

/// Live row count of an owned table.
pub fn row_count(db: &Connection, table: &str) -> Result<i64, DataError> {
    db.query_row(
        &format!("SELECT COUNT(*) FROM \"{}\"", safe_ident(table)?),
        [],
        |row| row.get(0),
    )
    .map_err(|_| DataError::Internal)
}

pub(crate) fn sql_to_json(value: rusqlite::types::ValueRef<'_>) -> Value {
    use rusqlite::types::ValueRef;
    match value {
        ValueRef::Null | ValueRef::Blob(_) => Value::Null,
        ValueRef::Integer(number) => json!(number),
        ValueRef::Real(number) => json!(number),
        ValueRef::Text(text) => Value::String(String::from_utf8_lossy(text).into_owned()),
    }
}

/// Builds the export ZIP for one app. Encrypted fields stay as stored, so they
/// never leave the database in clear text.
/// `key_id` identifies the field encryption key of this instance. It goes into the
/// manifest, never the key itself, so an importer can tell whether it can read the values.
pub fn export(
    db: &Connection,
    registry: &Registry,
    app: &str,
    key_id: &str,
    now: i64,
) -> Result<Vec<u8>, DataError> {
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    let mut manifest_tables = Vec::new();
    for table in owned_tables(registry, app) {
        let hash = schema_hash(registry, &table).ok_or(DataError::Internal)?;
        let mut stmt = db
            .prepare(&format!(
                "SELECT * FROM \"{}\" ORDER BY id",
                safe_ident(&table)?
            ))
            .map_err(|_| DataError::Internal)?;
        let names: Vec<String> = stmt
            .column_names()
            .iter()
            .map(|name| name.to_string())
            .collect();
        let mut rows = stmt.query([]).map_err(|_| DataError::Internal)?;
        let mut out = Vec::new();
        let mut count = 0_i64;
        while let Some(row) = rows.next().map_err(|_| DataError::Internal)? {
            let mut object = Map::new();
            for (index, name) in names.iter().enumerate() {
                let value = row.get_ref(index).map_err(|_| DataError::Internal)?;
                object.insert(name.clone(), sql_to_json(value));
            }
            out.extend_from_slice(Value::Object(object).to_string().as_bytes());
            out.push(b'\n');
            count += 1;
        }
        manifest_tables.push(json!({
            "name": table,
            "schemaHash": hash,
            "rowCount": count,
            "sha256": hex(&Sha256::digest(&out)),
            "bytes": out.len(),
        }));
        entries.push((format!("tables/{table}.ndjson"), out));
    }
    let manifest = json!({
        "format": "emuframework-app-data",
        "schemaVersion": 1,
        "frameworkVersion": env!("CARGO_PKG_VERSION"),
        "app": app,
        "exportedAt": format_utc_public(now, 0),
        "encryptionKeyId": key_id,
        "tables": manifest_tables,
    });
    entries.insert(
        0,
        ("manifest.json".into(), manifest.to_string().into_bytes()),
    );
    write_zip(&entries).map_err(|_| DataError::Internal)
}

/// A package that has passed every check, ready to show as a preview or replace.
pub struct Package {
    pub frame_version: String,
    pub exported_at: String,
    /// Owned tables in replace order: name, rows.
    pub tables: Vec<(String, Vec<Map<String, Value>>)>,
    /// False when the package was encrypted with another instance's key.
    pub encryption_key_matches: bool,
    /// Encrypted fields ("TABLE.field") that this instance cannot read. Their values are
    /// already empty in `tables`; a replace needs the caller's extra confirmation.
    pub unreadable_fields: Vec<String>,
}

/// True when the package was written by a newer framework than this one (numeric dot compare).
fn newer_than_current(version: &str) -> bool {
    let parse = |text: &str| -> Vec<u64> {
        text.trim_start_matches(['v', 'V'])
            .split('.')
            .map(|part| part.parse::<u64>().unwrap_or(0))
            .collect()
    };
    let mut current = parse(env!("CARGO_PKG_VERSION"));
    let mut wanted = parse(version);
    let width = current.len().max(wanted.len());
    current.resize(width, 0);
    wanted.resize(width, 0);
    wanted > current
}

fn is_table_entry(name: &str) -> bool {
    name.strip_prefix("tables/")
        .and_then(|rest| rest.strip_suffix(".ndjson"))
        .is_some_and(|table| {
            !table.is_empty()
                && table
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
        })
}

fn invalid(message: &str) -> FileError {
    FileError::Invalid(message.into())
}

/// Parses and validates a package for one app against the live metadata and data.
pub fn parse(
    db: &Connection,
    registry: &Registry,
    app: &str,
    local_key_id: &str,
    bytes: &[u8],
) -> Result<Package, FileError> {
    if bytes.len() as u64 > MAX_PACKAGE_BYTES {
        return Err(invalid("App data package exceeds the 512 MB safety limit"));
    }
    let entries = read_zip_entries(
        bytes,
        MAX_ENTRIES,
        MAX_PACKAGE_BYTES,
        MAX_PACKAGE_BYTES,
        |_| true,
    )
    .map_err(|_| invalid("App data package is not a valid ZIP archive"))?;
    let mut seen = std::collections::HashSet::new();
    for (name, _) in &entries {
        let ok = !name.contains("..")
            && !name.contains('\\')
            && !name.starts_with('/')
            && (name == "manifest.json" || is_table_entry(name));
        if !ok {
            return Err(invalid("App data package contains an unsafe file path"));
        }
        if !seen.insert(name.clone()) {
            return Err(invalid("App data package contains an unsafe file path"));
        }
    }
    let manifest_bytes = entries
        .iter()
        .find(|(name, _)| name == "manifest.json")
        .map(|(_, data)| data)
        .ok_or_else(|| invalid("App data package is missing manifest.json"))?;
    let manifest: Value = serde_json::from_slice(manifest_bytes)
        .map_err(|_| invalid("App data manifest is invalid JSON"))?;
    if manifest.get("format").and_then(Value::as_str) != Some("emuframework-app-data")
        || manifest.get("schemaVersion").and_then(Value::as_i64) != Some(1)
    {
        return Err(invalid("Unsupported app data package"));
    }
    let package_app = manifest.get("app").and_then(Value::as_str).unwrap_or("");
    if package_app != app {
        return Err(invalid(&format!(
            "Package belongs to app '{package_app}', not '{app}'"
        )));
    }
    let frame_version = manifest
        .get("frameworkVersion")
        .and_then(Value::as_str)
        .unwrap_or("0")
        .to_string();
    if newer_than_current(&frame_version) {
        return Err(invalid(&format!(
            "Package requires newer framework {frame_version}"
        )));
    }
    if !app_known(registry, app) {
        return Err(invalid(&format!("Unknown app '{app}'")));
    }
    let owned = owned_tables(registry, app);
    let listed = manifest
        .get("tables")
        .and_then(Value::as_array)
        .ok_or_else(|| invalid("Unsupported app data package"))?;
    let mut listed_names: Vec<String> = listed
        .iter()
        .filter_map(|item| item.get("name").and_then(Value::as_str).map(str::to_string))
        .collect();
    listed_names.sort();
    if listed_names != owned || listed.len() != owned.len() {
        return Err(invalid(
            "Package table set does not match the current app metadata",
        ));
    }
    let expected_files: std::collections::HashSet<String> = owned
        .iter()
        .map(|table| format!("tables/{table}.ndjson"))
        .collect();
    let files: std::collections::HashSet<String> = entries
        .iter()
        .map(|(name, _)| name.clone())
        .filter(|name| name != "manifest.json")
        .collect();
    if files != expected_files {
        return Err(invalid("Package files do not match its table manifest"));
    }
    let mut tables = Vec::new();
    for entry in listed {
        let name = entry
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let data = entries
            .iter()
            .find(|(file, _)| *file == format!("tables/{name}.ndjson"))
            .map(|(_, data)| data.as_slice())
            .ok_or_else(|| invalid("Package files do not match its table manifest"))?;
        if schema_hash(registry, &name).as_deref()
            != entry.get("schemaHash").and_then(Value::as_str)
        {
            return Err(invalid(&format!("Schema mismatch for {name}")));
        }
        let checksum = hex(&Sha256::digest(data));
        if entry.get("sha256").and_then(Value::as_str) != Some(checksum.as_str())
            || entry.get("bytes").and_then(Value::as_u64) != Some(data.len() as u64)
        {
            return Err(invalid(&format!("Checksum failed for {name}")));
        }
        let columns = columns_of(db, &name).map_err(|_| invalid("Unknown table in package"))?;
        let mut rows = Vec::new();
        for line in data
            .split(|byte| *byte == b'\n')
            .filter(|line| !line.is_empty())
        {
            let object = match serde_json::from_slice::<Value>(line) {
                Ok(Value::Object(object)) => object,
                _ => return Err(invalid(&format!("Invalid NDJSON for {name}"))),
            };
            if object.keys().any(|key| !columns.contains(key)) {
                return Err(invalid(&format!("Unknown column in {name}")));
            }
            rows.push(object);
        }
        if entry.get("rowCount").and_then(Value::as_u64) != Some(rows.len() as u64) {
            return Err(invalid(&format!("Row count mismatch for {name}")));
        }
        tables.push((name, rows));
    }
    check_references(db, registry, app, &tables)?;
    let encryption_key_matches =
        manifest.get("encryptionKeyId").and_then(Value::as_str) == Some(local_key_id);
    let mut unreadable_fields = Vec::new();
    if !encryption_key_matches {
        clear_unreadable(registry, &mut tables, &mut unreadable_fields);
    }
    Ok(Package {
        frame_version,
        exported_at: manifest
            .get("exportedAt")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        tables,
        encryption_key_matches,
        unreadable_fields,
    })
}

/// Values encrypted with another key cannot be read here, so none of them is stored.
/// Each encrypted field that held a value is named, and its values become empty.
fn clear_unreadable(
    registry: &Registry,
    tables: &mut [(String, Vec<Map<String, Value>>)],
    named: &mut Vec<String>,
) {
    for (table, rows) in tables.iter_mut() {
        let Some(meta) = registry.table(table) else {
            continue;
        };
        for field in meta.fields.iter().filter(|field| field.is_encrypted()) {
            let mut held = false;
            for row in rows.iter_mut() {
                if let Some(value) = row.get_mut(&field.name) {
                    if !value.is_null() && value.as_str() != Some("") {
                        held = true;
                    }
                    *value = Value::Null;
                }
            }
            let name = format!("{table}.{}", field.name);
            if held && !named.contains(&name) {
                named.push(name);
            }
        }
    }
}

/// Reference fields of owned tables, and of other tables that point into the app.
fn reference_fields(registry: &Registry) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    for table in registry.all_tables() {
        let Ok(value) = serde_json::to_value(table) else {
            continue;
        };
        for field in value
            .get("fields")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if field.get("type").and_then(Value::as_str) != Some("reference") {
                continue;
            }
            let (Some(name), Some(target)) = (
                field.get("name").and_then(Value::as_str),
                field.pointer("/reference/table").and_then(Value::as_str),
            ) else {
                continue;
            };
            out.push((table.name.clone(), name.to_string(), target.to_string()));
        }
    }
    out
}

fn check_references(
    db: &Connection,
    registry: &Registry,
    app: &str,
    tables: &[(String, Vec<Map<String, Value>>)],
) -> Result<(), FileError> {
    let owned = owned_tables(registry, app);
    let incoming_ids = |table: &str| -> Option<std::collections::HashSet<i64>> {
        tables
            .iter()
            .find(|(name, _)| name == table)
            .map(|(_, rows)| {
                rows.iter()
                    .filter_map(|row| row.get("id").and_then(Value::as_i64))
                    .collect()
            })
    };
    for (table, field, target) in reference_fields(registry) {
        let owned_source = owned.contains(&table);
        let owned_target = owned.contains(&target);
        if owned_source {
            if let Some((_, rows)) = tables.iter().find(|(name, _)| *name == table) {
                let target_ids: std::collections::HashSet<i64> = if owned_target {
                    incoming_ids(&target).unwrap_or_default()
                } else {
                    std::collections::HashSet::new()
                };
                for row in rows {
                    let Some(value) = row.get(&field).and_then(Value::as_i64) else {
                        continue;
                    };
                    if owned_target {
                        if !target_ids.contains(&value) {
                            return Err(invalid(&format!(
                                "{table}.{field} references missing {target}#{value}"
                            )));
                        }
                    } else if !external_exists(db, &target, value)? {
                        return Err(invalid(&format!(
                            "{table}.{field} references missing external {target}#{value}"
                        )));
                    }
                }
            }
        } else if owned_target {
            let live = live_references(db, &table, &field)?;
            let incoming = incoming_ids(&target).unwrap_or_default();
            if live.iter().any(|value| !incoming.contains(value)) {
                return Err(invalid(&format!(
                    "{table}.{field} references records that would be removed"
                )));
            }
        }
    }
    Ok(())
}

fn external_exists(db: &Connection, table: &str, id: i64) -> Result<bool, FileError> {
    let sql = format!(
        "SELECT 1 FROM \"{}\" WHERE id = ?1",
        safe_ident(table).map_err(|_| invalid("Unknown table"))?
    );
    db.query_row(&sql, [id], |_| Ok(()))
        .optional()
        .map(|found| found.is_some())
        .map_err(|_| invalid("Unknown table in package"))
}

fn live_references(db: &Connection, table: &str, field: &str) -> Result<Vec<i64>, FileError> {
    let sql = format!(
        "SELECT DISTINCT \"{}\" FROM \"{}\" WHERE \"{}\" IS NOT NULL",
        safe_ident(field).map_err(|_| invalid("Unknown field"))?,
        safe_ident(table).map_err(|_| invalid("Unknown table"))?,
        field
    );
    let mut stmt = db
        .prepare(&sql)
        .map_err(|_| invalid("Unknown table in package"))?;
    let values = stmt
        .query_map([], |row| row.get::<_, i64>(0))
        .map_err(|_| invalid("Unknown table in package"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| invalid("Unknown table in package"))?;
    Ok(values)
}

/// Converts a JSON cell to a bound SQL value.
fn bind(value: &Value) -> Sql {
    match value {
        Value::Null => Sql::Null,
        Value::Bool(flag) => Sql::Integer(i64::from(*flag)),
        Value::Number(number) => match number.as_i64() {
            Some(integer) => Sql::Integer(integer),
            None => Sql::Real(number.as_f64().unwrap_or(0.0)),
        },
        Value::String(text) => Sql::Text(text.clone()),
        other => Sql::Text(other.to_string()),
    }
}

/// Replaces (or with no rows, deletes) every owned table of the app, all in one transaction.
/// Returns the deleted and inserted counts per table.
pub fn replace(
    db: &Connection,
    registry: &Registry,
    app: &str,
    package: &Package,
    action: &str,
    actor: &str,
    now: i64,
) -> Result<Vec<(String, i64, i64)>, DataError> {
    db.execute_batch("PRAGMA defer_foreign_keys = ON")
        .map_err(|_| DataError::Internal)?;
    let mut report = Vec::new();
    let owned = owned_tables(registry, app);
    for table in owned.iter().rev() {
        let deleted = db
            .execute(&format!("DELETE FROM \"{}\"", safe_ident(table)?), [])
            .map_err(|_| DataError::Internal)? as i64;
        report.push((table.clone(), deleted, 0));
    }
    for (table, rows) in &package.tables {
        let mut inserted = 0_i64;
        for row in rows {
            let columns: Vec<&String> = row.keys().collect();
            let names = columns
                .iter()
                .map(|name| format!("\"{}\"", safe_ident(name).unwrap_or("")))
                .collect::<Vec<_>>()
                .join(", ");
            let marks = (1..=columns.len())
                .map(|i| format!("?{i}"))
                .collect::<Vec<_>>()
                .join(", ");
            let sql = format!(
                "INSERT INTO \"{}\" ({names}) VALUES ({marks})",
                safe_ident(table)?
            );
            let values: Vec<Sql> = columns.iter().map(|name| bind(&row[*name])).collect();
            db.execute(&sql, params_from_iter(values))
                .map_err(|_| DataError::Internal)?;
            inserted += 1;
        }
        if let Some(entry) = report.iter_mut().find(|(name, _, _)| name == table) {
            entry.2 = inserted;
        }
    }
    let violations: i64 = db
        .query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| {
            row.get(0)
        })
        .map_err(|_| DataError::Internal)?;
    if violations > 0 {
        return Err(DataError::Invalid(
            "Imported data failed foreign-key integrity validation".into(),
        ));
    }
    let detail = json!({
        "tables": report.iter().map(|(name, deleted, inserted)| json!({"name": name, "deleted": deleted, "inserted": inserted})).collect::<Vec<_>>(),
    });
    db.execute(
        "INSERT INTO FW_AppDataAudit(appName, action, detailJson, createdAt, createdBy) VALUES(?1, ?2, ?3, ?4, ?5)",
        rusqlite::params![app, action, detail.to_string(), now, actor],
    )
    .map_err(|_| DataError::Internal)?;
    Ok(report)
}

/// Owned tables still referenced from outside the app block a delete.
pub fn delete_blockers(
    db: &Connection,
    registry: &Registry,
    app: &str,
) -> Result<Vec<String>, DataError> {
    let owned = owned_tables(registry, app);
    let mut blockers = Vec::new();
    for (table, field, target) in reference_fields(registry) {
        if owned.contains(&table) || !owned.contains(&target) {
            continue;
        }
        let count: i64 = db
            .query_row(
                &format!(
                    "SELECT COUNT(*) FROM \"{}\" WHERE \"{}\" IS NOT NULL",
                    safe_ident(&table)?,
                    safe_ident(&field)?
                ),
                [],
                |row| row.get(0),
            )
            .map_err(|_| DataError::Internal)?;
        if count > 0 {
            blockers.push(format!("{table}.{field} ({count})"));
        }
    }
    Ok(blockers)
}

/// Stores a validated package as a preview bound to the account.
pub fn store_preview(
    db: &Connection,
    account_id: i64,
    app: &str,
    bytes: &[u8],
    now: i64,
) -> Result<(String, i64), DataError> {
    db.execute("DELETE FROM FW_DataPreview WHERE expiresAt < ?1", [now])
        .map_err(|_| DataError::Internal)?;
    let id = crate::data::files::new_id();
    let expires = now + PREVIEW_TTL_SECS;
    db.execute(
        "INSERT INTO FW_DataPreview(previewId, accountId, kind, scope, payload, expiresAt) VALUES(?1, ?2, 'app-data', ?3, ?4, ?5)",
        rusqlite::params![id, account_id, app, bytes, expires],
    )
    .map_err(|_| DataError::Internal)?;
    Ok((id, expires))
}

/// Takes a preview for this account and app. Missing, expired, or another account's
/// preview all return `None`, so callers answer the same way for each.
pub fn take_preview(
    db: &Connection,
    id: &str,
    account_id: i64,
    app: &str,
    now: i64,
) -> Result<Option<Vec<u8>>, DataError> {
    db.execute("DELETE FROM FW_DataPreview WHERE expiresAt < ?1", [now])
        .map_err(|_| DataError::Internal)?;
    let row: Option<Vec<u8>> = db
        .query_row(
            "SELECT payload FROM FW_DataPreview WHERE previewId = ?1 AND accountId = ?2 AND scope = ?3 AND kind = 'app-data'",
            rusqlite::params![id, account_id, app],
            |row| row.get(0),
        )
        .optional()
        .map_err(|_| DataError::Internal)?;
    Ok(row)
}

/// Removes a preview once it has been used.
pub fn drop_preview(db: &Connection, id: &str) -> Result<(), DataError> {
    db.execute("DELETE FROM FW_DataPreview WHERE previewId = ?1", [id])
        .map(|_| ())
        .map_err(|_| DataError::Internal)
}

/// Preview payload returned to the caller.
pub fn preview_summary(db: &Connection, package: &Package) -> Result<Vec<Value>, DataError> {
    let mut out = Vec::new();
    for (name, rows) in &package.tables {
        out.push(
            json!({"name": name, "currentRows": row_count(db, name)?, "incomingRows": rows.len()}),
        );
    }
    Ok(out)
}

pub fn warning() -> &'static str {
    REPLACE_WARNING
}

pub fn recent_operation(db: &Connection, app: &str) -> Result<Option<(i64, String)>, DataError> {
    db.query_row(
        "SELECT createdAt, action FROM FW_AppDataAudit WHERE appName = ?1 ORDER BY id DESC LIMIT 1",
        [app],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .optional()
    .map_err(|_| DataError::Internal)
}

/// Records an export or delete. Replace records its own row inside its transaction.
pub fn audit(
    db: &Connection,
    app: &str,
    action: &str,
    detail: &Value,
    actor: &str,
    now: i64,
) -> Result<(), DataError> {
    db.execute(
        "INSERT INTO FW_AppDataAudit(appName, action, detailJson, createdAt, createdBy) VALUES(?1, ?2, ?3, ?4, ?5)",
        rusqlite::params![app, action, detail.to_string(), now, actor],
    )
    .map(|_| ())
    .map_err(|_| DataError::Internal)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preview_db() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE FW_DataPreview (
                previewId TEXT PRIMARY KEY, accountId INTEGER NOT NULL,
                kind TEXT NOT NULL, scope TEXT NOT NULL, payload BLOB NOT NULL,
                expiresAt INTEGER NOT NULL);",
        )
        .unwrap();
        db
    }

    #[test]
    fn a_preview_is_bound_to_its_account_app_and_expiry() {
        let db = preview_db();
        let (id, _) = store_preview(&db, 1, "sales", b"package", 1_000).unwrap();
        assert_eq!(
            take_preview(&db, &id, 1, "sales", 1_001).unwrap(),
            Some(b"package".to_vec())
        );
        assert_eq!(
            take_preview(&db, &id, 2, "sales", 1_001).unwrap(),
            None,
            "other account"
        );
        assert_eq!(
            take_preview(&db, &id, 1, "other", 1_001).unwrap(),
            None,
            "other app"
        );
        assert_eq!(
            take_preview(&db, &id, 1, "sales", 1_000 + PREVIEW_TTL_SECS + 1).unwrap(),
            None,
            "expired"
        );
        drop_preview(&db, &id).unwrap();
        let (id, _) = store_preview(&db, 1, "sales", b"again", 2_000).unwrap();
        drop_preview(&db, &id).unwrap();
        assert_eq!(
            take_preview(&db, &id, 1, "sales", 2_001).unwrap(),
            None,
            "used"
        );
    }

    #[test]
    fn versions_compare_numerically() {
        assert!(newer_than_current("999.0.0"));
        assert!(!newer_than_current(env!("CARGO_PKG_VERSION")));
        assert!(!newer_than_current("0.1"));
        assert!(newer_than_current("v999.0.0.1"));
    }
}
