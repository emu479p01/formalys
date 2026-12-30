//! The script check of a change takes seconds, so it runs without the database
//! lock. A request that needs a check stops with nothing written, the check runs,
//! and the whole request runs again: it reads the person's rights and the
//! workspace once more, and only then stores or applies anything.
//!
//! The Designer's preview and confirmation, a package import and an app removal
//! do all of their long work off the lock, check included, and then take it once
//! to read the rights and the workspace revision again before they write.

use super::worker::{PublicationError, has_code, validate_publication};
use crate::http::error::{ApiError, ApiResult};
use crate::http::state::AppState;
use crate::meta;
use axum::http::StatusCode;
use rusqlite::Connection;
use serde_json::Value;
use std::collections::HashMap;

/// Passes of one request: a check of the workspace, one of a limited reader's
/// part of it, and the pass that uses both.
const PASSES: usize = 3;

type Outcome = Result<(), PublicationError>;

/// The script checks of one request.
#[derive(Default)]
pub(crate) struct ScriptChecks {
    done: HashMap<String, Outcome>,
    waiting: Option<(String, Vec<Value>)>,
    /// The stored workspace the first check was asked for.
    workspace: Option<String>,
    passes: usize,
    /// Set when the request runs without the database lock: a check then runs
    /// where it is asked for, and nothing is done twice.
    inline: Option<std::path::PathBuf>,
}

impl ScriptChecks {
    /// For work that already runs off the database lock, on its own connection.
    pub(crate) fn unlocked(state_dir: &std::path::Path) -> Self {
        Self {
            inline: Some(state_dir.to_path_buf()),
            ..Self::default()
        }
    }

    /// The outcome for these artifacts, or `None` while their check has not run.
    pub(crate) fn publication(&mut self, artifacts: &[Value]) -> Option<Outcome> {
        if !has_code(artifacts) {
            return Some(Ok(()));
        }
        if let Some(_dir) = &self.inline {
            #[cfg(feature = "js-test-seam")]
            super::test_seam::during_check(_dir);
            #[cfg(feature = "js-test-seam")]
            if super::test_seam::has_no_worker(_dir) {
                return Some(Err(PublicationError::Unavailable));
            }
            return Some(validate_publication(&meta::preview_registry(artifacts).0));
        }
        let key = meta::metadata_revision(artifacts);
        if let Some(outcome) = self.done.get(&key) {
            return Some(outcome.clone());
        }
        self.waiting = Some((key, artifacts.to_vec()));
        None
    }

    /// False if the workspace is not the one that was checked.
    pub(crate) fn same_workspace(&mut self, revision: &str) -> bool {
        self.workspace.get_or_insert_with(|| revision.to_owned()) == revision
    }

    /// True on the first run of a request; audit reads only then.
    pub(crate) fn first_pass(&self) -> bool {
        self.passes == 0
    }

    pub(crate) fn waiting(&self) -> bool {
        self.waiting.is_some()
    }

    fn run(mut self) -> Self {
        if let Some((key, artifacts)) = self.waiting.take() {
            let outcome = validate_publication(&meta::preview_registry(&artifacts).0);
            self.done.insert(key, outcome);
        }
        self.passes += 1;
        self
    }
}

/// Stops the current pass. It never reaches a client.
pub(crate) fn pending() -> ApiError {
    ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "script_check_pending",
        "The scripts could not be checked right now. Nothing was changed; try again.",
    )
}

/// [`AppState::db`] for work that checks script code. `work` may run several
/// times; a run that waits for a check must leave nothing written.
pub(crate) async fn checked<T, F>(state: &AppState, mut work: F) -> ApiResult<T>
where
    T: Send + 'static,
    F: FnMut(&mut Connection, &mut ScriptChecks) -> ApiResult<T> + Send + 'static,
{
    let mut checks = ScriptChecks::default();
    for _ in 0..PASSES {
        let (returned, mut used, result) = state
            .db(move |db| {
                let result = work(db, &mut checks);
                Ok((work, checks, result))
            })
            .await?;
        if !used.waiting() {
            return result;
        }
        work = returned;
        #[cfg(feature = "js-test-seam")]
        let state_dir = state.instance.state_dir.clone();
        checks = tokio::task::spawn_blocking(move || {
            #[cfg(feature = "js-test-seam")]
            super::test_seam::during_check(&state_dir);
            used = used.run();
            used
        })
        .await
        .map_err(|_| ApiError::internal())?;
    }
    Err(pending())
}
