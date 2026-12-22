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
        let tx = rusqlite::Transaction::new_unchecked(db, rusqlite::TransactionBehavior::Immediate)
            .map_err(|_| DataError::Internal)?;
        let last_audit_id: i64 = tx
            .query_row("SELECT coalesce(max(id), 0) FROM FW_Audit", [], |row| {
                row.get(0)
            })
            .map_err(|_| DataError::Internal)?;
        tx.execute_batch("SAVEPOINT data_request")
            .map_err(|_| DataError::Internal)?;
        let result = work(&tx);
        match result {
            Ok(value) => {
                tx.commit().map_err(|_| DataError::Internal)?;
                Ok(value)
            }
            Err(DataError::Forbidden) => {
                // Preserve the denial audit without committing any business writes.
                let denials = {
                    let mut stmt = tx.prepare(
                        "SELECT account_id, app, operation, via FROM FW_Audit WHERE id > ?1 AND outcome = 'denied' ORDER BY id",
                    ).map_err(|_| DataError::Internal)?;
                    let rows = stmt
                        .query_map([last_audit_id], |row| {
                            Ok((
                                row.get::<_, Option<i64>>(0)?,
                                row.get::<_, String>(1)?,
                                row.get::<_, String>(2)?,
                                row.get::<_, String>(3)?,
                            ))
                        })
                        .map_err(|_| DataError::Internal)?;
                    rows.collect::<Result<Vec<_>, _>>()
                        .map_err(|_| DataError::Internal)?
                };
                tx.execute_batch("ROLLBACK TO data_request; RELEASE data_request")
                    .map_err(|_| DataError::Internal)?;
                for (account_id, app, operation, via) in denials {
                    tx.execute(
                        "INSERT INTO FW_Audit(account_id, app, operation, revision, outcome, via)
                         VALUES (?1, ?2, ?3, (SELECT revision FROM FW_Revision WHERE id = 1), 'denied', ?4)",
                        rusqlite::params![account_id, app, operation, via],
                    ).map_err(|_| DataError::Internal)?;
                }
                tx.commit().map_err(|_| DataError::Internal)?;
                Err(DataError::Forbidden)
            }
            Err(error) => Err(error),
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
