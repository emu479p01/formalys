use crate::{
    access::{self, ActorVia},
    auth::{self, Caller, crypto, store},
    http::error::{ApiError, ApiResult},
};
use axum::http::StatusCode;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub(crate) const PREFIX: &str = "fmly_ai_";
const SCOPES: [&str; 3] = ["inspect", "validate", "propose"];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CreateToken {
    name: String,
    apps: BTreeSet<String>,
    scopes: BTreeSet<String>,
    expires_in_days: Option<i64>,
}

pub(crate) fn audit(
    db: &Connection,
    actor: Option<i64>,
    operation: &str,
    outcome: &str,
) -> ApiResult<()> {
    access::record_audit(db, actor, ActorVia::Ai, "", operation, outcome)?;
    Ok(())
}

/// Check the actual account again inside the transaction that uses its rights.
pub(crate) fn session_owner(
    db: &Connection,
    caller: &Caller,
    binding: Option<&auth::SessionBinding>,
) -> ApiResult<bool> {
    if !access::account_enabled(db, caller.account_id)
        || !binding.is_some_and(|session| session.active(db, caller.account_id))
    {
        return Err(ApiError::unauthenticated());
    }
    Ok(caller.is_owner && store::is_owner(db, caller.account_id)?)
}

pub(crate) fn list(db: &Connection, account: i64, owner: bool) -> ApiResult<Value> {
    let mut stmt = db.prepare(
        "SELECT t.id,t.name,t.apps_json,t.scopes_json,t.created_at,t.expires_at,t.revoked_at,
                t.last_used_at,t.account_id,a.display_name
         FROM FW_AiToken t JOIN FW_Account a ON a.id=t.account_id
         WHERE ?1 OR t.account_id=?2 ORDER BY t.id DESC",
    )?;
    let mut rows = stmt.query(params![owner, account])?;
    let mut data = Vec::new();
    while let Some(row) = rows.next()? {
        let owner_id: i64 = row.get(8)?;
        data.push(json!({
            "id": row.get::<_, i64>(0)?,
            "name": row.get::<_, String>(1)?,
            "apps": parse_set(row.get_ref(2)?.as_str().map_err(|_| ApiError::internal())?)?,
            "scopes": parse_set(row.get_ref(3)?.as_str().map_err(|_| ApiError::internal())?)?,
            "createdAt": row.get::<_, i64>(4)?,
            "expiresAt": row.get::<_, i64>(5)?,
            "revokedAt": row.get::<_, Option<i64>>(6)?,
            "lastUsedAt": row.get::<_, Option<i64>>(7)?,
            "owner": {"id": owner_id, "displayName": row.get::<_, String>(9)?},
            "mine": owner_id == account,
        }));
    }
    Ok(json!({"data": data}))
}

pub(crate) fn create(
    db: &Connection,
    account: i64,
    body: CreateToken,
    allowed: impl Fn(&str) -> bool,
) -> ApiResult<Value> {
    let name = body.name.trim();
    let days = body.expires_in_days.unwrap_or(30);
    if name.is_empty()
        || name.len() > 120
        || name.chars().any(char::is_control)
        || body.apps.is_empty()
        || body.scopes.is_empty()
        || !body
            .scopes
            .iter()
            .all(|scope| SCOPES.contains(&scope.as_str()))
        || !(1..=365).contains(&days)
    {
        return Err(ApiError::invalid(
            "invalid_token",
            "Enter a name, valid apps and scopes, and an expiry of 1 to 365 days",
        ));
    }
    if !body.apps.iter().all(|app| allowed(app)) {
        return Err(ApiError::forbidden());
    }
    let now = crypto::now();
    let live: i64 = db.query_row(
        "SELECT count(*) FROM FW_AiToken WHERE account_id=? AND revoked_at IS NULL AND expires_at>?",
        params![account, now],
        |row| row.get(0),
    )?;
    if live >= 20 {
        return Err(ApiError::conflict(
            "token_limit",
            "At most 20 active AI tokens are allowed",
        ));
    }
    let random = crypto::random_bytes(32).map_err(|_| ApiError::internal())?;
    let token = format!("{PREFIX}{}", URL_SAFE_NO_PAD.encode(random));
    db.execute(
        "INSERT INTO FW_AiToken(account_id,name,token_hash,apps_json,scopes_json,expires_at,created_at)
         VALUES(?,?,?,?,?,?,?)",
        params![
            account, name, crypto::digest_token(&token),
            set_json(&body.apps), set_json(&body.scopes), now + days * 86400, now,
        ],
    )?;
    Ok(json!({"id":db.last_insert_rowid(), "token":token}))
}

pub(crate) fn creator(db: &Connection, id: i64) -> ApiResult<Option<i64>> {
    Ok(db
        .query_row(
            "SELECT account_id FROM FW_AiToken WHERE id=?",
            [id],
            |row| row.get(0),
        )
        .optional()?)
}

pub(crate) fn revoke(db: &Connection, account: i64, owner: bool, id: i64) -> ApiResult<Value> {
    let changed = db.execute(
        "UPDATE FW_AiToken SET revoked_at=coalesce(revoked_at,?1)
         WHERE id=?2 AND (?3 OR account_id=?4)",
        params![crypto::now(), id, owner, account],
    )?;
    if changed == 0 {
        return Err(ApiError::not_found());
    }
    Ok(json!({"ok":true}))
}

pub(crate) fn parse_set(raw: &str) -> ApiResult<BTreeSet<String>> {
    serde_json::from_str(raw).map_err(|_| ApiError::internal())
}

fn set_json(values: &BTreeSet<String>) -> String {
    json!(values).to_string()
}

pub(crate) fn throttled() -> ApiError {
    ApiError::new(
        StatusCode::TOO_MANY_REQUESTS,
        "ai_rate_limit",
        "Try again later",
    )
}
