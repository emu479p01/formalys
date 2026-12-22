//! Additive physical table sync. Runs inside the metadata apply transaction.
use super::crypto::FieldEncryption;
use crate::meta::{ApplyHook, FieldMeta, HookRefusal, Registry, TableMeta};
use rusqlite::{OptionalExtension, Transaction, params};
use std::path::PathBuf;

pub struct TableSyncHook {
    pub state_dir: PathBuf,
}

impl ApplyHook for TableSyncHook {
    fn apply(
        &self,
        tx: &Transaction<'_>,
        before: &Registry,
        after: &Registry,
    ) -> Result<(), HookRefusal> {
        let crypto = FieldEncryption::open(&self.state_dir, Some(tx))?;
        let recorded: Option<String> = tx
            .query_row(
                "SELECT key_id FROM FW_EncryptionKey WHERE id=1",
                [],
                |row| row.get(0),
            )
            .optional()
            .map_err(|err| err.to_string())?;
        match recorded {
            Some(existing) if existing != crypto.key_id() => {
                return Err(
                    "The field encryption key file field-encryption.key does not match the key recorded for this instance"
                        .to_string()
                        .into(),
                );
            }
            Some(_) => {}
            None => {
                tx.execute(
                    "INSERT INTO FW_EncryptionKey(id, key_id) VALUES(1, ?1)",
                    params![crypto.key_id()],
                )
                .map_err(|err| err.to_string())?;
            }
        }
        for table in after.all_tables() {
            preflight_aliases(tx, &table.name)?;
        }
        for table in after.all_tables() {
            sync_table(tx, table, before.table(&table.name), &crypto)?;
        }
        Ok(())
    }
}

fn quote(name: &str) -> Result<String, String> {
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err("Invalid identifier".into());
    }
    Ok(format!("\"{name}\""))
}

fn sql_type(field: &FieldMeta) -> &'static str {
    match field.field_type.as_str() {
        "int" | "boolean" | "enum" | "reference" => "INTEGER",
        "real" => "REAL",
        _ => "TEXT",
    }
}

fn unique_boolean_fields(table: &TableMeta) -> Vec<String> {
    table
        .indexes
        .as_ref()
        .into_iter()
        .flatten()
        .filter(|index| index.unique == Some(true))
        .flat_map(|index| index.fields.clone())
        .collect()
}

fn boolean_default(table: &TableMeta, field: &FieldMeta) -> String {
    if field.field_type != "boolean" {
        return String::new();
    }
    if unique_boolean_fields(table)
        .iter()
        .any(|name| name == &field.name)
    {
        return String::new();
    }
    let value = match &field.default {
        Some(serde_json::Value::Bool(true)) => 1,
        Some(serde_json::Value::Number(number)) if number.as_i64() == Some(1) => 1,
        _ => 0,
    };
    format!(" DEFAULT {value}")
}

fn preflight_aliases(tx: &Transaction<'_>, table: &str) -> Result<(), String> {
    if !table_exists(tx, table)? {
        return Ok(());
    }
    let columns = existing_columns(tx, table)?;
    let collisions: Vec<String> = columns
        .into_iter()
        .filter(|column| {
            matches!(
                column.to_ascii_lowercase().as_str(),
                "sys_createdby" | "sys_createdat" | "sys_modifiedby" | "sys_modifiedat"
            )
        })
        .collect();
    if collisions.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "{table}: reserved audit aliases collide with stored columns: {}",
            collisions.join(", ")
        ))
    }
}

fn assert_reattachable(tx: &Transaction<'_>, table: &TableMeta) -> Result<(), HookRefusal> {
    let ident = quote(&table.name)?;
    let mut stmt = tx
        .prepare(&format!("PRAGMA table_info({ident})"))
        .map_err(|err| err.to_string())?;
    let columns: Vec<(String, String)> = stmt
        .query_map([], |row| Ok((row.get(1)?, row.get(2)?)))
        .map_err(|err| err.to_string())?
        .collect::<Result<_, _>>()
        .map_err(|err| err.to_string())?;
    for field in &table.fields {
        let Some((_, sql_ty)) = columns.iter().find(|(name, _)| name == &field.name) else {
            continue;
        };
        if !sql_ty.eq_ignore_ascii_case(sql_type(field)) {
            return Err(HookRefusal::conflict(format!(
                "Table '{}' cannot be reattached because column types changed; purge the orphan first",
                table.name
            )));
        }
        let encrypted_now = field.is_encrypted();
        let held = column_holds_ciphertext_flag(tx, &table.name, &field.name)?;
        let plain = column_holds_plaintext(tx, &table.name, &field.name)?;
        if (encrypted_now && plain) || (!encrypted_now && held) {
            return Err(HookRefusal::conflict(format!(
                "Table '{}' cannot be reattached because encryption changed; purge the orphan first",
                table.name
            )));
        }
    }
    Ok(())
}

fn column_holds_ciphertext_flag(
    tx: &Transaction<'_>,
    table: &str,
    field: &str,
) -> Result<bool, String> {
    let ident = quote(table)?;
    let column = quote(field)?;
    let mut stmt = tx
        .prepare(&format!("SELECT {column} FROM {ident}"))
        .map_err(|err| err.to_string())?;
    let rows = stmt
        .query_map([], |row| row.get::<_, Option<String>>(0))
        .map_err(|err| err.to_string())?;
    for row in rows {
        if let Some(value) = row.map_err(|err| err.to_string())?
            && value.starts_with("v1:")
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn column_holds_plaintext(tx: &Transaction<'_>, table: &str, field: &str) -> Result<bool, String> {
    let ident = quote(table)?;
    let column = quote(field)?;
    let mut stmt = tx
        .prepare(&format!("SELECT {column} FROM {ident}"))
        .map_err(|err| err.to_string())?;
    let rows = stmt
        .query_map([], |row| row.get::<_, Option<String>>(0))
        .map_err(|err| err.to_string())?;
    for row in rows {
        if let Some(value) = row.map_err(|err| err.to_string())?
            && !value.is_empty()
            && !value.starts_with("v1:")
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn column_holds_ciphertext(
    tx: &Transaction<'_>,
    table: &str,
    field: &str,
    crypto: &FieldEncryption,
) -> Result<bool, String> {
    let ident = quote(table)?;
    let column = quote(field)?;
    let mut stmt = tx
        .prepare(&format!("SELECT {column} FROM {ident}"))
        .map_err(|err| err.to_string())?;
    let rows = stmt
        .query_map([], |row| row.get::<_, Option<String>>(0))
        .map_err(|err| err.to_string())?;
    for row in rows {
        if let Some(value) = row.map_err(|err| err.to_string())?
            && crypto.is_encrypted(&value)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn table_exists(tx: &Transaction<'_>, name: &str) -> Result<bool, String> {
    tx.query_row(
        "SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?1",
        params![name],
        |_| Ok(true),
    )
    .or_else(|err| match err {
        rusqlite::Error::QueryReturnedNoRows => Ok(false),
        other => Err(other.to_string()),
    })
}

fn existing_columns(tx: &Transaction<'_>, table: &str) -> Result<Vec<String>, String> {
    let ident = quote(table)?;
    let mut stmt = tx
        .prepare(&format!("PRAGMA table_info({ident})"))
        .map_err(|err| err.to_string())?;
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|err| err.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|err| err.to_string())
}

fn sync_table(
    tx: &Transaction<'_>,
    table: &TableMeta,
    before: Option<&TableMeta>,
    crypto: &FieldEncryption,
) -> Result<(), HookRefusal> {
    let ident = quote(&table.name)?;
    if !table_exists(tx, &table.name)? {
        let mut cols = vec![
            "id INTEGER PRIMARY KEY AUTOINCREMENT".into(),
            "FW_RowVersion INTEGER NOT NULL DEFAULT 1".into(),
            "createdAt TEXT".into(),
            "createdBy TEXT".into(),
            "modifiedAt TEXT".into(),
            "modifiedBy TEXT".into(),
        ];
        for field in &table.fields {
            cols.push(format!(
                "{} {}{}",
                quote(&field.name)?,
                sql_type(field),
                boolean_default(table, field)
            ));
        }
        tx.execute_batch(&format!("CREATE TABLE {ident} ({})", cols.join(", ")))
            .map_err(|err| err.to_string())?;
    } else {
        if before.is_none() {
            assert_reattachable(tx, table)?;
        }
        let existing = existing_columns(tx, &table.name)?;
        for column in [
            "FW_RowVersion",
            "createdAt",
            "createdBy",
            "modifiedAt",
            "modifiedBy",
        ] {
            if !existing.iter().any(|name| name == column) {
                let definition = if column == "FW_RowVersion" {
                    "INTEGER NOT NULL DEFAULT 1"
                } else {
                    "TEXT"
                };
                tx.execute_batch(&format!(
                    "ALTER TABLE {ident} ADD COLUMN {column} {definition}"
                ))
                .map_err(|err| err.to_string())?;
            }
        }
        for field in &table.fields {
            if !existing.iter().any(|name| name == &field.name) {
                tx.execute_batch(&format!(
                    "ALTER TABLE {ident} ADD COLUMN {} {}{}",
                    quote(&field.name)?,
                    sql_type(field),
                    boolean_default(table, field)
                ))
                .map_err(|err| err.to_string())?;
            }
        }
        if existing.iter().any(|name| name == "version")
            && !table.fields.iter().any(|field| field.name == "version")
        {
            tx.execute_batch(&format!(
                "UPDATE {ident} SET FW_RowVersion = COALESCE(FW_RowVersion, version)"
            ))
            .ok();
        }
        backfill_booleans(tx, table)?;
        migrate_encryption(tx, table, before, crypto)?;
        tx.execute(
            "DELETE FROM FW_OrphanTable WHERE name=?1",
            params![table.name],
        )
        .ok();
    }
    sync_indexes(tx, table)?;
    Ok(())
}

fn backfill_booleans(tx: &Transaction<'_>, table: &TableMeta) -> Result<(), String> {
    let unique = unique_boolean_fields(table);
    let fields: Vec<&FieldMeta> = table
        .fields
        .iter()
        .filter(|field| {
            field.field_type == "boolean" && !unique.iter().any(|name| name == &field.name)
        })
        .collect();
    if fields.is_empty() {
        return Ok(());
    }
    let ident = quote(&table.name)?;
    let sets = fields
        .iter()
        .map(|field| quote(&field.name).map(|name| format!("{name} = COALESCE({name}, 0)")))
        .collect::<Result<Vec<_>, _>>()?
        .join(", ");
    let pred = fields
        .iter()
        .map(|field| quote(&field.name).map(|name| format!("{name} IS NULL")))
        .collect::<Result<Vec<_>, _>>()?
        .join(" OR ");
    tx.execute_batch(&format!("UPDATE {ident} SET {sets} WHERE {pred}"))
        .map_err(|err| err.to_string())?;
    Ok(())
}

fn migrate_encryption(
    tx: &Transaction<'_>,
    table: &TableMeta,
    before: Option<&TableMeta>,
    crypto: &FieldEncryption,
) -> Result<(), String> {
    let ident = quote(&table.name)?;
    for field in &table.fields {
        let was = if let Some(previous) = before {
            previous
                .fields
                .iter()
                .find(|item| item.name == field.name)
                .is_some_and(FieldMeta::is_encrypted)
        } else {
            column_holds_ciphertext(tx, &table.name, &field.name, crypto)?
        };
        if field.is_encrypted() == was {
            continue;
        }
        let column = quote(&field.name)?;
        let mut stmt = tx
            .prepare(&format!("SELECT id, {column} FROM {ident}"))
            .map_err(|err| err.to_string())?;
        let rows: Vec<(i64, Option<String>)> = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(|err| err.to_string())?
            .collect::<Result<_, _>>()
            .map_err(|err| err.to_string())?;
        drop(stmt);
        for (id, value) in rows {
            let Some(value) = value else { continue };
            let next = if field.is_encrypted() {
                crypto.encrypt_if_plain(&value)?
            } else if crypto.is_encrypted(&value) {
                crypto.decrypt(&value)?
            } else {
                value
            };
            tx.execute(
                &format!("UPDATE {ident} SET {column} = ?1 WHERE id = ?2"),
                params![next, id],
            )
            .map_err(|err| err.to_string())?;
        }
    }
    Ok(())
}

fn sync_indexes(tx: &Transaction<'_>, table: &TableMeta) -> Result<(), String> {
    let mut declared = Vec::new();
    for index in table.indexes.iter().flatten() {
        let name = format!("{}_{}", table.name, index.name);
        declared.push(name.clone());
        let unique = if index.unique == Some(true) {
            "UNIQUE "
        } else {
            ""
        };
        let fields = index
            .fields
            .iter()
            .map(|field| quote(field))
            .collect::<Result<Vec<_>, _>>()?
            .join(", ");
        let definition = format!(
            "CREATE {unique}INDEX {} ON {} ({fields})",
            quote(&name)?,
            quote(&table.name)?
        );
        let existing: Option<String> = tx
            .query_row(
                "SELECT sql FROM sqlite_schema WHERE type='index' AND name=?1 AND tbl_name=?2",
                params![name, table.name],
                |row| row.get(0),
            )
            .ok();
        let owned: Option<String> = tx
            .query_row(
                "SELECT definition FROM FW_ManagedIndex WHERE tableName=?1 AND indexName=?2",
                params![table.name, name],
                |row| row.get(0),
            )
            .ok();
        if existing.as_deref() == Some(definition.as_str()) {
            tx.execute(
                "INSERT OR REPLACE INTO FW_ManagedIndex(tableName, indexName, definition) VALUES(?1, ?2, ?3)",
                params![table.name, name, definition],
            )
            .map_err(|err| err.to_string())?;
            continue;
        }
        if let Some(sql) = existing.as_deref() {
            let managed = owned.as_deref() == Some(sql) || owned.is_none() && sql == definition;
            if owned.is_some() && owned.as_deref() != Some(sql) {
                return Err(format!("index {name} exists but is not framework-managed"));
            }
            if owned.is_none() && sql != definition {
                return Err(format!("index {name} exists but is not framework-managed"));
            }
            let _ = managed;
            tx.execute_batch(&format!("DROP INDEX {}", quote(&name)?))
                .map_err(|err| err.to_string())?;
        }
        tx.execute_batch(&definition)
            .map_err(|err| err.to_string())?;
        tx.execute(
            "INSERT OR REPLACE INTO FW_ManagedIndex(tableName, indexName, definition) VALUES(?1, ?2, ?3)",
            params![table.name, name, definition],
        )
        .map_err(|err| err.to_string())?;
    }
    let mut stmt = tx
        .prepare("SELECT indexName, definition FROM FW_ManagedIndex WHERE tableName=?1")
        .map_err(|err| err.to_string())?;
    let managed: Vec<(String, String)> = stmt
        .query_map(params![table.name], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(|err| err.to_string())?
        .collect::<Result<_, _>>()
        .map_err(|err| err.to_string())?;
    drop(stmt);
    for (index_name, definition) in managed {
        if !declared.iter().any(|name| name == &index_name) {
            let current: Option<String> = tx
                .query_row(
                    "SELECT sql FROM sqlite_schema WHERE type='index' AND name=?1 AND tbl_name=?2",
                    params![index_name, table.name],
                    |row| row.get(0),
                )
                .ok();
            if current.as_deref() == Some(definition.as_str()) {
                tx.execute_batch(&format!("DROP INDEX IF EXISTS {}", quote(&index_name)?))
                    .map_err(|err| err.to_string())?;
            }
            tx.execute(
                "DELETE FROM FW_ManagedIndex WHERE tableName=?1 AND indexName=?2",
                params![table.name, index_name],
            )
            .map_err(|err| err.to_string())?;
        }
    }
    Ok(())
}
