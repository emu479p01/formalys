//! Shared server state. Areas keep private state in their own module.
use crate::{
    access::Environment,
    http::error::{ApiError, ApiResult},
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
    writer: Arc<Mutex<Connection>>,
}

impl AppState {
    pub fn new(instance: InstanceInfo, db: Connection) -> Self {
        let _ = db.busy_timeout(std::time::Duration::from_millis(5000));
        Self {
            instance: Arc::new(instance),
            writer: Arc::new(Mutex::new(db)),
        }
    }
    /// Run database work off the async threads. Never wait on a network inside.
    pub async fn db<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Connection) -> ApiResult<T> + Send + 'static,
    ) -> ApiResult<T> {
        let writer = self.writer.clone();
        tokio::task::spawn_blocking(move || {
            let mut db = writer.lock().map_err(|_| ApiError::internal())?;
            work(&mut db)
        })
        .await
        .map_err(|_| ApiError::internal())?
    }
}
