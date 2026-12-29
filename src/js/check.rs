//! The script check of a change takes seconds, so it runs without the database
//! lock. A request that needs a check stops with nothing written, the check runs,
//! and the whole request runs again: it reads the person's rights and the
//! workspace once more, and only then stores or applies anything.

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
}

impl ScriptChecks {
    /// The outcome for these artifacts, or `None` while their check has not run.
    pub(crate) fn publication(&mut self, artifacts: &[Value]) -> Option<Outcome> {
        if !has_code(artifacts) {
            return Some(Ok(()));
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
