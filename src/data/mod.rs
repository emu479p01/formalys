//! Data engine: physical tables, records, encryption, drafts and lookups.
//!
//! Every public data function takes a [`DataPolicy`]. P5 replaces [`Grants`].
//! P6 fills [`TableHooks`] and [`EventBus`]. P7 fills [`FileRefs`].
pub mod appdata;
pub mod archive;
pub mod crypto;
pub mod decimal;
pub mod drafts;
pub mod exchange;
pub mod files;
pub mod gates;
pub mod grants;
pub mod hooks;
pub mod navigation;
pub mod orphans;
pub mod query;
pub mod record;
pub mod removal;
pub mod secrets;
pub mod stats;
pub mod sweep;
pub mod sync;
pub mod tx;
pub mod validation;
pub mod view;

use crate::meta::{MetaStore, Registry, store_for};
use std::path::Path;
use std::sync::{Arc, Mutex, Weak};

pub use crypto::{ENCRYPTED_FIELD_MASK, FieldEncryption};
pub use grants::{DataOp, DataPolicy, Grants, OwnerOnlyGrants};
pub use hooks::{Cancel, DataEvent, EventBus, FileRef, FileRefs, NoFiles, TableHooks};
pub use query::{ListQuery, LookupHit, clamp_limit, parse_list_query};
pub use record::{DataError, Engine, LINES_KEY, Record, open_crypto};

pub use tx::{in_transaction, nested};

struct InstalledStore {
    store: Weak<MetaStore>,
    revision: Option<i64>,
}

static INSTALLED_STORES: Mutex<Vec<InstalledStore>> = Mutex::new(Vec::new());

/// Read the live registry snapshot and refresh it when the database revision changes.
pub fn live_registry(state_dir: &Path, db: &rusqlite::Connection) -> Result<Arc<Registry>, String> {
    let store = store_for(state_dir);
    let db_revision: i64 = db
        .query_row("SELECT revision FROM FW_Revision WHERE id=1", [], |row| {
            row.get(0)
        })
        .map_err(|_| "The metadata revision could not be loaded".to_string())?;
    let mut installs = INSTALLED_STORES
        .lock()
        .unwrap_or_else(|err| err.into_inner());
    let install = install_hook(&mut installs, &store, state_dir);
    let snapshot = store.snapshot();
    if snapshot.revision().is_empty() || install.revision != Some(db_revision) {
        let rebuilt = store
            .rebuild(db)
            .map_err(|_| "The metadata registry could not be loaded".to_string())?;
        install.revision = Some(db_revision);
        Ok(rebuilt)
    } else {
        Ok(snapshot)
    }
}

/// Register the table-sync hook once for the lifetime of the instance's metadata store.
pub fn ensure_installed(state_dir: &Path) {
    let store = store_for(state_dir);
    let mut installs = INSTALLED_STORES
        .lock()
        .unwrap_or_else(|err| err.into_inner());
    install_hook(&mut installs, &store, state_dir);
}

fn install_hook<'a>(
    installs: &'a mut Vec<InstalledStore>,
    store: &Arc<MetaStore>,
    state_dir: &Path,
) -> &'a mut InstalledStore {
    installs.retain(|entry| entry.store.strong_count() != 0);
    let weak = Arc::downgrade(store);
    if let Some(index) = installs.iter().position(|entry| entry.store.ptr_eq(&weak)) {
        return &mut installs[index];
    }
    store.register_hook(Arc::new(sync::TableSyncHook {
        state_dir: state_dir.to_path_buf(),
    }));
    store.register_hook(Arc::new(secrets::PermissionHook));
    let index = installs.len();
    installs.push(InstalledStore {
        store: weak,
        revision: None,
    });
    &mut installs[index]
}
