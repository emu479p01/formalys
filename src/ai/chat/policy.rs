//! The rights of one chat run, and of each request that names a conversation. Read from the
//! database again before every model and tool call, and again after every wait.
use super::{runs, store};
use crate::{
    access::{self, Environment, PolicyGrants},
    ai::{
        bearer::{Bearer, Source},
        data::{
            policy::{Access, data_policy},
            store::{self as data_store, Mode},
        },
        proposals,
    },
    auth::{SessionBinding, crypto::now, store as auth_store},
    http::{
        error::{ApiError, ApiResult},
        routes::ai as tools,
        state::AppState,
    },
};
use rusqlite::Connection;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

/// Who a run acts for, and the session it was started from.
#[derive(Clone)]
pub(crate) struct Scope {
    pub account: i64,
    pub conversation: i64,
    pub connection: i64,
    pub app: String,
    pub mode: Mode,
    pub binding: SessionBinding,
    /// The provider and address the run was admitted with.
    pub destination: (String, String),
    /// The fingerprint of the assistant's view of the app at admission; none in Designer chat.
    pub view: Option<String>,
}

/// The rights to read or change one conversation, read now. Every chat request that names a
/// conversation or a run uses this, before and after any wait. The app is checked before the
/// connection, so a person who lost the app learns nothing about the connection.
pub(crate) fn authorize(
    state: &AppState,
    db: &Connection,
    account: i64,
    binding: &SessionBinding,
    conversation: i64,
) -> ApiResult<store::ConversationRow> {
    authorized(state, db, account, binding, conversation, true)
}

/// As `authorize`, for deleting: a connection that is off or gone does not keep a person from
/// removing their own assistant conversation.
pub(crate) fn authorize_delete(
    state: &AppState,
    db: &Connection,
    account: i64,
    binding: &SessionBinding,
    conversation: i64,
) -> ApiResult<store::ConversationRow> {
    authorized(state, db, account, binding, conversation, false)
}

fn authorized(
    state: &AppState,
    db: &Connection,
    account: i64,
    binding: &SessionBinding,
    conversation: i64,
    reads: bool,
) -> ApiResult<store::ConversationRow> {
    if !binding.active(db, account) || !access::account_enabled(db, account) {
        return Err(ApiError::unauthenticated());
    }
    let owner = auth_store::is_owner(db, account)?;
    let row = store::conversation(db, conversation)?
        .filter(|row| row.account_id == account)
        .ok_or_else(ApiError::not_found)?;
    match row.mode {
        Mode::Design => {
            proposals::enabled(state).map_err(|_| ApiError::forbidden())?;
            if !tools::app_exists(state, db, &row.app)
                || !access::app_grant(db, account, &row.app, owner).customize
            {
                return Err(ApiError::not_found());
            }
        }
        Mode::Assistant => {
            if !assistant_open(state, db, account, owner, &row.app)?
                || (reads && !connection_open(db, row.connection_id, account, owner)?)
            {
                return Err(ApiError::not_found());
            }
        }
    }
    Ok(row)
}

/// Whether the person may use the assistant in this app now: Open, and the app's switch on.
pub(crate) fn assistant_open(
    state: &AppState,
    db: &Connection,
    account: i64,
    owner: bool,
    app: &str,
) -> ApiResult<bool> {
    let registry = crate::data::live_registry(&state.instance.state_dir, db)
        .map_err(|_| ApiError::internal())?;
    match Access::load(db, &registry, account, owner, app) {
        Ok(_) => Ok(true),
        Err(error) if error.status.is_server_error() => Err(error),
        Err(_) => Ok(false),
    }
}

/// A fingerprint of what the person's assistant can use in the app now: tables, operations,
/// open fields and row scope. None when the app is closed to them.
pub(crate) fn view(
    state: &AppState,
    db: &Connection,
    account: i64,
    owner: bool,
    app: &str,
) -> ApiResult<Option<String>> {
    let registry = crate::data::live_registry(&state.instance.state_dir, db)
        .map_err(|_| ApiError::internal())?;
    let access = match Access::load(db, &registry, account, owner, app) {
        Ok(access) => access,
        Err(error) if error.status.is_server_error() => return Err(error),
        Err(_) => return Ok(None),
    };
    let email: String = db.query_row(
        "SELECT email FROM FW_Account WHERE id=?1",
        [account],
        |row| row.get(0),
    )?;
    let grants = PolicyGrants {
        registry: &registry,
    };
    // Row scope reads neither environment nor address.
    let policy = data_policy(Environment::Dev, account, &email, owner, &grants);
    let tables: Vec<_> = access
        .tables
        .iter()
        .map(|(name, table)| {
            let mut fields = table.fields.clone();
            fields.sort();
            (
                name,
                table.create,
                table.edit,
                fields,
                policy.row_scope(db, name),
            )
        })
        .collect();
    // The same names and grants can mean other data after a metadata change.
    let text = serde_json::to_string(&(data_store::generation(db)?, tables))
        .map_err(|_| ApiError::internal())?;
    Ok(Some(
        Sha256::digest(text.as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
    ))
}

/// Whether the person may still run on this connection. An assistant conversation whose
/// connection is off or gone is hidden.
pub(crate) fn connection_open(
    db: &Connection,
    connection: Option<i64>,
    account: i64,
    owner: bool,
) -> ApiResult<bool> {
    let Some(id) = connection else {
        return Ok(false);
    };
    let primary = owner && auth_store::is_primary_owner(db, account)?;
    Ok(store::connection(db, id)?.is_some_and(|row| {
        row.enabled
            && (primary || !row.is_cli())
            && (row.is_organization() || row.account_id == Some(account))
    }))
}

/// The reason the run must end now, if any right is gone.
pub(crate) fn lost(
    state: &AppState,
    db: &Connection,
    scope: &Scope,
) -> ApiResult<Option<&'static str>> {
    if !scope.binding.active(db, scope.account) {
        return Ok(Some("signed_out"));
    }
    if !access::account_enabled(db, scope.account) {
        return Ok(Some("access_lost"));
    }
    let owner = auth_store::is_owner(db, scope.account)?;
    let Some(conversation) = store::conversation(db, scope.conversation)? else {
        return Ok(Some("access_lost"));
    };
    if conversation.account_id != scope.account
        || conversation.app != scope.app
        || conversation.mode != scope.mode
    {
        return Ok(Some("access_lost"));
    }
    match scope.mode {
        Mode::Design => {
            if !(proposals::enabled(state).is_ok()
                && tools::app_exists(state, db, &scope.app)
                && access::app_grant(db, scope.account, &scope.app, owner).customize)
            {
                return Ok(Some("access_lost"));
            }
        }
        Mode::Assistant => match view(state, db, scope.account, owner, &scope.app)? {
            None => return Ok(Some("access_lost")),
            view if view != scope.view => return Ok(Some("access_changed")),
            Some(_) => {}
        },
    }
    let Some(connection) = store::connection(db, scope.connection)? else {
        return Ok(Some("connection_disabled"));
    };
    if !connection.enabled {
        return Ok(Some("connection_disabled"));
    }
    // The server's command-line tool uses one person's plan: the primary owner's.
    if connection.is_cli() && !auth_store::is_primary_owner(db, scope.account)? {
        return Ok(Some("access_lost"));
    }
    if !connection.is_organization() && connection.account_id != Some(scope.account) {
        return Ok(Some("access_lost"));
    }
    Ok(None)
}

/// The data notice of the conversation's mode.
pub(crate) fn consented(
    db: &Connection,
    mode: Mode,
    account: i64,
    connection: i64,
) -> ApiResult<bool> {
    Ok(match mode {
        Mode::Design => store::consented(db, account, connection)?,
        Mode::Assistant => data_store::consented(db, account, connection)?,
    })
}

/// A bearer built from live rights, or the reason it cannot be built.
pub(crate) fn bearer(
    state: &AppState,
    db: &Connection,
    scope: &Scope,
) -> ApiResult<Result<Bearer, &'static str>> {
    if let Some(reason) = lost(state, db, scope)? {
        return Ok(Err(reason));
    }
    Ok(Ok(Bearer {
        source: Source::Chat(scope.conversation),
        account_id: scope.account,
        apps: BTreeSet::from([scope.app.clone()]),
        scopes: ["inspect", "validate", "propose"]
            .into_iter()
            .map(String::from)
            .collect(),
        owner: auth_store::is_owner(db, scope.account)?,
    }))
}

/// True when the connection's provider or address differs from the run's admitted one, or the
/// person's consent is gone, or the connection is gone. Checked with every admission and call.
pub(crate) fn changed(db: &Connection, scope: &Scope) -> ApiResult<bool> {
    let Some(connection) = store::connection(db, scope.connection)? else {
        return Ok(true);
    };
    if connection.destination() != scope.destination {
        return Ok(true);
    }
    Ok(!consented(db, scope.mode, scope.account, scope.connection)?)
}

/// The tokens the person and the connection can still spend today, the smaller of the two, or
/// the reason no tokens are left. Live runs count, used or held, until their totals are written; the hold of the run
/// `own` does not count against it.
pub(crate) fn room(
    state: &AppState,
    db: &Connection,
    account: i64,
    connection_id: i64,
    own: Option<i64>,
) -> ApiResult<Result<i64, &'static str>> {
    let Some(connection) = store::connection(db, connection_id)? else {
        return Ok(Err("connection_disabled"));
    };
    let day = store::day(now());
    let (_, input, output) = store::usage_person(db, &day, account, connection_id)?;
    let live = runs::store_for(&state.instance.state_dir).pending_on(connection_id, own);
    let person_live: i64 = live
        .iter()
        .filter(|(owner, _)| *owner == account)
        .map(|(_, tokens)| *tokens)
        .sum();
    let total_live: i64 = live.iter().map(|(_, tokens)| *tokens).sum();
    let person_used = input.saturating_add(output).saturating_add(person_live);
    let total_used = store::usage_total(db, &day, connection_id)?.saturating_add(total_live);
    let person_left = connection.daily_tokens_person.saturating_sub(person_used);
    let total_left = connection.daily_tokens_total.saturating_sub(total_used);
    Ok(Ok(person_left.min(total_left).max(0)))
}

/// `limit_tokens` when the person or the connection cannot fund `next` more tokens today.
pub(crate) fn budget(
    state: &AppState,
    db: &Connection,
    account: i64,
    connection_id: i64,
    next: i64,
    own: Option<i64>,
) -> ApiResult<Option<&'static str>> {
    match room(state, db, account, connection_id, own)? {
        Err(reason) => Ok(Some(reason)),
        Ok(left) if left <= next => Ok(Some("limit_tokens")),
        Ok(_) => Ok(None),
    }
}
