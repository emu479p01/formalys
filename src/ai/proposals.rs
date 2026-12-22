use crate::{
    auth::crypto,
    http::error::{ApiError, ApiResult},
    meta::{self, ChangeSetPreview},
};
use rusqlite::{Connection, Row, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;

#[derive(Serialize, Deserialize)]
pub(crate) struct Preview {
    pub apps: BTreeSet<String>,
    pub revision: String,
    pub owner_only: bool,
    pub executable_changes: Vec<Value>,
    pub public: ChangeSetPreview,
}

pub(crate) struct Proposal {
    pub id: i64,
    pub status: String,
    pub token_name: String,
    pub created_by: Value,
    pub created_at: i64,
    pub reviewed_by: Value,
    pub reviewed_at: Option<i64>,
    pub change_set: Value,
    pub preview: Preview,
}

fn actor(id: Option<i64>, name: Option<String>) -> Value {
    match (id, name) {
        (Some(id), Some(name)) => json!({"id": id, "displayName": name}),
        _ => Value::Null,
    }
}

fn parse<T: serde::de::DeserializeOwned>(value: String) -> ApiResult<T> {
    serde_json::from_str(&value).map_err(|_| ApiError::internal())
}

impl Proposal {
    fn from_row(row: &Row<'_>) -> ApiResult<Self> {
        Ok(Self {
            id: row.get(0)?,
            status: row.get(1)?,
            token_name: row.get(2)?,
            created_by: actor(Some(row.get(3)?), Some(row.get(4)?)),
            created_at: row.get(5)?,
            reviewed_by: actor(row.get(6)?, row.get(7)?),
            reviewed_at: row.get(8)?,
            change_set: parse(row.get(9)?)?,
            preview: parse(row.get(10)?)?,
        })
    }

    pub(crate) fn pending(&self) -> bool {
        self.status == "pending"
    }

    pub(crate) fn require_pending(&self) -> ApiResult<()> {
        if self.pending() {
            Ok(())
        } else {
            Err(ApiError::conflict(
                "reviewed",
                "Proposal has already been reviewed",
            ))
        }
    }
}

const SELECT: &str = "
    SELECT p.id,p.status,t.name,p.account_id,a.display_name,p.created_at,
           p.reviewed_by,r.display_name,p.reviewed_at,p.change_set_json,p.preview_json
    FROM FW_AiProposal p JOIN FW_AiToken t ON t.id=p.token_id
    JOIN FW_Account a ON a.id=p.account_id
    LEFT JOIN FW_Account r ON r.id=p.reviewed_by";

pub(crate) fn get(db: &Connection, id: i64) -> ApiResult<Proposal> {
    let mut stmt = db.prepare(&format!("{SELECT} WHERE p.id=?"))?;
    let mut rows = stmt.query([id])?;
    Proposal::from_row(rows.next()?.ok_or_else(ApiError::not_found)?)
}

pub(crate) fn list(db: &Connection, mut visit: impl FnMut(Proposal)) -> ApiResult<()> {
    let mut stmt = db.prepare(&format!("{SELECT} ORDER BY p.id DESC"))?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        visit(Proposal::from_row(row)?);
    }
    Ok(())
}

pub(crate) fn create(
    db: &Connection,
    account: i64,
    token_id: i64,
    change_set: &Value,
    preview: &Preview,
) -> ApiResult<Value> {
    let pending: i64 = db.query_row(
        "SELECT count(*) FROM FW_AiProposal WHERE account_id=? AND status='pending'",
        [account],
        |row| row.get(0),
    )?;
    if pending >= 50 {
        return Err(ApiError::conflict(
            "proposal_limit",
            "At most 50 pending AI proposals are allowed",
        ));
    }
    let stored = serde_json::to_string(preview).map_err(|_| ApiError::internal())?;
    db.execute(
        "INSERT INTO FW_AiProposal(token_id,account_id,change_set_json,preview_json,status,created_at)
         VALUES(?,?,?,?,'pending',?)",
        params![token_id, account, change_set.to_string(), stored, crypto::now()],
    )?;
    Ok(json!({"id": db.last_insert_rowid(), "status":"pending", "preview":preview.public}))
}

pub(crate) fn review(
    db: &Connection,
    id: i64,
    account: i64,
    status: &str,
    result: Option<&Value>,
) -> rusqlite::Result<()> {
    let count = db.execute(
        "UPDATE FW_AiProposal SET status=?,reviewed_by=?,reviewed_at=?,result_json=?
         WHERE id=? AND status='pending'",
        params![
            status,
            account,
            crypto::now(),
            result.map(Value::to_string),
            id
        ],
    )?;
    if count != 1 {
        return Err(rusqlite::Error::QueryReturnedNoRows);
    }
    Ok(())
}

pub(crate) fn enabled(state: &crate::http::state::AppState) -> ApiResult<()> {
    if state.instance.environment == crate::access::Environment::Dev {
        Ok(())
    } else {
        Err(ApiError::forbidden())
    }
}

pub(crate) fn revision(
    stored: &[Value],
    apps: &BTreeSet<String>,
    app_of: fn(&Value) -> String,
) -> String {
    meta::scoped_revision(stored, &|value| apps.contains(&app_of(value)))
}

pub(crate) fn status(db: &Connection, token: &super::bearer::Bearer, id: i64) -> ApiResult<Value> {
    let mut stmt = db.prepare(
        "SELECT status,created_at,reviewed_at,preview_json
         FROM FW_AiProposal WHERE id=? AND token_id=?",
    )?;
    let mut rows = stmt.query(params![id, token.id])?;
    let row = rows.next()?.ok_or_else(ApiError::not_found)?;
    let preview: Preview = parse(row.get(3)?)?;
    if !preview.apps.is_subset(&token.apps) {
        return Err(ApiError::not_found());
    }
    Ok(json!({
        "id":id,
        "status":row.get::<_, String>(0)?,
        "createdAt":row.get::<_, i64>(1)?,
        "reviewedAt":row.get::<_, Option<i64>>(2)?,
    }))
}
