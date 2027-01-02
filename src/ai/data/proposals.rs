//! Record changes the assistant proposes and a person confirms. Proposing runs no hook or
//! script; confirming saves through the data engine as the person.
use super::{
    policy::{self, Access, not_available},
    tools::{MAX_TEXT, Scope, cut_texts, failure},
};
use crate::{
    access::{self, ActorVia, PolicyGrants},
    auth::crypto::now,
    data::{DataError, Engine, Grants, Record, open_crypto},
    http::{
        error::{ApiError, ApiResult},
        state::AppState,
    },
    js::ready::{self, Ready, WriteOp},
    meta::Registry,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Map, Value, json};
use std::sync::Arc;

const LIFETIME_SECS: i64 = 24 * 60 * 60;
const MAX_PENDING: i64 = 20;
const MAX_BODY_BYTES: usize = 64 * 1024;

/// Stores a proposal. `target` is the record id and `sys_version` of an update.
pub(crate) fn propose(
    scope: &Scope<'_>,
    conversation: i64,
    table: &str,
    target: Option<(i64, i64)>,
    values: &Map<String, Value>,
) -> ApiResult<Value> {
    let (meta, access) = scope.table(table)?;
    let allowed = if target.is_some() {
        access.edit
    } else {
        access.create
    };
    if !allowed {
        return Err(not_available());
    }
    if values.keys().any(|key| key == "id" || key == "sys_version") {
        return Err(ApiError::invalid(
            "arguments",
            "id and sys_version cannot be set",
        ));
    }
    if values.keys().any(|key| !access.open(key)) {
        return Err(not_available());
    }
    if values.is_empty() {
        return Err(ApiError::invalid("arguments", "Provide at least one value"));
    }
    let original = match target {
        None => None,
        Some((id, version)) => {
            let record = scope.record(table, id)?.ok_or_else(not_available)?;
            if record.get("sys_version").and_then(Value::as_i64) != Some(version) {
                return Err(stale());
            }
            Some(record)
        }
    };
    let engine = Engine::new(scope.db, scope.registry, &scope.policy, scope.crypto);
    let body = engine
        .check_values(table, &access.fields, values, original.as_ref())
        .map_err(failure)?;
    // A reference into a table that is not open is checked only when the person saves.
    for field in &meta.fields {
        let Some(reference) = &field.reference else {
            continue;
        };
        let Some(id) = body.get(&field.name).and_then(Value::as_i64) else {
            continue;
        };
        if scope.access.tables.contains_key(&reference.table)
            && scope.record(&reference.table, id)?.is_none()
        {
            return Err(ApiError::invalid(
                "invalid",
                format!("{table}.{} references a missing record", field.name),
            ));
        }
    }
    let before: Record = original
        .iter()
        .flat_map(|record| {
            body.keys()
                .filter_map(|key| Some((key.clone(), record.get(key)?.clone())))
        })
        .collect();
    let body = Value::Object(body).to_string();
    if body.len() > MAX_BODY_BYTES {
        return Err(ApiError::invalid("arguments", "The values are too large"));
    }
    let account = scope.policy.account_id;
    let at = now();
    // Nothing is stored for a call that is then answered as too slow.
    scope.in_time()?;
    scope.db.execute(
        "UPDATE FW_AiRecordProposal SET status='expired', error_code='expired'
         WHERE account_id=?1 AND status='pending' AND expires_at<=?2",
        params![account, at],
    )?;
    let pending: i64 = scope.db.query_row(
        "SELECT count(*) FROM FW_AiRecordProposal WHERE account_id=?1 AND status='pending'",
        [account],
        |row| row.get(0),
    )?;
    if pending >= MAX_PENDING {
        return Err(ApiError::conflict(
            "proposal_limit",
            "At most 20 pending record proposals are allowed",
        ));
    }
    scope.db.execute(
        "INSERT INTO FW_AiRecordProposal(conversation_id, account_id, app, table_name, op,
             record_id, base_version, body_json, before_json, status, created_at, expires_at)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,'pending',?10,?11)",
        params![
            conversation,
            account,
            scope.access.app,
            table,
            if target.is_some() { "update" } else { "create" },
            target.map(|(id, _)| id),
            target.map(|(_, version)| version),
            body,
            Value::Object(before).to_string(),
            at,
            at + LIFETIME_SECS,
        ],
    )?;
    Ok(json!({"proposalId":scope.db.last_insert_rowid(),"status":"pending"}))
}

fn stale() -> ApiError {
    ApiError::conflict("stale", "The record changed since it was read")
}

fn expired() -> ApiError {
    ApiError::conflict("expired", "The proposal has expired")
}

fn reviewed() -> ApiError {
    ApiError::conflict("reviewed", "The proposal has already been reviewed")
}

pub(crate) struct Proposal {
    pub id: i64,
    pub app: String,
    pub table: String,
    op: String,
    record_id: Option<i64>,
    base_version: Option<i64>,
    body: String,
    before: String,
    status: String,
    expires_at: i64,
    result_record_id: Option<i64>,
    error_code: Option<String>,
}

/// The author's own proposal. Anyone else finds nothing.
pub(crate) fn find(db: &Connection, account: i64, id: i64) -> ApiResult<Proposal> {
    db.query_row(
        "SELECT id,app,table_name,op,record_id,base_version,body_json,status,expires_at,
                result_record_id,error_code,before_json
         FROM FW_AiRecordProposal WHERE id=?1 AND account_id=?2",
        params![id, account],
        |row| {
            Ok(Proposal {
                id: row.get(0)?,
                app: row.get(1)?,
                table: row.get(2)?,
                op: row.get(3)?,
                record_id: row.get(4)?,
                base_version: row.get(5)?,
                body: row.get(6)?,
                before: row.get(11)?,
                status: row.get(7)?,
                expires_at: row.get(8)?,
                result_record_id: row.get(9)?,
                error_code: row.get(10)?,
            })
        },
    )
    .optional()?
    .ok_or_else(not_available)
}

fn close(
    db: &Connection,
    id: i64,
    status: &str,
    result: Option<i64>,
    error: Option<&str>,
) -> ApiResult<()> {
    db.execute(
        "UPDATE FW_AiRecordProposal
         SET status=?2, result_record_id=?3, error_code=?4, reviewed_at=?5
         WHERE id=?1 AND status='pending'",
        params![id, status, result, error, now()],
    )?;
    Ok(())
}

fn expire(db: &Connection, row: &mut Proposal) -> ApiResult<()> {
    if row.status == "pending" && now() >= row.expires_at {
        close(db, row.id, "expired", None, Some("expired"))?;
        row.status = "expired".into();
        row.error_code = Some("expired".into());
    }
    Ok(())
}

/// The person a confirmation route acts for, read in its transaction.
pub(crate) struct Person<'a> {
    pub account: i64,
    pub email: &'a str,
    pub owner: bool,
}

/// Runs `work` with the person's access to the proposal's app as it is now.
fn with_scope<T>(
    state: &AppState,
    db: &Connection,
    person: &Person<'_>,
    app: &str,
    grants: Option<&dyn Grants>,
    work: impl FnOnce(&Scope<'_>) -> ApiResult<T>,
) -> ApiResult<T> {
    let registry = crate::data::live_registry(&state.instance.state_dir, db)
        .map_err(|_| ApiError::internal())?;
    let crypto = open_crypto(&state.instance.state_dir, db).map_err(failure)?;
    let access = Access::load(db, &registry, person.account, person.owner, app)?;
    let own = PolicyGrants {
        registry: &registry,
    };
    work(&Scope {
        db,
        registry: &registry,
        crypto: &crypto,
        policy: policy::data_policy(
            state.instance.environment,
            person.account,
            person.email,
            person.owner,
            grants.unwrap_or(&own),
        ),
        access: &access,
        deadline: None,
    })
}

fn values(row: &Proposal) -> ApiResult<Map<String, Value>> {
    serde_json::from_str(&row.body).map_err(|_| ApiError::internal())
}

/// The confirmation card. Only fields that are open now appear. Before a proposal is
/// confirmed it shows the live values; after, the ones the save replaced. The proposed values
/// are whole: a person approves only what they can read. A row the person no longer sees
/// answers like a missing proposal.
pub(crate) fn card(
    state: &AppState,
    db: &Connection,
    person: &Person<'_>,
    row: Proposal,
) -> ApiResult<Value> {
    card_with(state, db, person, row, None)
}

/// The card as a person whose rights come from `grants` would get it, to test row scopes,
/// which no grant sets yet.
#[cfg(feature = "js-test-seam")]
#[doc(hidden)]
pub fn card_under(
    state: &AppState,
    db: &Connection,
    account: i64,
    email: &str,
    id: i64,
    grants: &dyn Grants,
) -> ApiResult<Value> {
    let person = Person {
        account,
        email,
        owner: false,
    };
    card_with(state, db, &person, find(db, account, id)?, Some(grants))
}

fn card_with(
    state: &AppState,
    db: &Connection,
    person: &Person<'_>,
    mut row: Proposal,
    grants: Option<&dyn Grants>,
) -> ApiResult<Value> {
    expire(db, &mut row)?;
    let fields = with_scope(state, db, person, &row.app, grants, |scope| {
        let (meta, access) = scope.table(&row.table)?;
        let seen = |id: Option<i64>| {
            id.map(|id| scope.record(&row.table, id)?.ok_or_else(not_available))
                .transpose()
        };
        let source = seen(row.record_id)?;
        seen(row.result_record_id)?;
        let old = if row.status == "confirmed" {
            let mut stored: Record =
                serde_json::from_str(&row.before).map_err(|_| ApiError::internal())?;
            stored.retain(|key, _| access.open(key));
            Some(stored)
        } else {
            source
        };
        let mut after = values(&row)?;
        after.retain(|key, _| access.open(key));
        // Presented together so reference texts follow the same rule on both sides.
        let mut both = [after, old.unwrap_or_default()];
        scope.references(&row.table, &mut both)?;
        let [after, mut before] = both;
        cut_texts(&mut before, MAX_TEXT);
        if person.owner {
            access::record_audit(
                db,
                Some(person.account),
                ActorVia::Ai,
                &row.app,
                &format!("data.read:{}", row.table),
                "success",
            )?;
        }
        Ok((
            meta.label.clone().unwrap_or_else(|| meta.name.clone()),
            meta.fields
                .iter()
                .filter(|field| after.contains_key(&field.name))
                .map(|field| {
                    json!({
                        "name":field.name,
                        "label":field.label.as_ref().unwrap_or(&field.name),
                        "before":before.get(&field.name).cloned().unwrap_or(Value::Null),
                        "after":after[&field.name],
                    })
                })
                .collect::<Vec<_>>(),
        ))
    })?;
    let (label, fields) = fields;
    Ok(json!({
        "id":row.id,
        "app":row.app,
        "table":row.table,
        "tableLabel":label,
        "op":row.op,
        "recordId":row.record_id,
        "status":row.status,
        "expiresAt":row.expires_at,
        "fields":fields,
        "errorCode":row.error_code,
        "resultRecordId":row.result_record_id,
    }))
}

fn audit(
    db: &Connection,
    account: i64,
    row: &Proposal,
    operation: &str,
    outcome: &str,
) -> ApiResult<()> {
    access::record_audit(
        db,
        Some(account),
        ActorVia::Ai,
        &row.app,
        &format!("ai.record.{operation}:{}", row.table),
        outcome,
    )?;
    Ok(())
}

/// Saves a proposal as the person. Call inside an Immediate transaction and commit unless the
/// error is a server error: a refusal is recorded, and the record itself rolls back.
pub(crate) fn confirm(
    state: &AppState,
    db: &Connection,
    person: &Person<'_>,
    mut row: Proposal,
    ready: Option<Ready>,
) -> ApiResult<Value> {
    let result = save(state, db, person, &mut row, ready);
    match &result {
        Ok(_) => audit(db, person.account, &row, "confirm", "success")?,
        Err(error) if error.status.is_server_error() => {}
        Err(error) => {
            // Kept on a proposal that stays pending, so the card can say why.
            db.execute(
                "UPDATE FW_AiRecordProposal SET error_code=?2 WHERE id=?1 AND status='pending'",
                params![row.id, error.code],
            )?;
            let outcome = if matches!(error.status.as_u16(), 403 | 404) {
                "denied"
            } else {
                "failed"
            };
            audit(db, person.account, &row, "confirm", outcome)?;
        }
    }
    result
}

/// The registry a confirmation needs a script worker for: the person may save
/// this pending proposal, and a script may listen to its write.
pub(crate) fn needs_worker(
    state: &AppState,
    db: &Connection,
    person: &Person<'_>,
    row: &Proposal,
) -> Option<Arc<Registry>> {
    if row.status != "pending" || now() >= row.expires_at {
        return None;
    }
    let op = if row.op == "update" {
        WriteOp::Update
    } else {
        WriteOp::Create
    };
    let registry = crate::data::live_registry(&state.instance.state_dir, db).ok()?;
    let allowed = with_scope(state, db, person, &row.app, None, |scope| {
        let (_, access) = scope.table(&row.table)?;
        Ok(match op {
            WriteOp::Update => access.edit,
            _ => access.create,
        })
    });
    (allowed.unwrap_or(false) && ready::listened(&registry, &ready::writes(&row.table, op, None)))
        .then_some(registry)
}

fn save(
    state: &AppState,
    db: &Connection,
    person: &Person<'_>,
    row: &mut Proposal,
    ready: Option<Ready>,
) -> ApiResult<Value> {
    with_scope(state, db, person, &row.app.clone(), None, |scope| {
        let (_, access) = scope.table(&row.table)?;
        let allowed = if row.op == "update" {
            access.edit
        } else {
            access.create
        };
        if !allowed {
            return Err(not_available());
        }
        match row.status.as_str() {
            "pending" => {}
            "expired" => return Err(expired()),
            _ => return Err(reviewed()),
        }
        expire(db, row)?;
        if row.status == "expired" {
            return Err(expired());
        }
        let mut body = values(row)?;
        if body.is_empty() || body.keys().any(|key| !access.open(key)) {
            return Err(not_available());
        }
        if let Some(id) = row.record_id {
            let live = scope.record(&row.table, id)?.ok_or_else(not_available)?;
            if live.get("sys_version").and_then(Value::as_i64) != row.base_version {
                close(db, row.id, "failed", None, Some("stale"))?;
                return Err(stale());
            }
            body.insert("sys_version".into(), json!(row.base_version));
        }
        let body = Value::Object(body);
        let open = |table: &str, field: &str| {
            scope
                .access
                .tables
                .get(table)
                .is_some_and(|access| access.available(field))
        };
        // The savepoint takes the record, its history and hook writes back on any refusal.
        let mut late = false;
        let saved = crate::data::tx::nested(db, |conn| {
            let mut engine = Engine::new(conn, scope.registry, &scope.policy, scope.crypto);
            engine.reference_gate = Some(&open);
            engine.script_hooks.give(ready);
            let saved = match row.record_id {
                Some(id) => engine.update(&row.table, id, &body),
                None => engine.create(&row.table, &body),
            }?;
            // Hooks take time: the save must also end before the proposal does.
            late = now() >= row.expires_at;
            if late {
                return Err(DataError::Conflict(String::new()));
            }
            Ok(saved)
        });
        if late {
            close(db, row.id, "expired", None, Some("expired"))?;
            row.status = "expired".into();
            return Err(expired());
        }
        let saved = saved.map_err(failure)?;
        let record = saved
            .get("id")
            .and_then(Value::as_i64)
            .ok_or_else(ApiError::internal)?;
        close(db, row.id, "confirmed", Some(record), None)?;
        Ok(json!({"id":row.id,"status":"confirmed","resultRecordId":record}))
    })
}

pub(crate) fn discard(db: &Connection, account: i64, mut row: Proposal) -> ApiResult<Value> {
    expire(db, &mut row)?;
    if row.status != "pending" {
        return Err(if row.status == "expired" {
            expired()
        } else {
            reviewed()
        });
    }
    close(db, row.id, "discarded", None, None)?;
    audit(db, account, &row, "discard", "success")?;
    Ok(json!({"id":row.id,"status":"discarded","resultRecordId":null}))
}
