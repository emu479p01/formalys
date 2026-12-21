//! Record drafts: encrypted snapshots, account-bound tokens, 24h expiry.
use super::crypto::ENCRYPTED_FIELD_MASK;
use super::record::{DataError, Engine, Record};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use std::time::{SystemTime, UNIX_EPOCH};

impl<'a> Engine<'a> {
    pub fn create_draft(&self, table: &str, body: &Value) -> Result<Value, DataError> {
        self.require_write_tx_public()?;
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
        let app = self.owning_app_public(table);
        self.db
            .execute(
                "INSERT INTO FW_RecordDraft(token, owner, account_id, app, tableName, revision, expiresAt, snapshot, recordId) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, NULL)",
                params![
                    token,
                    self.policy.email,
                    self.policy.account_id,
                    app,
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
            "expiresAt": iso_from_ms(expires),
            "record": Value::Object(self.public(meta, record)?),
        }))
    }

    pub fn save_draft(&self, table: &str, token: &str, body: &Value) -> Result<Record, DataError> {
        self.require_write_tx_public()?;
        self.authorize_create(table)?;
        let draft = self
            .db
            .query_row(
                "SELECT account_id, tableName, revision, expiresAt, snapshot, recordId FROM FW_RecordDraft WHERE token=?1",
                params![token],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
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
        let Some((account_id, table_name, revision, expires, snapshot, record_id)) = draft else {
            return Err(DataError::Conflict(
                "Draft expired or unavailable. Open a new draft; your entered values have not been saved."
                    .into(),
            ));
        };
        if account_id != self.policy.account_id || table_name != table || expires < now_ms() {
            return Err(DataError::Conflict(
                "Draft expired or unavailable. Open a new draft; your entered values have not been saved."
                    .into(),
            ));
        }
        if let Some(id) = record_id {
            return self.load_saved_draft(table, id);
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
            let meta = self.registry.table(table).ok_or(DataError::NotFound)?;
            for (key, value) in extra {
                if let Some(field) = meta.fields.iter().find(|field| field.name == *key)
                    && field.is_encrypted()
                    && (value.as_str() == Some(ENCRYPTED_FIELD_MASK)
                        || value.is_null()
                        || value.as_str() == Some(""))
                {
                    continue;
                }
                base.insert(key.clone(), value.clone());
            }
        }
        let meta = self.registry.table(table).ok_or(DataError::NotFound)?;
        let mut record = merged.as_object().cloned().unwrap_or_default();
        self.insert_public(meta, &mut record)?;
        let public = self.public(meta, record)?;
        let id = public.get("id").and_then(Value::as_i64);
        self.db
            .execute(
                "UPDATE FW_RecordDraft SET recordId=?1, snapshot='' WHERE token=?2",
                params![id, token],
            )
            .map_err(|_| DataError::Internal)?;
        Ok(public)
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
        self.apply_body_public(meta, &mut record, body, true)?;
        self.init_value_public(table, &mut record);
        Ok(record)
    }

    fn load_saved_draft(&self, table: &str, id: i64) -> Result<Record, DataError> {
        let meta = self.registry.table(table).ok_or(DataError::NotFound)?;
        self.load_public(meta, id)?.ok_or_else(|| {
            DataError::Conflict("The saved draft record is no longer available.".into())
        })
    }

    fn authorize_create(&self, table: &str) -> Result<(), DataError> {
        match self.policy.decide(
            self.db,
            self.owning_app_public(table),
            table,
            super::grants::DataOp::Create,
        ) {
            crate::access::Decision::Deny => {
                let _ = self.audit_denied_public(table, super::grants::DataOp::Create);
                Err(DataError::Forbidden)
            }
            crate::access::Decision::AuditOwner => {
                self.audit_public(table, super::grants::DataOp::Create)?;
                Ok(())
            }
            crate::access::Decision::Permit => Ok(()),
        }
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

fn iso_from_ms(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let millis = ms.rem_euclid(1000) as u32;
    super::record::format_utc_public(secs, millis)
}

fn random_token() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("draft token");
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
