//! Stored data checked against today's metadata, for the owner. Only table
//! names, record ids, field names and the kind of problem leave this module.
use super::query::storage_field;
use super::{DataError, DataPolicy};
use crate::meta::{FieldMeta, Registry, TableMeta};
use rusqlite::Connection;
use rusqlite::types::ValueRef;
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct Violation {
    pub table: String,
    pub id: i64,
    pub field: String,
    pub issue: String,
}

fn quote(name: &str) -> Result<String, DataError> {
    if name.is_empty() || name.contains(['"', '\0']) {
        return Err(DataError::Internal);
    }
    Ok(format!("\"{name}\""))
}

/// Encrypted values are never read, so those fields are never checked.
fn checked(field: &FieldMeta) -> bool {
    !field.is_encrypted()
        && (field.mandatory == Some(true)
            || field.max_length.is_some()
            || matches!(
                field.field_type.as_str(),
                "date" | "int" | "real" | "enum" | "reference"
            ))
}

/// The business tables that have something to check.
pub fn tables(registry: &Registry) -> Vec<String> {
    registry
        .all_tables()
        .into_iter()
        .filter(|table| !table.name.starts_with("FW_") && table.fields.iter().any(checked))
        .map(|table| table.name.clone())
        .collect()
}

fn issue(
    db: &Connection,
    registry: &Registry,
    field: &FieldMeta,
    value: ValueRef<'_>,
) -> Result<Option<String>, DataError> {
    let text = match value {
        ValueRef::Text(bytes) => std::str::from_utf8(bytes).ok(),
        _ => None,
    };
    let empty = matches!(value, ValueRef::Null) || text == Some("");
    if field.mandatory == Some(true) && empty {
        return Ok(Some("is mandatory".into()));
    }
    if matches!(value, ValueRef::Null) {
        return Ok(None);
    }
    let kind = field.field_type.as_str();
    if kind == "date" && text.is_some_and(has_time) {
        return Ok(Some("contains a timestamp instead of a date".into()));
    }
    if let (Some(limit), Some(text)) = (field.max_length, text)
        && text.encode_utf16().count() as i64 > limit
    {
        return Ok(Some(format!("exceeds maxLength {limit}")));
    }
    let number = match value {
        ValueRef::Integer(number) => Some(number as f64),
        ValueRef::Real(number) => Some(number),
        _ => None,
    };
    if kind == "int" && !number.is_some_and(|number| number.fract() == 0.0) {
        return Ok(Some("is not an integer".into()));
    }
    if matches!(kind, "real" | "enum" | "reference") && !number.is_some_and(f64::is_finite) {
        return Ok(Some("is not a finite number".into()));
    }
    if kind == "enum"
        && let Some(definition) = field
            .enum_name
            .as_deref()
            .and_then(|name| registry.enum_def(name))
        && !definition
            .values
            .iter()
            .any(|entry| Some(entry.value as f64) == number)
    {
        return Ok(Some("is not a valid enum value".into()));
    }
    if kind == "reference"
        && let Some(target) = field
            .reference
            .as_ref()
            .and_then(|reference| registry.table(&reference.table))
    {
        let sql = format!("SELECT 1 FROM {} WHERE id=?1", quote(&target.name)?);
        let found = db
            .prepare_cached(&sql)
            .and_then(|mut statement| statement.exists([number.unwrap_or_default()]))
            .map_err(|_| DataError::Internal)?;
        if !found {
            return Ok(Some("references a missing record".into()));
        }
    }
    Ok(None)
}

/// `YYYY-MM-DD` followed by a time of day.
fn has_time(text: &str) -> bool {
    let bytes = text.as_bytes();
    let shape = b"dddd-dd-dd_dd:";
    bytes.len() >= shape.len()
        && shape.iter().zip(bytes).all(|(want, have)| match want {
            b'd' => have.is_ascii_digit(),
            b'_' => matches!(have, b'T' | b' '),
            other => have == other,
        })
}

/// The problems of the next `limit` records after `after`, and the id to
/// continue from. `None` when the table is done.
pub fn check_rows(
    db: &Connection,
    registry: &Registry,
    policy: &DataPolicy<'_>,
    table: &str,
    after: i64,
    limit: i64,
) -> Result<(Vec<Violation>, Option<i64>), DataError> {
    if !policy.owner {
        return Err(DataError::Forbidden);
    }
    let meta: &TableMeta = registry.table(table).ok_or(DataError::NotFound)?;
    let fields: Vec<&FieldMeta> = meta.fields.iter().filter(|field| checked(field)).collect();
    let mut columns = vec!["id".to_string()];
    for field in &fields {
        columns.push(quote(&storage_field(&field.name))?);
    }
    let sql = format!(
        "SELECT {} FROM {} WHERE id>?1 ORDER BY id LIMIT ?2",
        columns.join(", "),
        quote(&meta.name)?
    );
    let failed = |_| DataError::Internal;
    let mut statement = db.prepare(&sql).map_err(failed)?;
    let mut rows = statement.query([after, limit]).map_err(failed)?;
    let mut found = Vec::new();
    let (mut count, mut last) = (0, after);
    while let Some(row) = rows.next().map_err(failed)? {
        last = row.get(0).map_err(failed)?;
        count += 1;
        for (index, field) in fields.iter().enumerate() {
            let value = row.get_ref(index + 1).map_err(failed)?;
            if let Some(issue) = issue(db, registry, field, value)? {
                found.push(Violation {
                    table: meta.name.clone(),
                    id: last,
                    field: field.name.clone(),
                    issue,
                });
            }
        }
    }
    Ok((found, (count == limit).then_some(last)))
}
