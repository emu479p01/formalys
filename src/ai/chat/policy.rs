//! The rights of one chat run. Read from the database again before every model and tool call.
use super::store;
use crate::{
    access,
    ai::{
        bearer::{Bearer, Source},
        proposals,
    },
    auth::{SessionBinding, crypto::now, store as auth_store},
    http::{error::ApiResult, routes::ai as tools, state::AppState},
};
use rusqlite::Connection;
use std::collections::BTreeSet;

/// Who a run acts for, and the session it was started from.
#[derive(Clone)]
pub(crate) struct Scope {
    pub account: i64,
    pub conversation: i64,
    pub connection: i64,
    pub app: String,
    pub binding: SessionBinding,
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
    if !access::account_enabled(db, scope.account) || proposals::enabled(state).is_err() {
        return Ok(Some("access_lost"));
    }
    let owner = auth_store::is_owner(db, scope.account)?;
    let Some(conversation) = store::conversation(db, scope.conversation)? else {
        return Ok(Some("access_lost"));
    };
    if conversation.account_id != scope.account || conversation.app != scope.app {
        return Ok(Some("access_lost"));
    }
    if !tools::app_exists(state, db, &scope.app)
        || !access::app_grant(db, scope.account, &scope.app, owner).customize
    {
        return Ok(Some("access_lost"));
    }
    let Some(connection) = store::connection(db, scope.connection)? else {
        return Ok(Some("connection_disabled"));
    };
    if !connection.enabled {
        return Ok(Some("connection_disabled"));
    }
    if connection.is_cli() && !owner {
        return Ok(Some("access_lost"));
    }
    if !connection.is_organization() && connection.account_id != Some(scope.account) {
        return Ok(Some("access_lost"));
    }
    Ok(None)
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

/// `limit_tokens` when this person or the connection is over its daily tokens.
pub(crate) fn budget(
    db: &Connection,
    scope: &Scope,
    run_tokens: (i64, i64),
) -> ApiResult<Option<&'static str>> {
    let Some(connection) = store::connection(db, scope.connection)? else {
        return Ok(Some("connection_disabled"));
    };
    let day = store::day(now());
    let run = run_tokens.0.saturating_add(run_tokens.1);
    let (_, input, output) = store::usage_person(db, &day, scope.account, scope.connection)?;
    if input.saturating_add(output).saturating_add(run) >= connection.daily_tokens_person {
        return Ok(Some("limit_tokens"));
    }
    if store::usage_total(db, &day, scope.connection)?.saturating_add(run)
        >= connection.daily_tokens_total
    {
        return Ok(Some("limit_tokens"));
    }
    Ok(None)
}
