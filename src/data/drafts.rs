//! Record drafts matching Emu: encrypted snapshots, owner-bound tokens, 24h expiry.
use super::crypto::FieldEncryption;
use super::record::{DataError, Engine, Record};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use std::time::{SystemTime, UNIX_EPOCH};

impl<'a> Engine<'a> {
    pub fn create_draft(&self, table: &str, body: &Value) -> Result<Value, DataError> {
        let record = self.create_preview(table, body)?;
        let token = random_token();
        let expires = now_ms() + 24 * 60 * 60 * 1000;
        let snapshot = self
            .crypto
            .encrypt(&Value::Object(record.clone()).to_string())
            .map_err(|_| DataError::Internal)?;
        self.db
            .execute(
                "DELETE FROM FW_RecordDraft WHERE expiresAt < ?1",
                params![now_ms()],
            )
            .map_err(|_| DataError::Internal)?;
        self.db
            .execute(
                "INSERT INTO FW_RecordDraft(token, owner, tableName, revision, expiresAt, snapshot, recordId) VALUES(?1, ?2, ?3, ?4, ?5, ?6, NULL)",
                params![
                    token,
                    self.policy.email,
                    table,
                    self.registry.revision(),
                    expires,
                    snapshot
                ],
            )
            .map_err(|_| DataError::Internal)?;
        let meta = self.registry.table(table).ok_or(DataError::NotFound)?;
        Ok(json!({
            "token": token,
            "expiresAt": expires,
            "record": Value::Object(self.public(meta, record)?),
        }))
    }

    pub fn save_draft(&self, table: &str, token: &str, body: &Value) -> Result<Record, DataError> {
        self.authorize_create(table)?;
        let draft = self
            .db
            .query_row(
                "SELECT owner, tableName, revision, expiresAt, snapshot, recordId FROM FW_RecordDraft WHERE token=?1",
                params![token],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, Option<i64>>(5)?,
                    ))
                },
            )
            .optional()
            .map_err(|_| DataError::Internal)?;
        let Some((owner, table_name, revision, expires, snapshot, record_id)) = draft else {
            return Err(DataError::Conflict(
                "Draft expired or unavailable. Open a new draft; your entered values have not been saved."
                    .into(),
            ));
        };
        if owner != self.policy.email || table_name != table || expires < now_ms() {
            return Err(DataError::Conflict(
                "Draft expired or unavailable. Open a new draft; your entered values have not been saved."
                    .into(),
            ));
        }
        if let Some(id) = record_id {
            return self.get(table, id);
        }
        if revision != self.registry.revision() {
            return Err(DataError::Conflict(
                "Metadata changed. Open a new draft before saving; keep your entered values."
                    .into(),
            ));
        }
        let plain = if snapshot.is_empty() {
            "{}".into()
        } else {
            self.crypto
                .decrypt(&snapshot)
                .map_err(|_| DataError::Internal)?
        };
        let mut merged: Value = serde_json::from_str(&plain).unwrap_or(json!({}));
        if let (Some(base), Some(extra)) = (merged.as_object_mut(), body.as_object()) {
            for (key, value) in extra {
                base.insert(key.clone(), value.clone());
            }
        }
        let record = self.create(table, &merged)?;
        let id = record.get("id").and_then(Value::as_i64);
        self.db
            .execute(
                "UPDATE FW_RecordDraft SET recordId=?1, snapshot='' WHERE token=?2",
                params![id, token],
            )
            .map_err(|_| DataError::Internal)?;
        Ok(record)
    }

    fn create_preview(&self, table: &str, body: &Value) -> Result<Record, DataError> {
        let meta = self.registry.table(table).ok_or(DataError::NotFound)?;
        self.authorize_create(table)?;
        let mut record = serde_json::Map::new();
        for field in &meta.fields {
            record.insert(
                field.name.clone(),
                field.default.clone().unwrap_or(Value::Null),
            );
        }
        if let Some(object) = body.as_object() {
            for (key, value) in object {
                if meta.fields.iter().any(|field| field.name == *key) {
                    record.insert(key.clone(), value.clone());
                }
            }
        }
        Ok(record)
    }

    fn authorize_create(&self, table: &str) -> Result<(), DataError> {
        match self.policy.decide(
            self.db,
            self.registry.app_for_artifact(table).unwrap_or(""),
            table,
            super::grants::DataOp::Create,
        ) {
            crate::access::Decision::Deny => Err(DataError::Forbidden),
            _ => Ok(()),
        }
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

fn random_token() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("draft token");
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[allow(dead_code)]
fn _keep_crypto(_: &FieldEncryption) {}
