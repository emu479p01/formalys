//! Data engine: physical tables, records, encryption, drafts and lookups.
//!
//! Every public data function takes a [`DataPolicy`]. P5 replaces [`Grants`].
//! P6 fills [`TableHooks`] and [`EventBus`]. P7 fills [`FileRefs`].
pub mod crypto;
pub mod drafts;
pub mod grants;
pub mod hooks;
pub mod query;
pub mod record;
pub mod sync;
pub mod tx;

use crate::meta::store_for;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

pub use crypto::{ENCRYPTED_FIELD_MASK, FieldEncryption};
pub use grants::{DataOp, DataPolicy, Grants, OwnerOnlyGrants};
pub use hooks::{Cancel, DataEvent, EventBus, FileRef, FileRefs, NoFiles, TableHooks};
pub use query::{ListQuery, LookupHit, clamp_limit, parse_list_query};
pub use record::{DataError, Engine, LINES_KEY, Record, open_crypto};

/// Read the live registry snapshot and refresh it when the database revision changes.
pub fn live_registry(
    state_dir: &Path,
    db: &rusqlite::Connection,
) -> Result<std::sync::Arc<crate::meta::Registry>, String> {
    ensure_installed(state_dir);
    let store = store_for(state_dir);
    let db_revision: i64 = db
        .query_row("SELECT revision FROM FW_Revision WHERE id=1", [], |row| {
            row.get(0)
        })
        .map_err(|_| "The metadata revision could not be loaded".to_string())?;
    let seen = SEEN_REVISION.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = seen.lock().unwrap_or_else(|err| err.into_inner());
    let snapshot = store.snapshot();
    let stale = guard.get(state_dir).copied() != Some(db_revision);
    if snapshot.revision().is_empty() || stale {
        let rebuilt = store
            .rebuild(db)
            .map_err(|_| "The metadata registry could not be loaded".to_string())?;
        guard.insert(state_dir.to_path_buf(), db_revision);
        Ok(rebuilt)
    } else {
        Ok(snapshot)
    }
}
pub use tx::{in_transaction, nested};

static INSTALLED: OnceLock<Mutex<HashMap<usize, Arc<crate::meta::MetaStore>>>> = OnceLock::new();
static SEEN_REVISION: OnceLock<Mutex<HashMap<std::path::PathBuf, i64>>> = OnceLock::new();

/// Register the table-sync hook on this instance's metadata store.
pub fn ensure_installed(state_dir: &Path) {
    let store = store_for(state_dir);
    let key = Arc::as_ptr(&store) as usize;
    let installed = INSTALLED.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = installed.lock().unwrap_or_else(|err| err.into_inner());
    if guard
        .get(&key)
        .is_some_and(|held| Arc::ptr_eq(held, &store))
    {
        return;
    }
    store.register_hook(std::sync::Arc::new(sync::TableSyncHook {
        state_dir: state_dir.to_path_buf(),
    }));
    guard.insert(key, store);
}
