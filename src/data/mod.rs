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
use std::collections::HashSet;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

pub use crypto::{ENCRYPTED_FIELD_MASK, FieldEncryption};
pub use grants::{DataOp, DataPolicy, Grants, OwnerOnlyGrants};
pub use hooks::{Cancel, DataEvent, EventBus, FileRef, FileRefs, NoFiles, TableHooks};
pub use query::{ListQuery, LookupHit, clamp_limit, parse_list_query};
pub use record::{DataError, Engine, Record, open_crypto};
pub use tx::{in_transaction, nested};

static INSTALLED: OnceLock<Mutex<HashSet<std::path::PathBuf>>> = OnceLock::new();

/// Register the table-sync hook for this instance once per process.
pub fn ensure_installed(state_dir: &Path) {
    let installed = INSTALLED.get_or_init(|| Mutex::new(HashSet::new()));
    let mut guard = installed.lock().unwrap_or_else(|err| err.into_inner());
    if guard.insert(state_dir.to_path_buf()) {
        store_for(state_dir).register_hook(std::sync::Arc::new(sync::TableSyncHook {
            state_dir: state_dir.to_path_buf(),
        }));
    }
}
