//! P7 part 5: archive policies, archive runs, the catalogue in the main database,
//! and restore. An archived document is written as a JSON payload under the archive
//! directory, its attachment files are copied there, and the live rows are removed in
//! the same transaction as the catalogue row. Restore reads the payload back only
//! after its checksum and columns match the current schema.
use crate::data::appdata::{columns_of, safe_ident, sql_to_json};
use crate::data::exchange::{EntityDef, entity_def};
use crate::data::files;
use crate::data::record::{DataError, format_utc_public};
use crate::meta::Registry;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::path::{Component, Path, PathBuf};

pub const DEFAULT_TIMEZONE: &str = "Asia/Bangkok";

/// Archive storage root, next to the live file storage.
pub fn root(state_dir: &Path) -> PathBuf {
    state_dir.join("archive")
}

/// A stored policy row, as the engine reads it.
#[derive(Debug, Clone)]
pub struct Policy {
    pub entity: String,
    pub enabled: bool,
    pub business_date_field: String,
    pub age_days: i64,
    pub batch_size: i64,
    pub include_attachments: bool,
    pub schedule: String,
    pub weekday: i64,
    pub timezone: String,
}

/// A schedule time zone: an IANA name such as `Asia/Bangkok` (with its daylight saving
/// rules), or a fixed offset such as `+05:30`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zone {
    Named(chrono_tz::Tz),
    /// Offset from UTC in minutes.
    Fixed(i64),
}

pub fn zone_of(timezone: &str) -> Option<Zone> {
    let bytes = timezone.as_bytes();
    if bytes.len() == 6 && (bytes[0] == b'+' || bytes[0] == b'-') {
        let sign = if bytes[0] == b'+' { 1 } else { -1 };
        let (hours, minutes) = timezone[1..].split_once(':')?;
        let hours: i64 = hours.parse().ok()?;
        let minutes: i64 = minutes.parse().ok()?;
        return (hours <= 14 && minutes < 60).then_some(Zone::Fixed(sign * (hours * 60 + minutes)));
    }
    timezone.parse::<chrono_tz::Tz>().ok().map(Zone::Named)
}

fn number(body: &Value, key: &str, default: f64, label: &str) -> Result<f64, DataError> {
    match body.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(value) => value
            .as_f64()
            .filter(|number| number.is_finite())
            .ok_or_else(|| DataError::Invalid(format!("{label} must be a number"))),
    }
}

/// Validates a policy body and returns the normalised policy, as Emu does.
pub fn validate_policy(
    registry: &Registry,
    entity: &str,
    body: &Value,
) -> Result<Policy, DataError> {
    let meta = registry.data_entity(entity).ok_or(DataError::NotFound)?;
    if meta.archive_eligible != Some(true) {
        return Err(DataError::Invalid(format!(
            "Data Entity '{entity}' is not eligible for archive"
        )));
    }
    let business_date_field = body
        .get("businessDateField")
        .and_then(Value::as_str)
        .or(meta.business_date_field.as_deref())
        .unwrap_or("")
        .to_string();
    if !meta.fields.contains(&business_date_field) {
        return Err(DataError::Invalid(
            "Business date must be an exported root field".into(),
        ));
    }
    let root = registry
        .table(&meta.root_table)
        .ok_or(DataError::NotFound)?;
    let kind = root
        .fields
        .iter()
        .find(|field| field.name == business_date_field)
        .map(|field| field.field_type.as_str());
    if !matches!(kind, Some("date" | "datetime")) {
        return Err(DataError::Invalid(
            "Business date field must be date or datetime".into(),
        ));
    }
    let schedule = body
        .get("schedule")
        .and_then(Value::as_str)
        .unwrap_or("weekly")
        .to_string();
    if schedule != "daily" && schedule != "weekly" {
        return Err(DataError::Invalid(
            "Schedule must be daily or weekly".into(),
        ));
    }
    let timezone = body
        .get("timezone")
        .and_then(Value::as_str)
        .unwrap_or(DEFAULT_TIMEZONE)
        .to_string();
    if zone_of(&timezone).is_none() {
        return Err(DataError::Invalid("Timezone is invalid".into()));
    }
    Ok(Policy {
        entity: entity.to_string(),
        enabled: body.get("enabled") != Some(&Value::Bool(false)),
        business_date_field,
        age_days: number(body, "ageDays", 365.0, "Age in days")?
            .trunc()
            .max(0.0) as i64,
        batch_size: number(body, "batchSize", 100.0, "Batch size")?
            .trunc()
            .clamp(1.0, 10_000.0) as i64,
        include_attachments: body.get("includeAttachments") != Some(&Value::Bool(false)),
        schedule,
        weekday: number(body, "weekday", 0.0, "Weekday")?
            .trunc()
            .clamp(0.0, 6.0) as i64,
        timezone,
    })
}

/// Stores a validated policy. The last run time is kept on update.
pub fn save_policy(
    db: &Connection,
    policy: &Policy,
    actor: &str,
    now: i64,
) -> Result<(), DataError> {
    db.execute(
        "INSERT INTO FW_ArchivePolicy(entityName, enabled, businessDateField, ageDays, batchSize, includeAttachments,
             schedule, weekday, timezone, createdAt, createdBy, modifiedAt, modifiedBy)
         VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?10, ?11)
         ON CONFLICT(entityName) DO UPDATE SET enabled = ?2, businessDateField = ?3, ageDays = ?4,
             batchSize = ?5, includeAttachments = ?6, schedule = ?7, weekday = ?8, timezone = ?9,
             modifiedAt = ?10, modifiedBy = ?11",
        params![
            policy.entity,
            i64::from(policy.enabled),
            policy.business_date_field,
            policy.age_days,
            policy.batch_size,
            i64::from(policy.include_attachments),
            policy.schedule,
            policy.weekday,
            policy.timezone,
            now,
            actor
        ],
    )
    .map(|_| ())
    .map_err(|_| DataError::Internal)
}

/// A run instant as ISO-8601 UTC text with milliseconds, e.g. `2026-12-22T10:00:00.000Z`.
pub fn run_time_text(secs: i64) -> Option<String> {
    chrono::DateTime::from_timestamp(secs, 0)
        .map(|at| at.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string())
}

/// Reads a stored last run. Missing or unreadable text counts as never run.
pub fn parse_run_time(text: Option<&str>) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(text?)
        .ok()
        .map(|at| at.timestamp())
}

/// The stored policy for an entity, with its last run in epoch seconds.
pub fn load_policy(
    db: &Connection,
    entity: &str,
) -> Result<Option<(Policy, Option<i64>)>, DataError> {
    db.query_row(
        "SELECT entityName, enabled, businessDateField, ageDays, batchSize, includeAttachments, schedule, weekday, timezone, lastRunAt
         FROM FW_ArchivePolicy WHERE entityName = ?1",
        [entity],
        |row| {
            Ok((
                Policy {
                    entity: row.get(0)?,
                    enabled: row.get::<_, i64>(1)? != 0,
                    business_date_field: row.get(2)?,
                    age_days: row.get(3)?,
                    batch_size: row.get(4)?,
                    include_attachments: row.get::<_, i64>(5)? != 0,
                    schedule: row.get(6)?,
                    weekday: row.get(7)?,
                    timezone: row.get(8)?,
                },
                parse_run_time(row.get::<_, Option<String>>(9)?.as_deref()),
            ))
        },
    )
    .optional()
    .map_err(|_| DataError::Internal)
}

/// All policy rows, for the listing.
pub fn list_policies(db: &Connection) -> Result<Vec<Value>, DataError> {
    let mut stmt = db
        .prepare("SELECT entityName, enabled, businessDateField, ageDays, batchSize, includeAttachments, schedule, weekday, timezone, lastRunAt, createdAt, createdBy, modifiedAt, modifiedBy FROM FW_ArchivePolicy ORDER BY entityName")
        .map_err(|_| DataError::Internal)?;
    let rows = stmt
        .query_map([], |row| {
            Ok(json!({
                "entityName": row.get::<_, String>(0)?,
                "enabled": row.get::<_, i64>(1)?,
                "businessDateField": row.get::<_, String>(2)?,
                "ageDays": row.get::<_, i64>(3)?,
                "batchSize": row.get::<_, i64>(4)?,
                "includeAttachments": row.get::<_, i64>(5)?,
                "schedule": row.get::<_, String>(6)?,
                "weekday": row.get::<_, i64>(7)?,
                "timezone": row.get::<_, String>(8)?,
                "lastRunAt": row.get::<_, Option<String>>(9)?,
                "createdAt": row.get::<_, i64>(10)?,
                "createdBy": row.get::<_, String>(11)?,
                "modifiedAt": row.get::<_, i64>(12)?,
                "modifiedBy": row.get::<_, String>(13)?,
            }))
        })
        .map_err(|_| DataError::Internal)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|_| DataError::Internal)?;
    Ok(rows)
}

fn cutoff_secs(now: i64, age_days: i64) -> i64 {
    now - age_days * 86_400
}

/// The local calendar date of an instant in a zone.
pub fn local_date(secs: i64, zone: Zone) -> Option<chrono::NaiveDate> {
    let utc = chrono::DateTime::from_timestamp(secs, 0)?;
    Some(match zone {
        Zone::Named(tz) => utc.with_timezone(&tz).date_naive(),
        Zone::Fixed(minutes) => (utc + chrono::TimeDelta::minutes(minutes)).date_naive(),
    })
}

/// Whether a scheduled run is due: the local day changed since the last run, and
/// the schedule allows today (daily, or weekly on the chosen weekday, Sunday = 0).
/// A zone that cannot be read never runs.
pub fn run_due(policy: &Policy, last_run: Option<i64>, now: i64) -> bool {
    if !policy.enabled {
        return false;
    }
    let Some(zone) = zone_of(&policy.timezone) else {
        return false;
    };
    let Some(today) = local_date(now, zone) else {
        return false;
    };
    if last_run.is_some_and(|last| local_date(last, zone) == Some(today)) {
        return false;
    }
    use chrono::Datelike;
    policy.schedule == "daily"
        || i64::from(today.weekday().num_days_from_sunday()) == policy.weekday
}

/// Eligible rows, the oldest business date among them, and the cutoff used.
pub fn preview(
    db: &Connection,
    registry: &Registry,
    entity: &str,
    policy: &Policy,
    now: i64,
) -> Result<Value, DataError> {
    let meta = registry.data_entity(entity).ok_or(DataError::NotFound)?;
    let table = safe_ident(&meta.root_table)?;
    let date = safe_ident(&policy.business_date_field)?;
    let cutoff = format_utc_public(cutoff_secs(now, policy.age_days), 0);
    let (eligible, oldest): (i64, Option<String>) = db
        .query_row(
            &format!("SELECT COUNT(*), MIN(\"{date}\") FROM \"{table}\" WHERE \"{date}\" IS NOT NULL AND \"{date}\" <= ?1"),
            [&cutoff],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|_| DataError::Internal)?;
    Ok(json!({
        "entity": entity,
        "eligible": eligible,
        "oldest": oldest,
        "cutoff": cutoff,
        "batchSize": policy.batch_size,
    }))
}

/// The ids of the next batch of eligible root rows, oldest first.
pub fn candidates(
    db: &Connection,
    registry: &Registry,
    policy: &Policy,
    now: i64,
) -> Result<Vec<i64>, DataError> {
    let meta = registry
        .data_entity(&policy.entity)
        .ok_or(DataError::NotFound)?;
    let table = safe_ident(&meta.root_table)?;
    let date = safe_ident(&policy.business_date_field)?;
    let cutoff = format_utc_public(cutoff_secs(now, policy.age_days), 0);
    let mut stmt = db
        .prepare(&format!(
            "SELECT id FROM \"{table}\" WHERE \"{date}\" IS NOT NULL AND \"{date}\" <= ?1 ORDER BY \"{date}\", id LIMIT ?2"
        ))
        .map_err(|_| DataError::Internal)?;
    let ids = stmt
        .query_map(params![cutoff, policy.batch_size], |row| row.get(0))
        .map_err(|_| DataError::Internal)?
        .collect::<rusqlite::Result<Vec<i64>>>()
        .map_err(|_| DataError::Internal)?;
    Ok(ids)
}

/// Result of archiving one candidate. Failures are collected by the run, not thrown.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Archived,
    Skipped,
    /// The business key of the document, and the reason it was not archived.
    Failed(String, String),
}

/// All stored columns of a row, in the table's column order.
fn row_map(db: &Connection, table: &str, id: i64) -> Result<Option<Map<String, Value>>, DataError> {
    let mut stmt = db
        .prepare(&format!(
            "SELECT * FROM \"{}\" WHERE id = ?1",
            safe_ident(table)?
        ))
        .map_err(|_| DataError::Internal)?;
    let names: Vec<String> = stmt
        .column_names()
        .iter()
        .map(|name| name.to_string())
        .collect();
    let mut rows = stmt.query([id]).map_err(|_| DataError::Internal)?;
    let Some(row) = rows.next().map_err(|_| DataError::Internal)? else {
        return Ok(None);
    };
    let mut out = Map::new();
    for (index, name) in names.iter().enumerate() {
        out.insert(
            name.clone(),
            sql_to_json(row.get_ref(index).map_err(|_| DataError::Internal)?),
        );
    }
    Ok(Some(out))
}

fn rows_where(
    db: &Connection,
    table: &str,
    column: &str,
    values: &[i64],
) -> Result<Vec<Map<String, Value>>, DataError> {
    let mut out = Vec::new();
    for value in values {
        let mut stmt = db
            .prepare(&format!(
                "SELECT id FROM \"{}\" WHERE \"{}\" = ?1 ORDER BY id",
                safe_ident(table)?,
                safe_ident(column)?
            ))
            .map_err(|_| DataError::Internal)?;
        let ids = stmt
            .query_map([value], |row| row.get::<_, i64>(0))
            .map_err(|_| DataError::Internal)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|_| DataError::Internal)?;
        for id in ids {
            if let Some(row) = row_map(db, table, id)? {
                out.push(row);
            }
        }
    }
    Ok(out)
}

fn ids_of(rows: &[Map<String, Value>]) -> Vec<i64> {
    rows.iter()
        .filter_map(|row| row.get("id").and_then(Value::as_i64))
        .collect()
}

/// Attachment rows of the given parents, as JSON, in id order.
fn attachments_of(
    db: &Connection,
    parents: &[(String, i64)],
) -> Result<Vec<Map<String, Value>>, DataError> {
    let mut out = Vec::new();
    for (table, id) in parents {
        let mut stmt = db
            .prepare("SELECT attachmentId, parentTable, parentId, kind, name, sha256, originalName, mimeType, bytes, text, url, createdAt, createdBy FROM FW_Attachment WHERE parentTable = ?1 AND parentId = ?2 ORDER BY attachmentId")
            .map_err(|_| DataError::Internal)?;
        let rows = stmt
            .query_map(params![table, id], |row| {
                Ok(json!({
                    "attachmentId": row.get::<_, String>(0)?,
                    "parentTable": row.get::<_, String>(1)?,
                    "parentId": row.get::<_, i64>(2)?,
                    "kind": row.get::<_, String>(3)?,
                    "name": row.get::<_, String>(4)?,
                    "sha256": row.get::<_, Option<String>>(5)?,
                    "originalName": row.get::<_, Option<String>>(6)?,
                    "mimeType": row.get::<_, Option<String>>(7)?,
                    "bytes": row.get::<_, Option<i64>>(8)?,
                    "text": row.get::<_, Option<String>>(9)?,
                    "url": row.get::<_, Option<String>>(10)?,
                    "createdAt": row.get::<_, i64>(11)?,
                    "createdBy": row.get::<_, String>(12)?,
                }))
            })
            .map_err(|_| DataError::Internal)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|_| DataError::Internal)?;
        out.extend(rows.into_iter().filter_map(|value| match value {
            Value::Object(map) => Some(map),
            _ => None,
        }));
    }
    Ok(out)
}

fn sha_of(bytes: &[u8]) -> String {
    files::hex(&Sha256::digest(bytes))
}

/// Writes bytes to a path through a temporary file and a rename.
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), DataError> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|_| DataError::Internal)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes).map_err(|_| DataError::Internal)?;
    std::fs::rename(&tmp, path).map_err(|_| DataError::Internal)
}

/// A stored payload path must stay under the archive root.
pub fn safe_relative(path: &str) -> Result<PathBuf, DataError> {
    let candidate = Path::new(path);
    let clean = candidate
        .components()
        .all(|component| matches!(component, Component::Normal(_)));
    if clean && !path.is_empty() {
        Ok(candidate.to_path_buf())
    } else {
        Err(DataError::Internal)
    }
}

/// Archives one candidate root row with its lines and attachments. The payload is
/// written first and the live rows are removed, with the catalogue row, in one
/// transaction. A failure removes the payload again.
pub fn archive_one(
    db: &mut Connection,
    state_dir: &Path,
    policy: &Policy,
    id: i64,
    actor: &str,
    grantor: &str,
    now: i64,
) -> Result<Outcome, DataError> {
    let registry = crate::data::live_registry(state_dir, db).map_err(|_| DataError::Internal)?;
    let def = entity_def(&registry, &policy.entity).ok_or(DataError::NotFound)?;
    let Some(root_row) = row_map(db, &def.root, id)? else {
        return Ok(Outcome::Skipped);
    };
    let date_value = root_row
        .get(&policy.business_date_field)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if date_value.is_empty() || date_value > format_utc_public(cutoff_secs(now, policy.age_days), 0)
    {
        return Ok(Outcome::Skipped);
    }
    let key = business_key_of(&def, &root_row);
    let key_json = Value::Object(key.clone()).to_string();
    let already: Option<i64> = db
        .query_row(
            "SELECT 1 FROM FW_ArchiveDocument WHERE entityName = ?1 AND businessKey = ?2 AND restoredAt IS NULL",
            params![policy.entity, key_json],
            |row| row.get(0),
        )
        .optional()
        .map_err(|_| DataError::Internal)?;
    if already.is_some() {
        return Ok(Outcome::Failed(
            key_json.clone(),
            "Document is already archived".into(),
        ));
    }

    // Collect the whole document: root row, lines, and attachments of the root row and its lines.
    let mut lines = Vec::new();
    for line in &def.lines {
        let rows = rows_where(db, &line.table, &line.parent, &[id])?;
        lines.push((line.clone(), rows));
    }
    let mut parents = vec![(def.root.clone(), id)];
    for (line, rows) in &lines {
        for row_id in ids_of(rows) {
            parents.push((line.table.clone(), row_id));
        }
    }
    let attachments = attachments_of(db, &parents)?;
    if !attachments.is_empty() && !policy.include_attachments {
        return Ok(Outcome::Failed(
            key_json.clone(),
            "Document has attachments but policy does not include them".into(),
        ));
    }
    let fingerprint = {
        let mut hasher = Sha256::new();
        hasher.update(Value::Object(root_row.clone()).to_string());
        for (_, rows) in &lines {
            for row in rows {
                hasher.update(Value::Object(row.clone()).to_string());
            }
        }
        for attachment in &attachments {
            hasher.update(Value::Object(attachment.clone()).to_string());
        }
        files::hex(&hasher.finalize())
    };

    // Payload. Attachment files are copied into the archive first.
    let archive_root = root(state_dir);
    let files_root = files::root(state_dir);
    let mut archived_attachments = Vec::new();
    let mut blob_shas: Vec<String> = Vec::new();
    for attachment in &attachments {
        let mut item = attachment.clone();
        item.remove("attachmentId");
        if let Some(sha) = attachment.get("sha256").and_then(Value::as_str) {
            let rel = format!("blobs/{}/{}", &sha[0..2], sha);
            let target = archive_root.join(&rel);
            if !target.exists() {
                let bytes = std::fs::read(files::blob_path(&files_root, sha))
                    .map_err(|_| DataError::Internal)?;
                write_atomic(&target, &bytes)?;
            }
            item.insert("archivedBlob".into(), json!(rel));
            if !blob_shas.iter().any(|known| known == sha) {
                blob_shas.push(sha.to_string());
            }
        }
        item.insert(
            "archivedId".into(),
            attachment
                .get("attachmentId")
                .cloned()
                .unwrap_or(Value::Null),
        );
        archived_attachments.push(Value::Object(item));
    }
    let header = {
        let mut header = Map::new();
        for field in registry
            .table(&def.root)
            .map(|table| table.fields.clone())
            .unwrap_or_default()
        {
            header.insert(
                field.name.clone(),
                root_row.get(&field.name).cloned().unwrap_or(Value::Null),
            );
        }
        header.insert("_archiveRecordId".into(), json!(id));
        header
    };
    let line_payload: Vec<Value> = lines
        .iter()
        .map(|(line, rows)| {
            let rows: Vec<Value> = rows
                .iter()
                .map(|row| {
                    let mut out = Map::new();
                    for name in &line.fields {
                        out.insert(name.clone(), row.get(name).cloned().unwrap_or(Value::Null));
                    }
                    out.insert(
                        "_archiveRecordId".into(),
                        row.get("id").cloned().unwrap_or(Value::Null),
                    );
                    Value::Object(out)
                })
                .collect();
            json!({"name": line.name, "table": line.table, "rows": rows})
        })
        .collect();
    let archive_id = files::new_id();
    let mut payload = json!({
        "schemaVersion": 1,
        "entity": policy.entity,
        // The table of the header, also when the entity is redefined later.
        "table": def.root,
        "key": key,
        "businessDate": date_value,
        "fingerprint": fingerprint,
        "header": header,
        "lines": line_payload,
    });
    if policy.include_attachments {
        payload["attachments"] = Value::Array(archived_attachments);
    }
    let bytes = serde_json::to_vec(&payload).map_err(|_| DataError::Internal)?;
    let checksum = sha_of(&bytes);
    let rel_path = format!("documents/{}/{}.json", policy.entity, archive_id);
    let path = archive_root.join(&rel_path);
    write_atomic(&path, &bytes)?;

    let result = crate::data::in_transaction(db, |conn| {
        // The grantor's rights are read again in the same transaction that writes.
        if !grantor_may_archive(conn, grantor)? {
            return Err(DataError::Forbidden);
        }
        // Re-read and compare the fingerprint inside the transaction.
        let current = row_map(conn, &def.root, id)?;
        if current.as_ref() != Some(&root_row) {
            return Err(DataError::Conflict(
                "Document changed during archive".into(),
            ));
        }
        for attachment in &attachments {
            if let Some(attachment_id) = attachment.get("attachmentId").and_then(Value::as_str) {
                files::remove_row(conn, attachment_id, now)?;
            }
        }
        for (line, rows) in lines.iter().rev() {
            for row_id in ids_of(rows) {
                conn.execute(
                    &format!("DELETE FROM \"{}\" WHERE id = ?1", safe_ident(&line.table)?),
                    [row_id],
                )
                .map_err(|_| DataError::Internal)?;
            }
        }
        conn.execute(
            &format!("DELETE FROM \"{}\" WHERE id = ?1", safe_ident(&def.root)?),
            [id],
        )
        .map_err(|_| DataError::Internal)?;
        conn.execute(
            "INSERT INTO FW_ArchiveDocument(archiveId, entityName, businessKey, businessDate, payloadPath, checksum, bytes, createdAt, createdBy)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![archive_id, policy.entity, key_json, date_value, rel_path, checksum, bytes.len() as i64, now, actor],
        )
        .map_err(|_| DataError::Internal)?;
        for sha in &blob_shas {
            conn.execute(
                "INSERT OR IGNORE INTO FW_ArchiveBlobRef(archiveId, sha256) VALUES(?1, ?2)",
                params![archive_id, sha],
            )
            .map_err(|_| DataError::Internal)?;
        }
        Ok(())
    });
    match result {
        Ok(()) => Ok(Outcome::Archived),
        Err(error) => {
            let _ = std::fs::remove_file(&path);
            match error {
                DataError::Conflict(_) => Ok(Outcome::Skipped),
                other => Err(other),
            }
        }
    }
}

fn business_key_of(def: &EntityDef, root: &Map<String, Value>) -> Map<String, Value> {
    let mut key = Map::new();
    for field in &def.business_key {
        key.insert(
            field.clone(),
            root.get(field).cloned().unwrap_or(Value::Null),
        );
    }
    key
}

/// The archived payload for a document, after its checksum has been verified.
pub struct Stored {
    pub entity: String,
    pub checksum: String,
    pub payload: Value,
    pub restored_at: Option<i64>,
}

/// Reads and verifies an archived document. A checksum mismatch is refused.
pub fn read_document(
    db: &Connection,
    state_dir: &Path,
    archive_id: &str,
) -> Result<Option<Stored>, DataError> {
    let row: Option<(String, String, String, Option<i64>)> = db
        .query_row(
            "SELECT entityName, payloadPath, checksum, restoredAt FROM FW_ArchiveDocument WHERE archiveId = ?1",
            [archive_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()
        .map_err(|_| DataError::Internal)?;
    let Some((entity, rel, checksum, restored_at)) = row else {
        return Ok(None);
    };
    let path = root(state_dir).join(safe_relative(&rel)?);
    let bytes = std::fs::read(path).map_err(|_| DataError::Internal)?;
    if sha_of(&bytes) != checksum {
        return Err(DataError::Invalid(
            "Archived document checksum failed".into(),
        ));
    }
    let payload = serde_json::from_slice(&bytes).map_err(|_| DataError::Internal)?;
    Ok(Some(Stored {
        entity,
        checksum,
        payload,
        restored_at,
    }))
}

/// Catalogue rows, newest first.
pub fn list_documents(db: &Connection, limit: i64) -> Result<Vec<Value>, DataError> {
    let mut stmt = db
        .prepare("SELECT archiveId, entityName, businessKey, businessDate, bytes, createdAt, createdBy, restoredAt FROM FW_ArchiveDocument ORDER BY createdAt DESC, archiveId LIMIT ?1")
        .map_err(|_| DataError::Internal)?;
    let rows = stmt
        .query_map([limit], |row| {
            Ok(json!({
                "archiveId": row.get::<_, String>(0)?,
                "entityName": row.get::<_, String>(1)?,
                "businessKey": serde_json::from_str::<Value>(&row.get::<_, String>(2)?).unwrap_or(Value::Null),
                "businessDate": row.get::<_, Option<String>>(3)?,
                "bytes": row.get::<_, i64>(4)?,
                "createdAt": row.get::<_, i64>(5)?,
                "createdBy": row.get::<_, String>(6)?,
                "restoredAt": row.get::<_, Option<i64>>(7)?,
            }))
        })
        .map_err(|_| DataError::Internal)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|_| DataError::Internal)?;
    Ok(rows)
}

/// Restores an archived document as new live rows. The checksum and the columns
/// are checked against the current schema before anything is written.
pub fn restore(
    db: &mut Connection,
    state_dir: &Path,
    archive_id: &str,
    actor: &str,
    now: i64,
) -> Result<Value, DataError> {
    let registry = crate::data::live_registry(state_dir, db).map_err(|_| DataError::Internal)?;
    let Some(stored) = read_document(db, state_dir, archive_id)? else {
        return Err(DataError::NotFound);
    };
    if stored.restored_at.is_some() {
        return Ok(
            json!({"restored": false, "skipped": true, "reason": "Document has already been restored"}),
        );
    }
    let def = entity_def(&registry, &stored.entity).ok_or(DataError::NotFound)?;
    let payload = &stored.payload;
    if payload.get("schemaVersion").and_then(Value::as_i64) != Some(1) {
        return Err(DataError::Invalid(
            "Archived document does not match the current schema".into(),
        ));
    }
    let header = payload
        .get("header")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let root_columns = columns_of(db, &def.root)?;
    if header
        .keys()
        .any(|key| key != "_archiveRecordId" && !root_columns.contains(key))
    {
        return Err(DataError::Invalid(
            "Archived document does not match the current schema".into(),
        ));
    }
    let key = business_key_of(&def, &header);
    let mut sql = format!("SELECT 1 FROM \"{}\" WHERE 1 = 1", safe_ident(&def.root)?);
    let mut binds: Vec<rusqlite::types::Value> = Vec::new();
    for (index, field) in def.business_key.iter().enumerate() {
        sql.push_str(&format!(
            " AND \"{}\" IS ?{}",
            safe_ident(field)?,
            index + 1
        ));
        binds.push(to_sql(key.get(field).unwrap_or(&Value::Null)));
    }
    let exists: Option<i64> = db
        .query_row(&sql, rusqlite::params_from_iter(binds), |row| row.get(0))
        .optional()
        .map_err(|_| DataError::Internal)?;
    if exists.is_some() {
        return Ok(
            json!({"restored": false, "skipped": true, "reason": "Business key already exists"}),
        );
    }
    let attachments = payload
        .get("attachments")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let archive_root = root(state_dir);
    let files_root = files::root(state_dir);
    crate::data::in_transaction(db, |conn| {
        let mut columns: Vec<String> = Vec::new();
        let mut values: Vec<rusqlite::types::Value> = Vec::new();
        for (name, value) in &header {
            if name == "_archiveRecordId" {
                continue;
            }
            columns.push(format!("\"{}\"", safe_ident(name)?));
            values.push(to_sql(value));
        }
        let marks: Vec<String> = (1..=columns.len()).map(|i| format!("?{i}")).collect();
        let insert = if columns.is_empty() {
            format!("INSERT INTO \"{}\" DEFAULT VALUES", safe_ident(&def.root)?)
        } else {
            format!(
                "INSERT INTO \"{}\" ({}) VALUES ({})",
                safe_ident(&def.root)?,
                columns.join(", "),
                marks.join(", ")
            )
        };
        conn.execute(&insert, rusqlite::params_from_iter(values))
            .map_err(|_| DataError::Internal)?;
        let new_root = conn.last_insert_rowid();
        let mut id_map: std::collections::HashMap<i64, i64> = std::collections::HashMap::new();
        if let Some(old) = header.get("_archiveRecordId").and_then(Value::as_i64) {
            id_map.insert(old, new_root);
        }
        let mut inserted_lines = 0_i64;
        for line in payload
            .get("lines")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let table = line.get("table").and_then(Value::as_str).unwrap_or("");
            let meta = def
                .lines
                .iter()
                .find(|item| item.table == table)
                .ok_or(DataError::Internal)?;
            let line_columns = columns_of(conn, &meta.table)?;
            for row in line
                .get("rows")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let Some(row) = row.as_object() else { continue };
                let mut cols = Vec::new();
                let mut vals: Vec<rusqlite::types::Value> = Vec::new();
                for field in &meta.fields {
                    if !line_columns.contains(field) {
                        return Err(DataError::Invalid(
                            "Archived document does not match the current schema".into(),
                        ));
                    }
                    let value = if *field == meta.parent {
                        json!(new_root)
                    } else {
                        row.get(field).cloned().unwrap_or(Value::Null)
                    };
                    cols.push(format!("\"{}\"", safe_ident(field)?));
                    vals.push(to_sql(&value));
                }
                let marks: Vec<String> = (1..=cols.len()).map(|i| format!("?{i}")).collect();
                conn.execute(
                    &format!(
                        "INSERT INTO \"{}\" ({}) VALUES ({})",
                        safe_ident(&meta.table)?,
                        cols.join(", "),
                        marks.join(", ")
                    ),
                    rusqlite::params_from_iter(vals),
                )
                .map_err(|_| DataError::Internal)?;
                let new_id = conn.last_insert_rowid();
                if let Some(old) = row.get("_archiveRecordId").and_then(Value::as_i64) {
                    id_map.insert(old, new_id);
                }
                inserted_lines += 1;
            }
        }
        let mut restored_files = 0_i64;
        for attachment in &attachments {
            let Some(old_parent) = attachment.get("parentId").and_then(Value::as_i64) else {
                continue;
            };
            let Some(parent) = id_map.get(&old_parent).copied() else {
                continue;
            };
            let table = attachment
                .get("parentTable")
                .and_then(Value::as_str)
                .unwrap_or("");
            let kind = attachment.get("kind").and_then(Value::as_str).unwrap_or("");
            let name = attachment
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let attachment_id = files::new_id();
            let created_by = actor.to_string();
            match kind {
                "file" => {
                    let sha = attachment
                        .get("sha256")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let rel = attachment
                        .get("archivedBlob")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let source = archive_root.join(safe_relative(rel)?);
                    let target = files::blob_path(&files_root, sha);
                    if !target.exists() {
                        let bytes = std::fs::read(&source).map_err(|_| DataError::Internal)?;
                        if sha_of(&bytes) != sha {
                            return Err(DataError::Invalid(
                                "Archived document checksum failed".into(),
                            ));
                        }
                        let tmp = files::tmp_dir(&files_root).join(files::new_id());
                        std::fs::create_dir_all(files::tmp_dir(&files_root))
                            .map_err(|_| DataError::Internal)?;
                        std::fs::write(&tmp, &bytes).map_err(|_| DataError::Internal)?;
                        files::adopt_file(conn, &files_root, &tmp, sha, bytes.len() as i64)?;
                    } else {
                        conn.execute(
                            "INSERT OR IGNORE INTO FW_Blob(sha256, bytes) VALUES(?1, ?2)",
                            params![
                                sha,
                                attachment.get("bytes").and_then(Value::as_i64).unwrap_or(0)
                            ],
                        )
                        .map_err(|_| DataError::Internal)?;
                    }
                    files::insert_file(
                        conn,
                        &attachment_id,
                        table,
                        parent,
                        &name,
                        attachment
                            .get("originalName")
                            .and_then(Value::as_str)
                            .unwrap_or(&name),
                        attachment
                            .get("mimeType")
                            .and_then(Value::as_str)
                            .unwrap_or("application/octet-stream"),
                        sha,
                        attachment.get("bytes").and_then(Value::as_i64).unwrap_or(0),
                        &created_by,
                    )?;
                    restored_files += 1;
                }
                "note" | "url" => {
                    conn.execute(
                        "INSERT INTO FW_Attachment(attachmentId, parentTable, parentId, kind, name, text, url, createdBy) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                        params![
                            attachment_id,
                            table,
                            parent,
                            kind,
                            name,
                            attachment.get("text").and_then(Value::as_str),
                            attachment.get("url").and_then(Value::as_str),
                            created_by
                        ],
                    )
                    .map_err(|_| DataError::Internal)?;
                }
                _ => {}
            }
            // The original author and time; an archive without them keeps those of this restore.
            conn.execute(
                "UPDATE FW_Attachment SET createdBy = COALESCE(?2, createdBy),
                    createdAt = COALESCE(?3, createdAt) WHERE attachmentId = ?1",
                params![
                    attachment_id,
                    attachment.get("createdBy").and_then(Value::as_str),
                    attachment.get("createdAt").and_then(Value::as_i64)
                ],
            )
            .map_err(|_| DataError::Internal)?;
        }
        conn.execute(
            "UPDATE FW_ArchiveDocument SET restoredAt = ?2 WHERE archiveId = ?1",
            params![archive_id, now],
        )
        .map_err(|_| DataError::Internal)?;
        Ok(json!({
            "restored": true,
            "skipped": false,
            "attachments": restored_files,
            "inserted": 1,
            "updated": 0,
            "linesInserted": inserted_lines,
            "linesUpdated": 0,
        }))
    })
}

fn to_sql(value: &Value) -> rusqlite::types::Value {
    use rusqlite::types::Value as Sql;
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

/// Byte size of a file or the recursive size of a directory. Missing paths are 0.
pub fn size_of(path: &Path) -> u64 {
    match std::fs::metadata(path) {
        Ok(meta) if meta.is_file() => meta.len(),
        Ok(meta) if meta.is_dir() => std::fs::read_dir(path)
            .map(|entries| {
                entries
                    .filter_map(Result::ok)
                    .map(|entry| size_of(&entry.path()))
                    .sum()
            })
            .unwrap_or(0),
        _ => 0,
    }
}

/// Free and total bytes of the filesystem holding `path`.
#[cfg(unix)]
pub fn filesystem(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let c_path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut stats: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c_path` is a valid NUL-terminated path and `stats` is a valid out-pointer.
    let code = unsafe { libc::statvfs(c_path.as_ptr(), &mut stats) };
    if code != 0 {
        return None;
    }
    let block = stats.f_frsize as u64;
    Some((stats.f_blocks as u64 * block, stats.f_bavail as u64 * block))
}

#[cfg(not(unix))]
pub fn filesystem(_path: &Path) -> Option<(u64, u64)> {
    None
}

/// True while `email` is an enabled account that is still the Master Admin.
pub fn grantor_may_archive(conn: &Connection, email: &str) -> Result<bool, DataError> {
    let account: Option<(i64, i64)> = conn
        .query_row(
            "SELECT id, enabled FROM FW_Account WHERE email = ?1",
            params![email],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|_| DataError::Internal)?;
    match account {
        Some((id, 1)) => crate::auth::store::is_owner(conn, id).map_err(|_| DataError::Internal),
        _ => Ok(false),
    }
}
