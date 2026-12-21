//! One transaction for header, lines, history and audit.
use super::record::DataError;
use rusqlite::Connection;

pub fn in_transaction<T>(
    db: &mut Connection,
    work: impl FnOnce(&Connection) -> Result<T, DataError>,
) -> Result<T, DataError> {
    let tx = db.transaction().map_err(|_| DataError::Internal)?;
    let result = work(&tx)?;
    tx.commit().map_err(|_| DataError::Internal)?;
    Ok(result)
}
