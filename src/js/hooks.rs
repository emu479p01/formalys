use super::{host_api::DataHost, ready::Ready, worker};
use crate::data::{DataError, DataEvent, DataPolicy, FieldEncryption, Record};
use crate::meta::Registry;
use formalys_js::{Dispatch, ScriptError, Worker};
use rusqlite::Connection;
use serde_json::Value;
use std::cell::RefCell;
use std::hash::{Hash, Hasher};

pub(crate) struct ScriptHooks<'a> {
    db: &'a Connection,
    registry: &'a Registry,
    policy: &'a DataPolicy<'a>,
    crypto: &'a FieldEncryption,
    source: RefCell<WorkerSource<'a>>,
}

enum WorkerSource<'a> {
    Unloaded,
    /// The worker loaded ahead of this write did not load.
    Broken,
    Owned(Option<Box<worker::WorkerLease>>),
    Nested {
        worker: &'a mut Worker,
        target: Option<HookTarget<'a>>,
    },
}

pub(super) struct HookTarget<'a> {
    pub table: &'a str,
    pub id: Option<i64>,
    pub handle: u64,
}

impl<'a> ScriptHooks<'a> {
    pub(crate) fn new(
        db: &'a Connection,
        registry: &'a Registry,
        policy: &'a DataPolicy<'a>,
        crypto: &'a FieldEncryption,
    ) -> Self {
        Self {
            db,
            registry,
            policy,
            crypto,
            source: RefCell::new(WorkerSource::Unloaded),
        }
    }

    /// Takes the worker loaded ahead of this write, if it has this revision's
    /// code. Otherwise the first handler loads one.
    pub(crate) fn give(&mut self, ready: Option<Ready>) {
        if let Some(ready) = ready.filter(|ready| ready.fits(self.registry)) {
            *self.source.get_mut() = match ready.into_worker() {
                Ok(worker) => WorkerSource::Owned(worker.map(Box::new)),
                Err(_) => WorkerSource::Broken,
            };
        }
    }

    /// Remembers a write of this request, from the stored row before it to the
    /// stored row after it.
    pub(crate) fn note_write(&self, table: &str, before: &Record, after: &Record) {
        self.with_worker(|worker| {
            worker.writes.insert(
                (
                    table.into(),
                    number(after, "id"),
                    number(after, "sys_version"),
                ),
                (fingerprint(before), fingerprint(after)),
            );
        });
    }

    /// Whether every change to the row since `version` was written by this
    /// request, so `current` holds nothing from anyone else.
    pub(crate) fn wrote_since(&self, table: &str, version: i64, current: &Record) -> bool {
        let id = number(current, "id");
        let mut next = number(current, "sys_version");
        if version >= next {
            return false;
        }
        self.with_worker(|worker| {
            let mut expected = fingerprint(current);
            while next > version {
                match worker.writes.get(&(table.into(), id, next)) {
                    Some(&(before, after)) if after == expected => expected = before,
                    _ => return false,
                }
                next -= 1;
            }
            true
        })
        .unwrap_or(false)
    }

    fn with_worker<T>(&self, work: impl FnOnce(&mut Worker) -> T) -> Option<T> {
        match &mut *self.source.try_borrow_mut().ok()? {
            WorkerSource::Owned(Some(worker)) => Some(work(worker)),
            WorkerSource::Nested { worker, .. } => Some(work(worker)),
            _ => None,
        }
    }

    pub(super) fn bind(&mut self, worker: &'a mut Worker, target: Option<HookTarget<'a>>) {
        *self.source.get_mut() = WorkerSource::Nested { worker, target };
    }

    pub(crate) fn dispatch(
        &self,
        kind: &str,
        event: Option<DataEvent>,
        table: &str,
        record: &mut Record,
    ) -> Result<(), DataError> {
        let mut source = self
            .source
            .try_borrow_mut()
            .map_err(|_| DataError::Internal)?;
        if matches!(*source, WorkerSource::Unloaded | WorkerSource::Broken) {
            if self.registry.all_scripts().is_empty() {
                *source = WorkerSource::Owned(None);
                return Ok(());
            }
            // No handler would run, so no worker is needed.
            let name = event.map(DataEvent::script_name);
            if let Some(listens) = self.registry.script_cache().listens()
                && !listens.handles(table, name)
            {
                return Ok(());
            }
            if matches!(*source, WorkerSource::Broken) {
                return Err(DataError::Internal);
            }
            *source = WorkerSource::Owned(
                worker::load(self.registry, worker::Budget::Hook)
                    .map_err(|_| DataError::Internal)?
                    .map(Box::new),
            );
        }
        let id = record.get("id").and_then(Value::as_i64);
        let (worker, handle) = match &mut *source {
            WorkerSource::Owned(Some(worker)) => (&mut ***worker, None),
            WorkerSource::Owned(None) => return Ok(()),
            WorkerSource::Nested { worker, target } => {
                let handle = target
                    .as_mut()
                    .filter(|target| {
                        target.table == table
                            && (target.id == id
                                || (target.id.is_none() && event == Some(DataEvent::OnInserted)))
                    })
                    .map(|target| {
                        target.id = id;
                        target.handle
                    });
                (&mut **worker, handle)
            }
            WorkerSource::Unloaded | WorkerSource::Broken => return Err(DataError::Internal),
        };
        let table_meta = self.registry.table(table).ok_or(DataError::NotFound)?;
        let mut visible = record.clone();
        for field in &table_meta.fields {
            if field.is_encrypted() {
                visible.insert(field.name.clone(), Value::Null);
            }
        }
        let values = Value::Object(visible);
        let policy = DataPolicy {
            via: crate::access::ActorVia::Script,
            ..*self.policy
        };
        let mut host = DataHost::new(self.db, self.registry, &policy, self.crypto);
        let result = worker
            .dispatch(
                &mut host,
                self.policy.email,
                Dispatch {
                    kind,
                    event: event.map(DataEvent::script_name),
                    table,
                    handle,
                    values: &values,
                },
            )
            .map_err(hook_error)?;
        let changed = result.as_object().ok_or(DataError::Internal)?;
        // Only business fields come back from a script. The engine generates
        // identifiers, actor metadata and versions itself.
        for field in &table_meta.fields {
            if field.is_encrypted() && changed.get(&field.name).is_some_and(|v| !v.is_null()) {
                return Err(DataError::Forbidden);
            }
            if !field.is_encrypted()
                && let Some(value) = changed.get(&field.name)
            {
                record.insert(field.name.clone(), value.clone());
            }
        }
        Ok(())
    }
}

fn number(record: &Record, key: &str) -> i64 {
    record.get(key).and_then(Value::as_i64).unwrap_or(0)
}

fn fingerprint(record: &Record) -> u64 {
    let mut hasher = std::hash::DefaultHasher::new();
    for (key, value) in record {
        key.hash(&mut hasher);
        value.to_string().hash(&mut hasher);
    }
    hasher.finish()
}

fn hook_error(error: ScriptError) -> DataError {
    match error.name.as_str() {
        "ValidationError" | "DataEventCancelled" => DataError::Invalid(error.message),
        "SecurityError" => DataError::Forbidden,
        _ => DataError::Internal,
    }
}
