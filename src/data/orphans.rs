//! Orphaned physical tables: the owner lists them and may purge them in Dev.
//! The SQL for business tables lives here, so routes never touch them.
use rusqlite::{Connection, Transaction};

/// One table whose metadata was removed while its physical table stayed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrphanTable {
    pub name: String,
    pub app: Option<String>,
    pub recorded_at: i64,
    /// Rows still in the table. Zero when the recorded name is not a plain identifier.
    pub row_count: i64,
}

/// Every recorded orphan, with its row count, ordered by name.
pub fn list_orphans(db: &Connection) -> rusqlite::Result<Vec<OrphanTable>> {
    let mut stmt = db.prepare("SELECT name, app, recorded_at FROM FW_OrphanTable ORDER BY name")?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, Option<String>>(1)?,
            row.get::<_, i64>(2)?,
        ))
    })?;
    let mut orphans = Vec::new();
    for row in rows {
        let (name, app, recorded_at) = row?;
        let row_count = if is_plain_ident(&name) {
            db.query_row(&format!("SELECT count(*) FROM \"{name}\""), [], |count| {
                count.get(0)
            })
            .unwrap_or(0)
        } else {
            0
        };
        orphans.push(OrphanTable {
            name,
            app,
            recorded_at,
            row_count,
        });
    }
    Ok(orphans)
}

/// Drop one physical table inside the caller's transaction. The caller has
/// already checked that the name is a recorded orphan and not protected.
pub fn drop_orphan_table(tx: &Transaction<'_>, table: &str) -> rusqlite::Result<()> {
    if !is_plain_ident(table) {
        return Err(rusqlite::Error::InvalidParameterName(table.to_string()));
    }
    tx.execute(&format!("DROP TABLE IF EXISTS \"{table}\""), [])?;
    Ok(())
}

/// A name made only of letters, digits and underscores, not starting with a digit.
pub fn is_plain_ident(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(first) if first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}
