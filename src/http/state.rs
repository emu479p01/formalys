//! Shared server state. Areas keep private state in their own module.
use crate::{
    access::Environment,
    http::error::{ApiError, ApiResult},
    meta::{MetaStore, store_for},
};
use rusqlite::Connection;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

#[derive(Debug, Clone)]
pub struct InstanceInfo {
    pub name: String,
    pub environment: Environment,
    /// Exact public HTTPS origin, without a trailing slash.
    pub origin: String,
    /// Private directory that holds the database, keys and files.
    pub state_dir: PathBuf,
}

#[derive(Clone)]
pub struct AppState {
    pub instance: Arc<InstanceInfo>,
    pub meta: Arc<MetaStore>,
    writer: Arc<Mutex<Connection>>,
}

impl AppState {
    pub fn new(instance: InstanceInfo, db: Connection) -> Self {
        let meta = store_for(&instance.state_dir);
        let _ = meta.rebuild(&db);
        Self {
            instance: Arc::new(instance),
            meta,
            writer: Arc::new(Mutex::new(db)),
        }
    }
    /// Run database work off the async threads. Never wait on a network inside.
    pub async fn db<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Connection) -> ApiResult<T> + Send + 'static,
    ) -> ApiResult<T> {
        let writer = self.writer.clone();
        let meta = self.meta.clone();
        tokio::task::spawn_blocking(move || {
            let mut db = match writer.lock() {
                Ok(guard) => guard,
                Err(poisoned) => {
                    writer.clear_poison();
                    let guard = poisoned.into_inner();
                    if !guard.is_autocommit() {
                        guard
                            .execute_batch("ROLLBACK")
                            .map_err(|_| ApiError::internal())?;
                    }
                    let _ = meta.rebuild(&guard);
                    guard
                }
            };
            work(&mut db)
        })
        .await
        .map_err(|_| ApiError::internal())?
    }
}
