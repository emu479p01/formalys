//! One transaction for header, lines, history and audit.
//! Nested calls use savepoints so an inner failure rolls back only that unit.
use super::record::DataError;
use rusqlite::Connection;
use std::sync::atomic::{AtomicU64, Ordering};

static SAVEPOINT: AtomicU64 = AtomicU64::new(1);

pub fn in_transaction<T>(
    db: &mut Connection,
    work: impl FnOnce(&Connection) -> Result<T, DataError>,
) -> Result<T, DataError> {
    nested(db, work)
}

/// Run `work` in a transaction, or in a savepoint when one is already open.
pub fn nested<T>(
    db: &Connection,
    work: impl FnOnce(&Connection) -> Result<T, DataError>,
) -> Result<T, DataError> {
    if db.is_autocommit() {
        db.execute_batch("BEGIN IMMEDIATE")
            .map_err(|_| DataError::Internal)?;
        match work(db) {
            Ok(value) => {
                db.execute_batch("COMMIT")
                    .map_err(|_| DataError::Internal)?;
                Ok(value)
            }
            Err(error) => {
                if matches!(error, DataError::Forbidden) {
                    let _ = db.execute_batch("COMMIT");
                } else {
                    let _ = db.execute_batch("ROLLBACK");
                }
                Err(error)
            }
        }
    } else {
        let name = format!("tts_{}", SAVEPOINT.fetch_add(1, Ordering::Relaxed));
        db.execute_batch(&format!("SAVEPOINT {name}"))
            .map_err(|_| DataError::Internal)?;
        match work(db) {
            Ok(value) => {
                db.execute_batch(&format!("RELEASE {name}"))
                    .map_err(|_| DataError::Internal)?;
                Ok(value)
            }
            Err(error) => {
                let _ = db.execute_batch(&format!("ROLLBACK TO {name}; RELEASE {name}"));
                Err(error)
            }
        }
    }
}
