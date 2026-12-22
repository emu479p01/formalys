//! Documented hook points for P6 scripts and P7 file references.
use rusqlite::Connection;
use serde_json::{Map, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataEvent {
    OnValidating,
    OnInserting,
    OnInserted,
    OnUpdating,
    OnUpdated,
    OnDeleting,
    OnDeleted,
}

impl DataEvent {
    pub(crate) fn script_name(self) -> &'static str {
        match self {
            Self::OnValidating => "onValidating",
            Self::OnInserting => "onInserting",
            Self::OnInserted => "onInserted",
            Self::OnUpdating => "onUpdating",
            Self::OnUpdated => "onUpdated",
            Self::OnDeleting => "onDeleting",
            Self::OnDeleted => "onDeleted",
        }
    }

    pub fn cancellable(self) -> bool {
        matches!(
            self,
            Self::OnValidating | Self::OnInserting | Self::OnUpdating | Self::OnDeleting
        )
    }
}

#[derive(Debug, Clone)]
pub struct Cancel(pub String);

/// Three table hooks Emu exposes to scripts.
pub trait TableHooks: Send + Sync {
    fn init_value(&self, _table: &str, _record: &mut Map<String, Value>) {}
    fn validate_write(&self, _table: &str, _record: &Map<String, Value>) -> Result<(), String> {
        Ok(())
    }
    fn validate_delete(&self, _table: &str, _record: &Map<String, Value>) -> Result<(), String> {
        Ok(())
    }
}

pub struct NoHooks;
impl TableHooks for NoHooks {}

/// Seven data events, before/after, pre-events cancellable.
pub trait EventBus: Send + Sync {
    fn emit(
        &self,
        _table: &str,
        _event: DataEvent,
        _record: &mut Map<String, Value>,
    ) -> Result<(), Cancel> {
        Ok(())
    }
}

pub struct NoEvents;
impl EventBus for NoEvents {}

#[derive(Debug, Clone)]
pub struct FileRef {
    pub id: String,
    pub name: String,
}

/// P7 file-reference interface. The engine asks it for the attachments of a
/// record before the record is deleted, inside the same transaction.
pub trait FileRefs: Send + Sync {
    /// An actor-bound implementation must verify the record, ownership and image
    /// content before accepting it. Until P7 supplies that implementation, deny.
    fn can_use_image(&self, _table: &str, _record_id: i64, _file_id: &str) -> bool {
        false
    }

    fn files_for(&self, _db: &Connection, _table: &str, _record_id: i64) -> Vec<FileRef> {
        Vec::new()
    }
}

pub struct NoFiles;
impl FileRefs for NoFiles {}
