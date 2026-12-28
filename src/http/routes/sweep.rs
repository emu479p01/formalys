//! The background work that frees the disk space of files nothing uses any more.
//! It runs in small batches, each under the writer and the backup gate.
use super::backups;
use crate::data::{files, sweep};
use crate::http::{error::ApiError, state::AppState};
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

const FIRST: Duration = Duration::from_secs(60);
const EVERY: Duration = Duration::from_secs(24 * 60 * 60);
/// After a pass that could not finish, for example during a backup.
const AGAIN: Duration = Duration::from_secs(10 * 60);
const BATCH: usize = 100;
/// Lets waiting requests take the writer between two batches.
const PAUSE: Duration = Duration::from_millis(50);

/// Runs one pass shortly after start and then once a day.
pub(super) fn start(state: &AppState) {
    let state = state.clone();
    tokio::spawn(async move {
        tokio::time::sleep(FIRST).await;
        loop {
            let done = sweep_files(&state, files::now_secs()).await;
            tokio::time::sleep(if done.is_some() { EVERY } else { AGAIN }).await;
        }
    });
}

/// One pass at the time `now`: files retired long enough ago, then old files that no
/// row names. `None` when it could not finish: a backup, a delete of a set or a
/// restore runs, or the database could not be read.
pub async fn sweep_files(state: &AppState, now: i64) -> Option<sweep::Freed> {
    let mut freed = sweep::Freed::default();
    let done = pass(state, now - files::RETENTION_SECS, &mut freed).await;
    if freed.files > 0 {
        eprintln!(
            "Formalys: freed {} unused file(s), {} bytes",
            freed.files, freed.bytes
        );
    }
    done.map(|()| freed)
}

async fn pass(state: &AppState, cutoff: i64, freed: &mut sweep::Freed) -> Option<()> {
    let root = files::root(&state.instance.state_dir);
    let state_dir = state.instance.state_dir.clone();
    let kept = Arc::new(
        tokio::task::spawn_blocking(move || {
            sweep::kept_for_rollback(&state_dir, env!("CARGO_PKG_VERSION"))
        })
        .await
        .ok()?
        .ok()?,
    );
    loop {
        // A backup job cannot start while the gate is held, and a running one refuses it.
        let gate = backups::hold_idle(state, 0).await.ok()?;
        let (store, keep) = (root.clone(), kept.clone());
        let batch = state
            .db(move |db| {
                files::collect_retired(db, &store, cutoff, BATCH as i64, &keep)
                    .map_err(|_| ApiError::internal())
            })
            .await
            .ok()?;
        drop(gate);
        freed.files += batch.removed;
        freed.bytes += batch.bytes;
        if batch.seen == 0 {
            break;
        }
        tokio::time::sleep(PAUSE).await;
    }
    let older = UNIX_EPOCH + Duration::from_secs(u64::try_from(cutoff).unwrap_or(0));
    let state_dir = state.instance.state_dir.clone();
    // The folders are read without the writer; each batch is checked under it.
    let found = Arc::new(
        tokio::task::spawn_blocking(move || sweep::candidates(&state_dir, older))
            .await
            .ok()?,
    );
    for start in (0..found.len().max(1)).step_by(BATCH) {
        let gate = backups::hold_idle(state, 0).await.ok()?;
        let (found, keep) = (found.clone(), kept.clone());
        let batch = state
            .db(move |db| {
                let end = found.len().min(start + BATCH);
                sweep::remove_unnamed(db, &found[start..end], older, &keep)
                    .map_err(|_| ApiError::internal())
            })
            .await
            .ok()?;
        drop(gate);
        freed.files += batch.files;
        freed.bytes += batch.bytes;
        tokio::time::sleep(PAUSE).await;
    }
    Some(())
}
