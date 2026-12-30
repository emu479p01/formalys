//! Shared server state. Areas keep private state in their own module.
use crate::{
    access::Environment,
    auth::gate::Gates,
    http::error::{ApiError, ApiResult},
    meta::{MetaStore, store_for},
};
use rusqlite::{Connection, OpenFlags};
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
    pub(crate) gates: Gates,
    pub(crate) function_calls: crate::js::function_token::Limiter,
}

impl AppState {
    pub fn new(instance: InstanceInfo, db: Connection) -> Self {
        let meta = store_for(&instance.state_dir);
        let _ = meta.rebuild(&db);
        // Chat refuses until startup recovery succeeds; it is retried on first use.
        let recovered = crate::ai::chat::store::recover_runs(&db).is_ok();
        crate::ai::chat::runs::store_for(&instance.state_dir).set_recovered(recovered);
        let _ = crate::ai::chat::store::purge(&db, crate::auth::crypto::now());
        crate::ai::chat::cli::clear_work(&instance.state_dir);
        let _ = db.busy_timeout(std::time::Duration::from_millis(5000));
        Self {
            instance: Arc::new(instance),
            meta,
            writer: Arc::new(Mutex::new(db)),
            gates: Gates::default(),
            function_calls: Default::default(),
        }
    }
    /// Keeps the writer idle while `work` runs on a thread that may block.
    pub(crate) fn hold_writer(&self, work: &mut dyn FnMut()) {
        let _writer = self
            .writer
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        work();
    }
    /// Runs long work that must not keep others from saving, on a connection of
    /// its own. What it reads can change meanwhile: whatever it decides is
    /// checked again by a short [`Self::db`] call.
    pub(crate) async fn beside<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Connection) -> ApiResult<T> + Send + 'static,
    ) -> ApiResult<T> {
        let meta = self.meta.clone();
        // Only the writer loads the live registry, so an older read never replaces it.
        self.db(move |db| {
            let _ = meta.ensure_loaded(db);
            Ok(())
        })
        .await?;
        let path = self.instance.state_dir.join("web.db");
        tokio::task::spawn_blocking(move || {
            let mut db = Connection::open_with_flags(
                path,
                OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
            )?;
            db.execute_batch(
                "PRAGMA foreign_keys=ON; PRAGMA trusted_schema=OFF; PRAGMA busy_timeout=5000;",
            )?;
            work(&mut db)
        })
        .await
        .map_err(|_| ApiError::internal())?
    }
    /// Run database work off the async threads. Never wait on a network inside.
    pub async fn db<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Connection) -> ApiResult<T> + Send + 'static,
    ) -> ApiResult<T> {
        let writer = self.writer.clone();
        let meta = self.meta.clone();
        tokio::task::spawn_blocking(move || {
            let (mut db, recovered) = match writer.lock() {
                Ok(guard) => (guard, false),
                Err(poisoned) => {
                    writer.clear_poison();
                    (poisoned.into_inner(), true)
                }
            };
            // Every request starts outside a transaction. A transaction left open
            // by a panic, or by an earlier ROLLBACK that failed, is rolled back
            // here; if that fails, the request fails and no work runs on it.
            if !db.is_autocommit() {
                db.execute_batch("ROLLBACK")
                    .map_err(|_| ApiError::internal())?;
            }
            if recovered {
                let _ = meta.rebuild(&db);
            }
            work(&mut db)
        })
        .await
        .map_err(|_| ApiError::internal())?
    }
}
