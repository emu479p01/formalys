//! Service tokens for `/api/v1/functions`. A token carries no rights of its own:
//! every request reads the token, its maker and its run-as account again.
use crate::access::{ActorVia, record_audit};
use crate::auth::store::{holds_owner_right, is_owner, may_change_account};
use crate::auth::{Caller, SessionBinding};
use crate::http::error::{ApiError, ApiResult};
use crate::meta::{FunctionMeta, Registry};
use crate::output::token::{expiry, hash, iso, new_secret, require_owner, unprocessable};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

pub(crate) const PREFIX: &str = "fmly_fn_";
const MAX_NAME: usize = 120;
const MAX_FUNCTIONS: usize = 100;
const MAX_LIVE_TOKENS: i64 = 500;
const CALLS_PER_MINUTE: usize = 120;
/// Of the three action workers, so that one stays free for signed-in people.
const RUNNING_AT_ONCE: usize = 2;
/// What a refused program waits while other tokens hold both places.
pub(crate) const BUSY_RETRY_SECONDS: u64 = 5;
const MINUTE: Duration = Duration::from_secs(60);

/// A token that may be used now.
#[derive(Clone, Copy)]
pub(crate) struct Live {
    pub id: i64,
    pub run_as: i64,
}

/// The hash of the function token a header presents.
pub(crate) fn presented(header: &str) -> Option<[u8; 32]> {
    let (scheme, secret) = header.split_once(' ')?;
    (scheme.eq_ignore_ascii_case("bearer") && secret.starts_with(PREFIX)).then(|| hash(secret))
}

/// The token of one column value, if it is not revoked or expired, its maker is
/// still an enabled Master Admin and its run-as account is enabled.
fn live(
    db: &Connection,
    column: &str,
    value: &dyn rusqlite::ToSql,
) -> rusqlite::Result<Option<Live>> {
    let found: Option<(i64, i64, i64)> = db
        .query_row(
            &format!(
                "SELECT t.id, t.account_id, t.run_as FROM FW_FunctionToken t
                 JOIN FW_Account c ON c.id=t.account_id AND c.enabled=1
                 JOIN FW_Account r ON r.id=t.run_as AND r.enabled=1
                 WHERE t.{column}=?1 AND t.revokedAt IS NULL
                   AND (t.expiresAt IS NULL OR t.expiresAt > unixepoch())"
            ),
            [value],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((id, maker, run_as)) = found else {
        return Ok(None);
    };
    // An account other than the maker was not a Master Admin at creation.
    let usable = is_owner(db, maker)? && (run_as == maker || !holds_owner_right(db, run_as)?);
    Ok(usable.then_some(Live { id, run_as }))
}

pub(crate) fn find(db: &Connection, secret_hash: &[u8; 32]) -> rusqlite::Result<Option<Live>> {
    live(db, "tokenHash", &secret_hash.as_slice())
}

/// Whether the token is still usable, runs as this account and names the function.
pub(crate) fn covers(
    db: &Connection,
    id: i64,
    account_id: i64,
    function: &str,
) -> rusqlite::Result<bool> {
    Ok(
        live(db, "id", &id)?.is_some_and(|token| token.run_as == account_id)
            && db.query_row(
                "SELECT EXISTS(SELECT 1 FROM FW_FunctionTokenScope
                 WHERE tokenId=?1 AND functionName=?2)",
                params![id, function],
                |row| row.get(0),
            )?,
    )
}

/// Takes the functions that are no longer published out of every token, for good, and
/// revokes a token left with none. Runs in the transaction that publishes `registry`.
pub(crate) fn drop_missing(db: &Connection, registry: &Registry) -> rusqlite::Result<()> {
    let names = db
        .prepare("SELECT DISTINCT functionName FROM FW_FunctionTokenScope")?
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for name in names
        .iter()
        .filter(|name| registry.function(name).is_none())
    {
        db.execute(
            "UPDATE FW_FunctionToken SET revokedAt=unixepoch()
             WHERE revokedAt IS NULL
               AND id IN (SELECT tokenId FROM FW_FunctionTokenScope WHERE functionName=?1)
               AND id NOT IN (SELECT tokenId FROM FW_FunctionTokenScope WHERE functionName<>?1)",
            [name],
        )?;
        db.execute(
            "DELETE FROM FW_FunctionTokenScope WHERE functionName=?1",
            [name],
        )?;
        db.execute("DELETE FROM FW_FunctionCall WHERE functionName=?1", [name])?;
    }
    Ok(())
}

fn label(function: &FunctionMeta) -> &str {
    function.label.as_deref().unwrap_or(&function.name)
}

/// The functions of the token that can run now.
pub(crate) fn runnable(db: &Connection, registry: &Registry, token: Live) -> ApiResult<Value> {
    let names = db
        .prepare("SELECT functionName FROM FW_FunctionTokenScope WHERE tokenId=?1 ORDER BY 1")?
        .query_map([token.id], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    let mut functions = Vec::new();
    for name in names {
        if let Some(function) = registry.function(&name)
            && function.image_input.is_none()
            && super::action::may_run(db, registry, token.run_as, &name)?
        {
            functions.push(json!({"name": name, "label": label(function)}));
        }
    }
    Ok(json!({ "functions": functions }))
}

#[derive(Default)]
struct Calls {
    recent: HashMap<i64, VecDeque<Instant>>,
    running: HashSet<i64>,
}

/// The call limits, in memory.
#[derive(Clone, Default)]
pub(crate) struct Limiter(Arc<Mutex<Calls>>);

/// Why a call did not get a place.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// The token itself is over its limit or already running; seconds to wait.
    OwnLimit(u64),
    /// Other tokens hold every place.
    Busy,
}

/// A running call. Dropping it frees its place.
pub(crate) struct Running(Limiter, i64);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.calls().running.remove(&self.1);
    }
}

impl Calls {
    /// The seconds until the token may send another request, if it is over its limit.
    fn wait(&mut self, id: i64, now: Instant) -> Option<u64> {
        let recent = self.recent.entry(id).or_default();
        while recent.front().is_some_and(|at| now - *at >= MINUTE) {
            recent.pop_front();
        }
        let first = recent.front()?;
        (recent.len() >= CALLS_PER_MINUTE).then(|| (MINUTE - (now - *first)).as_secs().max(1))
    }

    /// Counts one request of the token, or says how many seconds to wait.
    fn count(&mut self, id: i64) -> Result<(), u64> {
        let now = Instant::now();
        if let Some(seconds) = self.wait(id, now) {
            return Err(seconds);
        }
        self.recent.entry(id).or_default().push_back(now);
        Ok(())
    }
}

impl Limiter {
    fn calls(&self) -> std::sync::MutexGuard<'_, Calls> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn count(&self, id: i64) -> Result<(), u64> {
        self.calls().count(id)
    }

    /// A place to run one function. A refused call is not counted.
    pub(crate) fn start(&self, id: i64) -> Result<Running, Refusal> {
        let mut calls = self.calls();
        if calls.running.contains(&id) {
            return Err(Refusal::OwnLimit(1));
        }
        if let Some(seconds) = calls.wait(id, Instant::now()) {
            return Err(Refusal::OwnLimit(seconds));
        }
        if calls.running.len() >= RUNNING_AT_ONCE {
            return Err(Refusal::Busy);
        }
        calls.count(id).map_err(Refusal::OwnLimit)?;
        calls.running.insert(id);
        Ok(Running(self.clone(), id))
    }
}

fn audit(db: &Connection, caller: &Caller, operation: &str) -> ApiResult<()> {
    record_audit(
        db,
        Some(caller.account_id),
        ActorVia::Session,
        "",
        operation,
        "success",
    )?;
    Ok(())
}

/// The tokens, and what a new one may name: functions and run-as accounts.
pub(crate) fn list(db: &mut Connection, caller: &Caller, registry: &Registry) -> ApiResult<Value> {
    let tx = db.transaction()?;
    require_owner(&tx, caller)?;
    let sql = format!(
        "SELECT t.id, t.name, {}, {}, {}, {}, t.createdBy,
                t.revokedAt IS NULL AND (t.expiresAt IS NULL OR t.expiresAt > unixepoch()),
                t.account_id, t.run_as, r.email, r.display_name
         FROM FW_FunctionToken t JOIN FW_Account r ON r.id=t.run_as ORDER BY t.id DESC",
        iso("t.expiresAt"),
        iso("t.lastUsedAt"),
        iso("t.revokedAt"),
        iso("t.createdAt"),
    );
    let mut tokens = Vec::new();
    {
        let mut statement = tx.prepare(&sql)?;
        let mut scope = tx.prepare(
            "SELECT functionName FROM FW_FunctionTokenScope WHERE tokenId=?1 ORDER BY 1",
        )?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            let functions = scope
                .query_map([id], |row| row.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            let run_as: i64 = row.get(9)?;
            tokens.push(json!({
                "id": id,
                "name": row.get::<_, String>(1)?,
                "enabled": row.get::<_, bool>(7)?,
                "expiresAt": row.get::<_, Option<String>>(2)?,
                "lastUsedAt": row.get::<_, Option<String>>(3)?,
                "revokedAt": row.get::<_, Option<String>>(4)?,
                "createdAt": row.get::<_, String>(5)?,
                "createdBy": row.get::<_, String>(6)?,
                "canRevoke": may_revoke(&tx, caller.account_id, row.get(8)?, run_as)?,
                "runAs": {
                    "id": run_as,
                    "email": row.get::<_, String>(10)?,
                    "displayName": row.get::<_, String>(11)?,
                },
                "functions": functions,
            }));
        }
    }
    let mut accounts = Vec::new();
    {
        let mut statement = tx.prepare(
            "SELECT id, email, display_name FROM FW_Account WHERE enabled=1 ORDER BY id",
        )?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            let own = id == caller.account_id;
            if own || !holds_owner_right(&tx, id)? {
                accounts.push(json!({
                    "id": id,
                    "email": row.get::<_, String>(1)?,
                    "displayName": row.get::<_, String>(2)?,
                    "self": own,
                }));
            }
        }
    }
    let mut functions: Vec<_> = registry
        .sources()
        .iter()
        .filter(|artifact| artifact.get("kind").and_then(Value::as_str) == Some("function"))
        .filter_map(|artifact| registry.function(artifact.get("name")?.as_str()?))
        .filter(|function| function.image_input.is_none())
        .map(|function| (function.name.as_str(), label(function)))
        .collect();
    functions.sort_unstable();
    functions.dedup();
    let functions: Vec<Value> = functions
        .into_iter()
        .map(|(name, label)| json!({"name": name, "label": label}))
        .collect();
    audit(&tx, caller, "function-token.list")?;
    tx.commit()?;
    Ok(json!({ "data": tokens, "functions": functions, "accounts": accounts }))
}

fn may_revoke(db: &Connection, actor: i64, maker: i64, run_as: i64) -> rusqlite::Result<bool> {
    Ok(may_change_account(db, actor, maker)? && may_change_account(db, actor, run_as)?)
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct NewToken {
    #[serde(default)]
    name: String,
    #[serde(default)]
    functions: Vec<String>,
    #[serde(default)]
    run_as: i64,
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
    let functions: BTreeSet<&str> = request.functions.iter().map(String::as_str).collect();
    if functions.is_empty() {
        return Err(unprocessable("Choose at least one function"));
    }
    if functions.len() > MAX_FUNCTIONS {
        return Err(unprocessable(format!(
            "A token names at most {MAX_FUNCTIONS} functions"
        )));
    }
    for function in &functions {
        match registry.function(function) {
            None => return Err(unprocessable(format!("Unknown function '{function}'"))),
            Some(entry) if entry.image_input.is_some() => {
                return Err(unprocessable(format!(
                    "Function '{function}' takes images and cannot run with a token"
                )));
            }
            Some(_) => {}
        }
    }
    let run_as = request.run_as;
    let allowed = crate::access::account_enabled(&tx, run_as)
        && (run_as == caller.account_id || !holds_owner_right(&tx, run_as)?);
    if !allowed {
        return Err(unprocessable(
            "Run as your own account, or an enabled account that is not a Master Admin",
        ));
    }
    let expires = expiry(&tx, request.expires_at.as_deref())?;
    let live: i64 = tx.query_row(
        "SELECT count(*) FROM FW_FunctionToken
         WHERE revokedAt IS NULL AND (expiresAt IS NULL OR expiresAt > unixepoch())",
        [],
        |row| row.get(0),
    )?;
    if live >= MAX_LIVE_TOKENS {
        return Err(unprocessable("Too many function tokens. Revoke one first"));
    }
    let secret = new_secret(PREFIX)?;
    tx.execute(
        "INSERT INTO FW_FunctionToken(name, tokenHash, account_id, run_as, createdBy, expiresAt)
         VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            name,
            hash(&secret).as_slice(),
            caller.account_id,
            run_as,
            caller.email,
            expires
        ],
    )?;
    let id = tx.last_insert_rowid();
    for function in &functions {
        tx.execute(
            "INSERT INTO FW_FunctionTokenScope(tokenId, functionName) VALUES(?1, ?2)",
            params![id, function],
        )?;
    }
    let expires_at: Option<String> =
        tx.query_row(&format!("SELECT {}", iso("?1")), [expires], |row| {
            row.get(0)
        })?;
    audit(&tx, caller, "function-token.create")?;
    tx.commit()?;
    Ok(json!({
        "id": id,
        "name": name,
        "functions": functions,
        "runAs": run_as,
        "expiresAt": expires_at,
        "token": secret,
    }))
}

pub(crate) fn revoke(db: &mut Connection, caller: &Caller, id: &str) -> ApiResult<Value> {
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    require_owner(&tx, caller)?;
    let id: i64 = id.parse().unwrap_or(0);
    let found: Option<(i64, i64)> = tx
        .query_row(
            "SELECT account_id, run_as FROM FW_FunctionToken WHERE id=?1 AND revokedAt IS NULL",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((maker, run_as)) = found else {
        return Err(ApiError::not_found());
    };
    if !may_revoke(&tx, caller.account_id, maker, run_as)? {
        return Err(ApiError::forbidden());
    }
    tx.execute(
        "UPDATE FW_FunctionToken SET revokedAt=unixepoch() WHERE id=?1",
        [id],
    )?;
    audit(&tx, caller, "function-token.revoke")?;
    tx.commit()?;
    Ok(json!({ "ok": true }))
}

#[cfg(test)]
mod tests {
    use super::{CALLS_PER_MINUTE, Limiter, Refusal};

    #[test]
    fn one_call_runs_per_token_and_two_in_all() {
        let calls = Limiter::default();
        let first = calls.start(1).unwrap();
        assert_eq!(calls.start(1).err(), Some(Refusal::OwnLimit(1)));
        let second = calls.start(2).unwrap();
        assert_eq!(calls.start(3).err(), Some(Refusal::Busy));
        // Its own call is running: that is the token's limit, not a busy server.
        assert_eq!(calls.start(2).err(), Some(Refusal::OwnLimit(1)));
        for _ in 0..CALLS_PER_MINUTE {
            calls.count(4).unwrap();
        }
        assert!(matches!(calls.start(4).err(), Some(Refusal::OwnLimit(_))));
        drop(first);
        assert!(calls.start(3).is_ok());
        drop(second);
    }
}
