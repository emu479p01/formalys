use super::bearer::Source;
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
    /// [`ChangeSetPreview::function_fields`] at the time of the proposal.
    #[serde(default)]
    pub function_fields: std::collections::BTreeMap<String, Vec<String>>,
}

pub(crate) struct Proposal {
    pub id: i64,
    pub status: String,
    pub token_name: String,
    pub created_by: String,
    pub created_at: i64,
    pub reviewed_by: Option<String>,
    pub reviewed_at: Option<i64>,
    pub change_set: Value,
    pub preview: Preview,
    /// The chat conversation that made the proposal, if any, and its author.
    pub conversation: Option<(i64, i64)>,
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
            created_by: row.get(3)?,
            created_at: row.get(4)?,
            reviewed_by: row.get(5)?,
            reviewed_at: row.get(6)?,
            change_set: parse(row.get(7)?)?,
            preview: parse(row.get(8)?)?,
            conversation: match row.get::<_, Option<i64>>(9)? {
                Some(conversation) => Some((conversation, row.get(10)?)),
                None => None,
            },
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
    SELECT p.id,p.status,COALESCE(t.name,'AI chat'),a.display_name,p.created_at,
           r.display_name,p.reviewed_at,p.change_set_json,p.preview_json,
           c.conversation_id,conv.account_id
    FROM FW_AiProposal p LEFT JOIN FW_AiToken t ON t.id=p.token_id
    JOIN FW_Account a ON a.id=p.account_id
    LEFT JOIN FW_Account r ON r.id=p.reviewed_by
    LEFT JOIN FW_AiProposalChat c ON c.proposal_id=p.id
    LEFT JOIN FW_AiConversation conv ON conv.id=c.conversation_id";

pub(crate) fn get(db: &Connection, id: i64) -> ApiResult<Proposal> {
    let mut stmt = db.prepare(&format!("{SELECT} WHERE p.id=?"))?;
    let mut rows = stmt.query([id])?;
    Proposal::from_row(rows.next()?.ok_or_else(ApiError::not_found)?)
}

pub(crate) fn list(
    db: &Connection,
    mut visit: impl FnMut(Proposal) -> ApiResult<()>,
) -> ApiResult<()> {
    let mut stmt = db.prepare(&format!(
        "{SELECT} WHERE p.status='pending' OR p.id IN (
            SELECT id FROM FW_AiProposal WHERE status<>'pending'
            ORDER BY reviewed_at DESC, id DESC LIMIT 100
        ) ORDER BY p.id DESC"
    ))?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        visit(Proposal::from_row(row)?)?;
    }
    Ok(())
}

pub(crate) fn create(
    db: &Connection,
    account: i64,
    source: Source,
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
    // Chat proposals may take at most 20 of the 50 places. 1.1.1 counts every pending proposal
    // toward its 50 but hides the chat ones. So after a rollback, 1.1.1 still has 30 places.
    if matches!(source, Source::Chat(_)) {
        let chat_pending: i64 = db.query_row(
            "SELECT count(*) FROM FW_AiProposal
             WHERE account_id=? AND status='pending' AND token_id IS NULL",
            [account],
            |row| row.get(0),
        )?;
        if chat_pending >= 20 {
            return Err(ApiError::conflict(
                "proposal_limit",
                "At most 20 pending chat proposals are allowed",
            ));
        }
    }
    let stored = serde_json::to_string(preview).map_err(|_| ApiError::internal())?;
    let token_id = match source {
        Source::Token(id) => Some(id),
        Source::Chat(_) => None,
    };
    db.execute(
        "INSERT INTO FW_AiProposal(token_id,account_id,change_set_json,preview_json,status,created_at)
         VALUES(?,?,?,?,'pending',?)",
        params![token_id, account, change_set.to_string(), stored, crypto::now()],
    )?;
    let id = db.last_insert_rowid();
    if let Source::Chat(conversation) = source {
        db.execute(
            "INSERT INTO FW_AiProposalChat(proposal_id, conversation_id) VALUES(?,?)",
            params![id, conversation],
        )?;
    }
    Ok(json!({"id": id, "status":"pending", "preview":preview.public}))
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
    let owned = match token.source {
        Source::Token(token_id) => db
            .prepare(
                "SELECT status,created_at,reviewed_at,preview_json
             FROM FW_AiProposal WHERE id=? AND token_id=?",
            )?
            .query_map(params![id, token_id], status_row)?
            .next(),
        Source::Chat(conversation) => db
            .prepare(
                "SELECT p.status,p.created_at,p.reviewed_at,p.preview_json
             FROM FW_AiProposal p JOIN FW_AiProposalChat c ON c.proposal_id=p.id
             WHERE p.id=? AND c.conversation_id=?",
            )?
            .query_map(params![id, conversation], status_row)?
            .next(),
    };
    let (status, created_at, reviewed_at, preview) = owned.ok_or_else(ApiError::not_found)??;
    let preview: Preview = parse(preview)?;
    if !preview.apps.is_subset(&token.apps) {
        return Err(ApiError::not_found());
    }
    Ok(json!({
        "id":id,
        "status":status,
        "createdAt":created_at,
        "reviewedAt":reviewed_at,
    }))
}

type StatusRow = (String, i64, Option<i64>, String);

fn status_row(row: &Row<'_>) -> rusqlite::Result<StatusRow> {
    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
}
