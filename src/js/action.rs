use super::ready::Ready;
use super::{function_token, host_api::DataHost, idempotency::Repeat, params, worker};
use crate::{
    access::{ActorVia, Environment, PolicyGrants, app_grant, eval, record_audit},
    auth::{Caller, SessionBinding, store},
    data::DataError,
    data::{
        DataPolicy, FileRefs, NoFiles, live_registry, open_crypto,
        secrets::{SecretScope, mask_text, mask_value},
    },
    http::error::{ApiError, ApiResult},
    meta::Registry,
};
use axum::{
    Json,
    response::{IntoResponse, Response},
};
use formalys_js::{Host, Limits, ScriptError, Worker};
use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    collections::HashSet,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

/// What the caller signed in with. It is looked at again wherever the call uses a right.
#[derive(Clone)]
pub(crate) enum Credential {
    Session(SessionBinding),
    /// A token that names this function and runs as the caller.
    FunctionToken(i64),
}

impl Credential {
    fn active(&self, db: &Connection, account_id: i64, function: &str) -> bool {
        match self {
            Self::Session(session) => session.active(db, account_id),
            Self::FunctionToken(id) => {
                function_token::covers(db, *id, account_id, function).unwrap_or(false)
            }
        }
    }
}

/// Whether the account may run the function now.
pub(crate) fn may_run(
    db: &Connection,
    registry: &Registry,
    account_id: i64,
    name: &str,
) -> rusqlite::Result<bool> {
    if store::is_owner(db, account_id)? {
        return Ok(true);
    }
    let app = registry
        .function(name)
        .and_then(|entry| entry.app.as_deref())
        .unwrap_or_default();
    if app.is_empty() || !app_grant(db, account_id, app, false).open {
        return Ok(false);
    }
    let roles = eval::roles_of(db, account_id)?;
    Ok(eval::effective(registry, &roles).functions.contains(name))
}

pub(crate) struct Action {
    pub caller: Caller,
    pub credential: Credential,
    pub name: String,
    pub args: Value,
    pub state_dir: PathBuf,
    pub environment: Environment,
    /// The `Idempotency-Key` of a call by a function token.
    pub repeat: Option<Repeat>,
}

struct Authorized {
    registry: Arc<Registry>,
    revision: i64,
    owner: bool,
    asynchronous: bool,
}

pub(crate) enum Prepared {
    Completed(Response),
    Async(Box<AsyncAction>),
}

pub(crate) struct AsyncAction {
    action: Action,
    verified: Authorized,
    database: PathBuf,
}

impl Action {
    /// For [`ready::db`]: the registry to load a worker from before the call
    /// takes the database lock. Only a transactional function that the caller
    /// may run loads it under the lock. It records nothing: a refusal is answered
    /// and audited by the call itself.
    pub(crate) fn needs_worker(
        &self,
    ) -> impl Fn(&Connection) -> Option<Arc<Registry>> + Send + Sync + 'static {
        let id = self.caller.account_id;
        let (credential, name) = (self.credential.clone(), self.name.clone());
        let state_dir = self.state_dir.clone();
        let limited = self.repeat.as_ref().is_some_and(|r| r.only_stored);
        move |db| {
            let registry = live_registry(&state_dir, db).ok()?;
            let function = registry.function(&name)?;
            let transactional = function.execution_mode.as_deref() != Some("async");
            let token_image = matches!(credential, Credential::FunctionToken(_))
                && function.image_input.is_some();
            let allowed = !limited
                && transactional
                && !token_image
                && credential.active(db, id, &name)
                && may_run(db, &registry, id, &name).unwrap_or(false);
            allowed.then_some(registry)
        }
    }

    pub(crate) fn prepare(mut self, db: &Connection, ready: Option<Ready>) -> ApiResult<Prepared> {
        let registry = live_registry(&self.state_dir, db).map_err(|_| ApiError::internal())?;
        let owner = self.authorize(db, &registry)?;
        // A stored answer comes before the check of the arguments: what the first
        // call changed must not refuse its repeat.
        if let Some(repeat) = &mut self.repeat {
            repeat.args = super::idempotency::args_hash(&self.args);
            if let Some(response) = repeat.stored(db, &self.name)? {
                return Ok(Prepared::Completed(response));
            }
            if repeat.only_stored {
                return Err(ApiError::new(
                    axum::http::StatusCode::TOO_MANY_REQUESTS,
                    "rate_limit",
                    "Try again later",
                ));
            }
        }
        let subject = params::Subject {
            account_id: self.caller.account_id,
            email: &self.caller.email,
            owner,
            environment: self.environment,
            state_dir: &self.state_dir,
        };
        let args = std::mem::take(&mut self.args);
        self.args = params::check_arguments(db, &registry, &subject, &self.name, args)?;
        let function = registry.function(&self.name);
        let asynchronous = function.and_then(|f| f.execution_mode.as_deref()) == Some("async");
        let verified = Authorized {
            revision: revision(db)?,
            registry,
            owner,
            asynchronous,
        };
        if let Some(config) = verified
            .registry
            .function(&self.name)
            .and_then(|f| f.image_input.as_ref())
        {
            validate_images(&mut self.args, config, &NoFiles)?;
        }
        if asynchronous {
            let database = db
                .path()
                .filter(|path| !path.is_empty())
                .ok_or_else(ApiError::internal)?;
            return Ok(Prepared::Async(Box::new(AsyncAction {
                action: self,
                verified,
                database: database.into(),
            })));
        }
        // With a key, the answer commits together with the work of the function.
        let around = match &self.repeat {
            Some(_) => Some(Transaction::new_unchecked(
                db,
                TransactionBehavior::Immediate,
            )?),
            None => None,
        };
        let mut host = ActionHost {
            action: &self,
            verified: &verified,
            connection: ActionConnection::Borrowed(db),
            level: 0,
            enclosed: around.is_some(),
            started: false,
            disclosed: RefCell::new(Vec::new()),
        };
        let value = self.invoke(&verified, &mut host, ready)?;
        if let (Some(around), Some(repeat)) = (around, &self.repeat) {
            let result = Ok(value);
            repeat.keep(&around, &self.name, &result)?;
            around.commit()?;
            return result.map(|value| Prepared::Completed(Json(value).into_response()));
        }
        Ok(Prepared::Completed(Json(value).into_response()))
    }

    /// The contract of the function, under the same rights as running it.
    pub(crate) fn describe(self, db: &Connection) -> ApiResult<Value> {
        let registry = live_registry(&self.state_dir, db).map_err(|_| ApiError::internal())?;
        self.authorize(db, &registry)?;
        // A person reads it in their language; a program gets the stored texts.
        let locale: Option<String> = match self.credential {
            Credential::Session(_) => Some(db.query_row(
                "SELECT locale FROM FW_Account WHERE id = ?1",
                [self.caller.account_id],
                |row| row.get(0),
            )?),
            Credential::FunctionToken(_) => None,
        };
        params::contract(&registry, &self.name, locale.as_deref())
    }

    fn authorize(&self, db: &Connection, registry: &Registry) -> ApiResult<bool> {
        let id = self.caller.account_id;
        let active = self.credential.active(db, id, &self.name);
        let owner = active && store::is_owner(db, id)?;
        // A function that takes images is never open to a token.
        let images = matches!(self.credential, Credential::FunctionToken(_))
            && registry
                .function(&self.name)
                .is_some_and(|function| function.image_input.is_some());
        let allowed = !images && (owner || active && may_run(db, registry, id, &self.name)?);
        if !allowed {
            record_audit(
                db,
                Some(id),
                ActorVia::Script,
                "",
                "function.invoke",
                "denied",
            )?;
            return Err(ApiError::not_found());
        }
        Ok(owner)
    }

    fn invoke(
        &self,
        verified: &Authorized,
        host: &mut ActionHost<'_>,
        ready: Option<Ready>,
    ) -> ApiResult<Value> {
        let budget = if verified.asynchronous {
            worker::Budget::Async
        } else {
            worker::Budget::Transaction
        };
        let worker = match ready.filter(|ready| ready.fits(&verified.registry)) {
            Some(ready) => ready.into_worker(),
            None => worker::load(&verified.registry, budget),
        };
        let mut worker = worker
            .map_err(|error| action_error(error, verified.owner, budget))?
            .ok_or_else(ApiError::not_found)?;
        if !worker.actions().contains(&self.name) {
            return Err(ApiError::not_found());
        }
        // An async function commits as it goes, so the key is marked before it starts.
        if let Some(repeat) = &self.repeat
            && verified.asynchronous
        {
            let db = host.connection.borrow()?;
            repeat.begin(&db, &self.name)?;
            host.started = true;
        }
        let outcome = worker.invoke(host, &self.caller.email, &self.name, &self.args.to_string());
        let disclosed = host.disclosed.borrow().clone();
        let result = outcome.map_err(|mut error| {
            error.message = mask_text(&error.message, &disclosed);
            action_error(error, verified.owner, budget)
        })?;
        let db = host.connection.borrow()?;
        if !self
            .credential
            .active(&db, self.caller.account_id, &self.name)
            || revision(&db)? != verified.revision
        {
            return Err(ApiError::not_found());
        }
        let owner = self.authorize(&db, &verified.registry)?;
        if owner {
            record_audit(
                &db,
                Some(self.caller.account_id),
                ActorVia::Script,
                "",
                "function.invoke",
                "success",
            )?;
        }
        match result.value {
            Some(value) => {
                let mut value: Value =
                    serde_json::from_str(&value).map_err(|_| ApiError::internal())?;
                // Clear values read during this call never leave the server.
                mask_value(&mut value, &disclosed);
                Ok(value)
            }
            None => Ok(json!({"ok": true})),
        }
    }
}

impl AsyncAction {
    pub(crate) fn invoke(&self) -> ApiResult<Value> {
        let mut host = ActionHost {
            action: &self.action,
            verified: &self.verified,
            connection: ActionConnection::Idle(&self.database),
            level: 0,
            enclosed: false,
            started: false,
            disclosed: RefCell::new(Vec::new()),
        };
        let result = self.action.invoke(&self.verified, &mut host, None);
        let started = host.started;
        drop(host);
        // A failure is stored too, since parts may be saved. If storing fails the
        // marker stays, and the key is not run again.
        if started
            && let Some(repeat) = &self.action.repeat
            && let Ok(db) = ActionConnection::Idle(&self.database).borrow()
        {
            let _ = repeat.keep(&db, &self.action.name, &result);
        }
        result
    }
}

enum ActionConnection<'a> {
    Borrowed(&'a Connection),
    Idle(&'a Path),
    Transaction(&'a Path, Connection),
}

enum ConnectionForCall<'a> {
    Borrowed(&'a Connection),
    Owned(Connection),
}

impl std::ops::Deref for ConnectionForCall<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        match self {
            Self::Borrowed(db) => db,
            Self::Owned(db) => db,
        }
    }
}

impl ActionConnection<'_> {
    fn borrow(&self) -> rusqlite::Result<ConnectionForCall<'_>> {
        match self {
            Self::Borrowed(db) => Ok(ConnectionForCall::Borrowed(db)),
            Self::Transaction(_, db) => Ok(ConnectionForCall::Borrowed(db)),
            Self::Idle(path) => {
                let db = Connection::open_with_flags(
                    path,
                    OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
                )?;
                db.execute_batch("PRAGMA foreign_keys = ON; PRAGMA trusted_schema = OFF;")?;
                db.busy_timeout(Duration::from_secs(5))?;
                Ok(ConnectionForCall::Owned(db))
            }
        }
    }
}

struct ActionHost<'a> {
    action: &'a Action,
    verified: &'a Authorized,
    connection: ActionConnection<'a>,
    level: u32,
    /// A transaction around the whole call is open, so the function's own is a savepoint.
    enclosed: bool,
    /// The marker of the call's key is stored.
    started: bool,
    /// Clear encrypted values this request handed to the function.
    disclosed: RefCell<Vec<String>>,
}

impl ActionHost<'_> {
    fn authorize(&self, db: &Connection) -> Result<bool, ScriptError> {
        let authorizing = || -> ApiResult<bool> {
            if revision(db)? != self.verified.revision {
                return Err(ApiError::not_found());
            }
            self.action.authorize(db, &self.verified.registry)
        };
        authorizing().map_err(|_| ScriptError::new("SecurityError", "Access denied"))
    }

    fn end_transaction(&mut self, rollback: bool) -> Result<(), ScriptError> {
        if self.level == 0 {
            return Err(tx_failed());
        }
        let db = self.connection.borrow().map_err(|_| tx_failed())?;
        let denied = (!rollback)
            .then(|| self.authorize(&db))
            .and_then(Result::err);
        let rollback = rollback || denied.is_some();
        if self.level == 1 && !self.enclosed {
            let sql = if rollback { "ROLLBACK" } else { "COMMIT" };
            db.execute_batch(sql).map_err(|_| tx_failed())?;
            drop(db);
            if let ActionConnection::Transaction(path, _) = &self.connection {
                self.connection = ActionConnection::Idle(path);
            }
        } else {
            let name = format!("action_{}", self.level);
            if rollback {
                db.execute_batch(&format!("ROLLBACK TO {name}"))
                    .map_err(|_| tx_failed())?;
            }
            db.execute_batch(&format!("RELEASE {name}"))
                .map_err(|_| tx_failed())?;
        }
        self.level -= 1;
        if let Some(error) = denied {
            return Err(error);
        }
        Ok(())
    }
}

impl Host for ActionHost<'_> {
    fn begin(&mut self) -> Result<(), ScriptError> {
        if let ActionConnection::Idle(path) = &self.connection {
            let ConnectionForCall::Owned(db) = self.connection.borrow().map_err(|_| tx_failed())?
            else {
                return Err(tx_failed());
            };
            db.execute_batch("BEGIN IMMEDIATE")
                .map_err(|_| tx_failed())?;
            self.authorize(&db)?;
            self.connection = ActionConnection::Transaction(path, db);
        } else {
            let db = self.connection.borrow().map_err(|_| tx_failed())?;
            if self.level == 0 && !self.enclosed {
                db.execute_batch("BEGIN IMMEDIATE")
                    .map_err(|_| tx_failed())?;
                if let Err(error) = self.authorize(&db) {
                    db.execute_batch("ROLLBACK").map_err(|_| tx_failed())?;
                    return Err(error);
                }
            } else {
                self.authorize(&db)?;
                let name = format!("action_{}", self.level + 1);
                db.execute_batch(&format!("SAVEPOINT {name}"))
                    .map_err(|_| tx_failed())?;
            }
        }
        self.level += 1;
        Ok(())
    }

    fn commit(&mut self) -> Result<(), ScriptError> {
        self.end_transaction(false)
    }

    fn rollback(&mut self) -> Result<(), ScriptError> {
        self.end_transaction(true)
    }

    fn call(&mut self, worker: &mut Worker, op: &str, params: Value) -> Result<Value, ScriptError> {
        let db = self.connection.borrow().map_err(|_| tx_failed())?;
        if matches!(op, "http" | "email") {
            self.authorize(&db)?;
            if !self.verified.asynchronous || !db.is_autocommit() {
                return Err(ScriptError::new(
                    "ScriptUnsupportedError",
                    "Services cannot run in a transaction",
                ));
            }
            if op == "http" {
                drop(db);
                return super::http_service::request(params, worker.remaining_time());
            }
            let input = serde_json::from_value(params).map_err(|_| smtp_failed())?;
            let account_id = self.action.caller.account_id;
            // The caller's right and the send reservation are read and written
            // in one transaction. The refusal audit is kept either way.
            let prepared = if db.is_autocommit() {
                db.execute_batch("BEGIN IMMEDIATE")
                    .map_err(|_| tx_failed())?;
                let reserved = self.authorize(&db).map(drop).and_then(|()| {
                    super::mail::prepare_send(
                        &db,
                        &self.action.state_dir,
                        account_id,
                        ActorVia::Script,
                        input,
                    )
                    .map_err(|_| smtp_failed())
                });
                db.execute_batch("COMMIT").map_err(|_| tx_failed())?;
                reserved?
            } else {
                return Err(ScriptError::new(
                    "ScriptUnsupportedError",
                    "Services cannot run in a transaction",
                ));
            };
            drop(db);
            let result =
                tokio::runtime::Handle::current().block_on(prepared.send(worker.remaining_time()));
            let db = self.connection.borrow().map_err(|_| smtp_failed())?;
            super::mail::audit_result(&db, account_id, ActorVia::Script, "smtp.send", &result)
                .map_err(|_| smtp_failed())?;
            return result.map_err(|_| smtp_failed());
        }
        if db.is_autocommit() {
            // Keep the grant check and the data call in one database snapshot.
            db.execute_batch("BEGIN IMMEDIATE")
                .map_err(|_| tx_failed())?;
            let result = self.data_call(&db, worker, op, params);
            db.execute_batch(if result.is_ok() { "COMMIT" } else { "ROLLBACK" })
                .map_err(|_| tx_failed())?;
            result
        } else {
            self.data_call(&db, worker, op, params)
        }
    }
}

impl ActionHost<'_> {
    fn data_call(
        &self,
        db: &Connection,
        worker: &mut Worker,
        op: &str,
        params: Value,
    ) -> Result<Value, ScriptError> {
        let owner = self.authorize(db)?;
        let registry = &self.verified.registry;
        let crypto =
            open_crypto(&self.action.state_dir, db).map_err(super::host_api::script_data_error)?;
        let grants = PolicyGrants { registry };
        let policy = DataPolicy {
            environment: self.action.environment,
            owner,
            account_id: self.action.caller.account_id,
            email: &self.action.caller.email,
            via: ActorVia::Script,
            grants: &grants,
        };
        // Grants are read on every host call, so a revocation applies to the next call.
        let scope = SecretScope::load(
            db,
            registry,
            self.action.caller.account_id,
            &self.action.name,
            &self.disclosed,
        )
        .map_err(|_| super::host_api::script_data_error(DataError::Internal))?;
        DataHost::new(db, registry, &policy, &crypto)
            .with_secrets(&scope)
            .call(worker, op, params)
    }
}

impl Drop for ActionHost<'_> {
    fn drop(&mut self) {
        if self.level != 0
            && let ActionConnection::Borrowed(db) = self.connection
        {
            let _ = db.execute_batch("ROLLBACK");
        }
    }
}

fn smtp_failed() -> ScriptError {
    ScriptError::new("IntegrationError", "SMTP operation failed")
}

fn tx_failed() -> ScriptError {
    ScriptError::new("DataError", "The server could not complete the transaction")
}

fn revision(db: &Connection) -> rusqlite::Result<i64> {
    db.query_row("SELECT revision FROM FW_Revision WHERE id = 1", [], |row| {
        row.get(0)
    })
}

fn action_error(error: ScriptError, owner: bool, budget: worker::Budget) -> ApiError {
    use axum::http::StatusCode;
    match error.name.as_str() {
        "WorkerBusy" => ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "busy",
            "Script workers are busy",
        ),
        "Timeout" if error.token.is_none() => {
            let limit = match error.message.as_str() {
                "CPU time limit exceeded" => {
                    format!("{}-second CPU time", Limits::default().cpu_ms / 1_000)
                }
                "elapsed time limit exceeded" => {
                    format!("{}-second elapsed time", budget.wall_ms() / 1_000)
                }
                "host call limit exceeded" => format!("{} host call", Limits::default().host_calls),
                _ => return ApiError::internal(),
            };
            let rollback = if budget == worker::Budget::Transaction {
                " Nothing was saved for this transaction."
            } else {
                ""
            };
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "script_timeout",
                format!("The function exceeded its {limit} limit.{rollback}"),
            )
        }
        "SecurityError" if owner && error.message != "Access denied" => {
            ApiError::new(StatusCode::FORBIDDEN, "forbidden", error.message)
        }
        "SecurityError" if owner => ApiError::forbidden(),
        "SecurityError" => ApiError::not_found(),
        "ValidationError" | "DataEventCancelled" => {
            ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "invalid", error.message)
        }
        _ => ApiError::internal(),
    }
}

fn validate_images(args: &mut Value, config: &Value, files: &dyn FileRefs) -> ApiResult<()> {
    let key = config
        .get("recordIdArgument")
        .and_then(Value::as_str)
        .ok_or_else(ApiError::internal)?;
    let table = config
        .get("table")
        .and_then(Value::as_str)
        .ok_or_else(ApiError::internal)?;
    let id = args
        .get(key)
        .and_then(|value| value.as_i64().or_else(|| value.as_str()?.parse().ok()))
        .filter(|id| (1..=9_007_199_254_740_991).contains(id))
        .ok_or_else(|| {
            ApiError::invalid(
                "invalid_image_input",
                "Record id must be a positive integer",
            )
        })?;
    let mut distinct = HashSet::new();
    let ids = args
        .get("attachmentIds")
        .and_then(Value::as_array)
        .filter(|ids| {
            !ids.is_empty()
                && (ids.len() == 1 || config.get("multiple") == Some(&Value::Bool(true)))
                && ids
                    .iter()
                    .all(|id| id.as_str().is_some_and(|value| distinct.insert(value)))
        })
        .ok_or_else(|| ApiError::invalid("invalid_image_input", "Select the required images"))?;
    if !ids
        .iter()
        .all(|value| files.can_use_image(table, id, value.as_str().unwrap_or_default()))
    {
        return Err(ApiError::not_found());
    }
    args[key] = json!(id);
    Ok(())
}
