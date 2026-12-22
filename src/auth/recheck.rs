//! A request's rights are read when it arrives, and again inside the
//! transaction that writes. Password hashing and provider calls take seconds,
//! and another process can change the database at any time.
use super::store::{self, AuthConfig};
use crate::http::error::{ApiError, ApiResult};
use rusqlite::{Connection, Transaction, TransactionBehavior};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
};

/// What must still be true of the caller when the write happens.
#[derive(Debug, Clone, Copy, Default)]
pub struct Need<'a> {
    pub account_id: i64,
    /// The request was accepted because the caller is the owner.
    pub owner: bool,
    /// The session token, for a route that waited since it was checked.
    pub session: Option<&'a str>,
}

/// Open an IMMEDIATE transaction and read the caller again inside it.
/// `point` names the write for the test seam.
pub fn write_tx<'c>(
    state_dir: &Path,
    point: &str,
    db: &'c mut Connection,
    need: Need<'_>,
) -> ApiResult<Transaction<'c>> {
    seam::run(state_dir, point, db);
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if !crate::access::account_enabled(&tx, need.account_id) {
        return Err(ApiError::unauthenticated());
    }
    if need.owner && !store::is_owner(&tx, need.account_id)? {
        return Err(ApiError::forbidden());
    }
    if let Some(token) = need.session
        && store::lookup_session(&tx, token)?.map(|session| session.account.id)
            != Some(need.account_id)
    {
        return Err(ApiError::unauthenticated());
    }
    Ok(tx)
}

/// Whether the provider is still on, with the settings the request started with.
pub fn provider_unchanged(tx: &Connection, started: &AuthConfig, provider: &str) -> ApiResult<()> {
    let now = store::load_config(tx)?.ok_or_else(ApiError::internal)?;
    let same = match provider {
        "access" => {
            now.access_enabled
                && now.access_issuer == started.access_issuer
                && now.access_aud == started.access_aud
        }
        _ => {
            now.oidc_enabled
                && now.oidc_issuer == started.oidc_issuer
                && now.oidc_client_id == started.oidc_client_id
                && now.oidc_secret_digest == started.oidc_secret_digest
        }
    };
    super::require_sso(same)
}

/// Test seam: change the database between a request's checks and its write.
/// Nothing in the server sets a hook.
pub mod seam {
    use super::*;

    type Hook = Arc<dyn Fn(&str, &Connection) + Send + Sync>;
    static HOOKS: LazyLock<Mutex<HashMap<PathBuf, Hook>>> = LazyLock::new(Default::default);

    pub fn set(state_dir: &Path, hook: impl Fn(&str, &Connection) + Send + Sync + 'static) {
        HOOKS
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(state_dir.to_path_buf(), Arc::new(hook));
    }

    pub fn run(state_dir: &Path, point: &str, db: &Connection) {
        let hook = HOOKS
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get(state_dir)
            .cloned();
        if let Some(hook) = hook {
            hook(point, db);
        }
    }
}
