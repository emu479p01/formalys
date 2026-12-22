//! Views, charts, reports, view tokens and fonts.
//!
//! A read runs on its own connection in one read transaction, so the caller's
//! rights, the metadata and the rows come from the same moment and a long report
//! does not hold the writer. Audit rows are written through the writer before
//! the answer leaves.
pub mod fonts;
pub mod report;
pub mod token;
pub mod validation;
pub mod values;
pub mod view;

use crate::access::{ActorVia, Environment, PolicyGrants, record_audit};
use crate::auth::Caller;
use crate::data::{DataError, DataPolicy};
use crate::http::error::{ApiError, ApiResult};
use crate::http::state::AppState;
use crate::meta::{LocaleResolver, Registry};
use axum::http::StatusCode;
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use std::sync::Arc;

/// Who is asking.
pub enum Who {
    Session(Caller),
    /// A view token; it acts as its creator, for the view it names.
    Token(token::Presented),
}

#[derive(Debug)]
pub enum OutputError {
    /// Hidden and missing give this same answer.
    NotFound,
    /// The token is unknown, revoked, expired or its creator is disabled.
    BadToken,
    Data(DataError),
}

impl From<DataError> for OutputError {
    fn from(error: DataError) -> Self {
        Self::Data(error)
    }
}

impl From<rusqlite::Error> for OutputError {
    fn from(_: rusqlite::Error) -> Self {
        Self::Data(DataError::Internal)
    }
}

impl From<OutputError> for ApiError {
    fn from(error: OutputError) -> Self {
        let unprocessable =
            |message: String| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "invalid", message);
        match error {
            OutputError::BadToken => ApiError::new(
                StatusCode::UNAUTHORIZED,
                "unauthenticated",
                "Invalid or expired View token",
            ),
            OutputError::NotFound
            | OutputError::Data(DataError::Forbidden | DataError::NotFound) => {
                ApiError::not_found()
            }
            OutputError::Data(DataError::Invalid(message)) => unprocessable(message),
            OutputError::Data(DataError::License(message)) => {
                ApiError::new(StatusCode::FORBIDDEN, "APP_LICENSE_READ_ONLY", message)
            }
            OutputError::Data(DataError::BadRequest(message)) => {
                ApiError::invalid("invalid", message)
            }
            OutputError::Data(DataError::Conflict(message)) => {
                ApiError::conflict("conflict", message)
            }
            OutputError::Data(DataError::Key(message)) => {
                ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "unavailable", message)
            }
            OutputError::Data(DataError::Internal) => ApiError::internal(),
        }
    }
}

/// Audit rows collected during a read.
#[derive(Default)]
pub struct Audit(Vec<(String, String, &'static str)>);

impl Audit {
    pub fn denied(&mut self, operation: &str) {
        self.0
            .push((String::new(), operation.to_string(), "denied"));
    }

    pub fn success(&mut self, app: &str, operation: String) {
        self.0.push((app.to_string(), operation, "success"));
    }
}

pub struct ReadCtx<'a> {
    pub db: &'a Connection,
    pub registry: Arc<Registry>,
    pub state: &'a AppState,
    pub account_id: i64,
    pub email: String,
    pub owner: bool,
    pub via: ActorVia,
    pub locale: String,
}

impl ReadCtx<'_> {
    /// Runs `work` with the caller's data policy.
    pub fn with_policy<T>(&self, work: impl FnOnce(&DataPolicy<'_>) -> T) -> T {
        let grants = PolicyGrants {
            registry: self.registry.as_ref(),
        };
        let environment: Environment = self.state.instance.environment;
        work(&DataPolicy {
            environment,
            owner: self.owner,
            account_id: self.account_id,
            email: &self.email,
            via: self.via,
            grants: &grants,
        })
    }

    /// The effective privileges of the caller, read in this transaction.
    pub fn privileges(&self) -> crate::access::eval::Effective {
        let roles = crate::access::roles_of(self.db, self.account_id).unwrap_or_default();
        crate::access::eval::effective(&self.registry, &roles)
    }

    pub fn can_open(&self, app: Option<&str>) -> bool {
        self.owner
            || app.is_some_and(|app| {
                crate::access::app_grant(self.db, self.account_id, app, false).open
            })
    }

    /// The translated resource in the caller's language, if there is one.
    pub fn translate(&self, key: &str, app: Option<&str>) -> Option<String> {
        LocaleResolver::new(&self.registry).resolve(key, app, &self.locale)
    }
}

pub(super) fn open_reader(state: &AppState) -> Result<Connection, DataError> {
    let db = Connection::open_with_flags(
        state.instance.state_dir.join("web.db"),
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(|_| DataError::Internal)?;
    db.busy_timeout(std::time::Duration::from_millis(5000))
        .map_err(|_| DataError::Internal)?;
    db.execute_batch("PRAGMA query_only=ON; PRAGMA trusted_schema=OFF;")
        .map_err(|_| DataError::Internal)?;
    Ok(db)
}

fn identify<'a>(
    db: &'a Connection,
    state: &'a AppState,
    who: &Who,
) -> Result<ReadCtx<'a>, OutputError> {
    let registry = crate::data::live_registry(&state.instance.state_dir, db)
        .map_err(|_| DataError::Internal)?;
    let (account_id, claimed_owner, via) = match who {
        Who::Session(caller) => (caller.account_id, caller.is_owner, ActorVia::Session),
        Who::Token(presented) => {
            let live = token::find(db, presented)?.ok_or(OutputError::BadToken)?;
            (live.account_id, true, ActorVia::Token)
        }
    };
    let account: Option<(String, String)> = db
        .query_row(
            "SELECT email, locale FROM FW_Account WHERE id=?1 AND enabled=1",
            [account_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let gone = match who {
        Who::Session(_) => OutputError::NotFound,
        Who::Token(_) => OutputError::BadToken,
    };
    let (email, locale) = account.ok_or(gone)?;
    let owner = claimed_owner
        && crate::auth::store::is_owner(db, account_id).map_err(|_| DataError::Internal)?;
    Ok(ReadCtx {
        db,
        registry,
        state,
        account_id,
        email,
        owner,
        via,
        locale,
    })
}

/// Runs `work` inside one read transaction, then writes its audit rows.
pub async fn read<T: Send + 'static>(
    state: AppState,
    who: Who,
    work: impl FnOnce(&ReadCtx<'_>, &mut Audit) -> Result<T, OutputError> + Send + 'static,
) -> ApiResult<T> {
    let reader_state = state.clone();
    let (result, audit, actor, used) = tokio::task::spawn_blocking(move || {
        let mut audit = Audit::default();
        let mut actor = (None, ActorVia::Session);
        let mut used = None;
        let result = (|| {
            let db = open_reader(&reader_state)?;
            db.execute_batch("BEGIN DEFERRED")?;
            let result = identify(&db, &reader_state, &who).and_then(|ctx| {
                actor = (Some(ctx.account_id), ctx.via);
                if let Who::Token(presented) = &who {
                    let live = token::find(&db, presented)?.ok_or(OutputError::BadToken)?;
                    if !live.in_scope {
                        audit.denied("view-token.scope");
                        return Err(OutputError::NotFound);
                    }
                    used = Some(live.id);
                }
                work(&ctx, &mut audit)
            });
            if matches!(result, Err(OutputError::BadToken)) {
                actor.1 = ActorVia::Token;
                audit.denied("view-token");
            }
            // Nothing was written; ending the transaction releases the read lock.
            db.execute_batch("ROLLBACK")?;
            result
        })();
        (result, audit, actor, used)
    })
    .await
    .map_err(|_| ApiError::internal())?;
    write_audit(&state, audit, actor).await?;
    if let Some(id) = used {
        state
            .db(move |db| {
                db.execute(
                    "UPDATE FW_ViewToken SET lastUsedAt=unixepoch() WHERE id=?1",
                    [id],
                )?;
                Ok(())
            })
            .await?;
    }
    result.map_err(ApiError::from)
}

async fn write_audit(
    state: &AppState,
    audit: Audit,
    actor: (Option<i64>, ActorVia),
) -> ApiResult<()> {
    if audit.0.is_empty() {
        return Ok(());
    }
    state
        .db(move |db| {
            let tx = db.transaction()?;
            for (app, operation, outcome) in &audit.0 {
                record_audit(&tx, actor.0, actor.1, app, operation, outcome)?;
            }
            tx.commit()?;
            Ok(())
        })
        .await
}
