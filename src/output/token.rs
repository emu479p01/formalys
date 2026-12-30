//! Service tokens for `/api/views/*`. A token carries no rights of its own:
//! every request reads its creator's rights again.
use crate::access::{ActorVia, record_audit};
use crate::auth::store::may_change_account;
use crate::auth::{Caller, SessionBinding};
use crate::data::DataError;
use crate::http::error::{ApiError, ApiResult};
use crate::meta::Registry;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

pub const PREFIX: &str = "emu_view_";
const MAX_NAME: usize = 120;
const MAX_VIEWS: usize = 100;
const MAX_LIVE_TOKENS: i64 = 500;

pub(crate) fn hash(secret: &str) -> [u8; 32] {
    Sha256::digest(secret.as_bytes()).into()
}

/// A new secret: the prefix and 32 random bytes.
pub(crate) fn new_secret(prefix: &str) -> ApiResult<String> {
    let mut random = [0u8; 32];
    getrandom::fill(&mut random).map_err(|_| ApiError::internal())?;
    Ok(format!("{prefix}{}", URL_SAFE_NO_PAD.encode(random)))
}

/// Unix time of the chosen expiry. `None` means the token does not expire.
pub(crate) fn expiry(tx: &Connection, chosen: Option<&str>) -> ApiResult<Option<i64>> {
    let Some(text) = chosen.filter(|at| !at.is_empty()) else {
        return Ok(None);
    };
    // A leading digit keeps SQLite's words such as `now` out.
    let parsed: Option<i64> = text
        .starts_with(|c: char| c.is_ascii_digit())
        .then(|| {
            tx.query_row(
                "SELECT unixepoch(?1) WHERE unixepoch(?1) > unixepoch()",
                [text],
                |row| row.get(0),
            )
            .optional()
        })
        .transpose()?
        .flatten();
    let at = parsed.ok_or_else(|| unprocessable("Token expiry must be a valid future date"))?;
    Ok(Some(at))
}

/// The token a request presented.
#[derive(Clone)]
pub struct Presented {
    hash: [u8; 32],
    view: String,
}

impl Presented {
    /// `None` when the header is not a bearer credential.
    pub fn from_header(header: &str, view: &str) -> Option<Self> {
        let secret = header.strip_prefix("Bearer ")?.trim();
        Some(Self {
            hash: hash(secret),
            view: view.to_string(),
        })
    }
}

/// What a live token names: its id, its creator and whether the view is in it.
pub(super) struct Live {
    pub id: i64,
    pub account_id: i64,
    pub in_scope: bool,
}

/// `None` for an unknown, revoked or expired token.
pub(super) fn find(db: &Connection, presented: &Presented) -> rusqlite::Result<Option<Live>> {
    db.query_row(
        "SELECT t.id, t.account_id,
                EXISTS(SELECT 1 FROM FW_ViewTokenScope s WHERE s.tokenId=t.id AND s.viewName=?2)
         FROM FW_ViewToken t
         WHERE t.tokenHash=?1 AND t.revokedAt IS NULL
           AND (t.expiresAt IS NULL OR t.expiresAt > unixepoch())",
        params![presented.hash.as_slice(), presented.view],
        |row| {
            Ok(Live {
                id: row.get(0)?,
                account_id: row.get(1)?,
                in_scope: row.get(2)?,
            })
        },
    )
    .optional()
}

/// Owner routes look at ownership again inside the transaction they use.
pub(crate) fn require_owner(tx: &Transaction<'_>, caller: &Caller) -> ApiResult<()> {
    let owner = caller.is_owner
        && crate::access::account_enabled(tx, caller.account_id)
        && crate::auth::store::is_owner(tx, caller.account_id)?;
    if owner {
        Ok(())
    } else {
        Err(ApiError::forbidden())
    }
}

pub(crate) fn unprocessable(message: impl Into<String>) -> ApiError {
    super::OutputError::Data(DataError::Invalid(message.into())).into()
}

fn audit(tx: &Transaction<'_>, caller: &Caller, operation: &str) -> ApiResult<()> {
    record_audit(
        tx,
        Some(caller.account_id),
        ActorVia::Session,
        "",
        operation,
        "success",
    )?;
    Ok(())
}

const ISO: &str = "strftime('%Y-%m-%dT%H:%M:%SZ', {}, 'unixepoch')";

pub(crate) fn iso(column: &str) -> String {
    ISO.replace("{}", column)
}

pub fn list(db: &mut Connection, caller: &Caller) -> ApiResult<Value> {
    let tx = db.transaction()?;
    require_owner(&tx, caller)?;
    let sql = format!(
        "SELECT id, name, {}, {}, {}, {}, createdBy,
                revokedAt IS NULL AND (expiresAt IS NULL OR expiresAt > unixepoch()),
                account_id
         FROM FW_ViewToken ORDER BY id DESC",
        iso("expiresAt"),
        iso("lastUsedAt"),
        iso("revokedAt"),
        iso("createdAt"),
    );
    let mut tokens = Vec::new();
    {
        let mut statement = tx.prepare(&sql)?;
        let mut scope =
            tx.prepare("SELECT viewName FROM FW_ViewTokenScope WHERE tokenId=?1 ORDER BY 1")?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            let views = scope
                .query_map([id], |row| row.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            tokens.push(json!({
                "id": id,
                "name": row.get::<_, String>(1)?,
                "enabled": row.get::<_, bool>(7)?,
                "expiresAt": row.get::<_, Option<String>>(2)?,
                "lastUsedAt": row.get::<_, Option<String>>(3)?,
                "revokedAt": row.get::<_, Option<String>>(4)?,
                "createdAt": row.get::<_, String>(5)?,
                "createdBy": row.get::<_, String>(6)?,
                "canRevoke": may_change_account(&tx, caller.account_id, row.get(8)?)?,
                "views": views,
            }));
        }
    }
    audit(&tx, caller, "view-token.list")?;
    tx.commit()?;
    Ok(json!({ "data": tokens }))
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewToken {
    #[serde(default)]
    name: String,
    #[serde(default)]
    views: Vec<String>,
    #[serde(default)]
    expires_at: Option<String>,
}

/// Returns the only copy of the secret.
pub(crate) fn create(
    db: &mut Connection,
    caller: &Caller,
    session: Option<&SessionBinding>,
    registry: &Registry,
    request: NewToken,
) -> ApiResult<Value> {
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    crate::auth::still_signed_in(&tx, caller, session)?;
    require_owner(&tx, caller)?;
    let name = request.name.trim();
    if name.is_empty() {
        return Err(unprocessable("Token name is required"));
    }
    if name.chars().count() > MAX_NAME {
        return Err(unprocessable(format!(
            "Token name is longer than {MAX_NAME} characters"
        )));
    }
    let views: BTreeSet<&str> = request.views.iter().map(String::as_str).collect();
    if views.is_empty() {
        return Err(unprocessable("At least one View scope is required"));
    }
    if views.len() > MAX_VIEWS {
        return Err(unprocessable(format!(
            "A token names at most {MAX_VIEWS} views"
        )));
    }
    if let Some(unknown) = views.iter().find(|view| registry.view(view).is_none()) {
        return Err(unprocessable(format!("Unknown view '{unknown}'")));
    }
    let expires = expiry(&tx, request.expires_at.as_deref())?;
    let live: i64 = tx.query_row(
        "SELECT count(*) FROM FW_ViewToken
         WHERE revokedAt IS NULL AND (expiresAt IS NULL OR expiresAt > unixepoch())",
        [],
        |row| row.get(0),
    )?;
    if live >= MAX_LIVE_TOKENS {
        return Err(unprocessable("Too many view tokens. Revoke one first"));
    }
    let secret = new_secret(PREFIX)?;
    tx.execute(
        "INSERT INTO FW_ViewToken(name, tokenHash, account_id, createdBy, expiresAt)
         VALUES(?1, ?2, ?3, ?4, ?5)",
        params![
            name,
            hash(&secret).as_slice(),
            caller.account_id,
            caller.email,
            expires
        ],
    )?;
    let id = tx.last_insert_rowid();
    for view in &views {
        tx.execute(
            "INSERT INTO FW_ViewTokenScope(tokenId, viewName) VALUES(?1, ?2)",
            params![id, view],
        )?;
    }
    let expires_at: Option<String> =
        tx.query_row(&format!("SELECT {}", iso("?1")), [expires], |row| {
            row.get(0)
        })?;
    audit(&tx, caller, "view-token.create")?;
    tx.commit()?;
    Ok(json!({
        "id": id,
        "name": name,
        "views": views,
        "expiresAt": expires_at,
        "token": secret,
    }))
}

pub fn revoke(db: &mut Connection, caller: &Caller, id: &str) -> ApiResult<Value> {
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    require_owner(&tx, caller)?;
    let id: i64 = id.parse().unwrap_or(0);
    let creator: Option<i64> = tx
        .query_row(
            "SELECT account_id FROM FW_ViewToken WHERE id=?1 AND revokedAt IS NULL",
            [id],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(creator) = creator
        && !may_change_account(&tx, caller.account_id, creator)?
    {
        return Err(ApiError::forbidden());
    }
    let changed = tx.execute(
        "UPDATE FW_ViewToken SET revokedAt=unixepoch() WHERE id=?1 AND revokedAt IS NULL",
        [id],
    )?;
    if changed == 0 {
        return Err(ApiError::not_found());
    }
    audit(&tx, caller, "view-token.revoke")?;
    tx.commit()?;
    Ok(json!({ "ok": true }))
}
