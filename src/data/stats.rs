//! Figures about the stored data for the owner's health report and restore preview.
//! They return numbers, table names and SQLite's integrity messages, never a row.
//! Each function runs one statement, so the caller decides how long a lock is held.
use rusqlite::Connection;

/// Quotes an identifier for SQL. Table names come from the schema; a quote inside a
/// name is doubled, so the name cannot end the identifier early.
fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

pub fn table_names(db: &Connection) -> rusqlite::Result<Vec<String>> {
    db.prepare("SELECT name FROM sqlite_schema WHERE type = 'table' ORDER BY name")?
        .query_map([], |row| row.get(0))?
        .collect()
}

/// What `quick_check` finds wrong in one table and its indexes; empty when it is sound.
pub fn quick_check(db: &Connection, table: &str) -> rusqlite::Result<Vec<String>> {
    db.prepare(&format!("PRAGMA quick_check({})", quoted(table)))?
        .query_map([], |row| row.get::<_, String>(0))?
        .filter(|row| !matches!(row, Ok(text) if text == "ok"))
        .collect()
}

pub fn foreign_key_violations(db: &Connection, table: &str) -> rusqlite::Result<i64> {
    let mut statement = db.prepare(&format!("PRAGMA foreign_key_check({})", quoted(table)))?;
    let mut rows = statement.query([])?;
    let mut count = 0;
    while rows.next()?.is_some() {
        count += 1;
    }
    Ok(count)
}

pub fn row_count(db: &Connection, table: &str) -> rusqlite::Result<i64> {
    let sql = format!("SELECT count(*) FROM {}", quoted(table));
    db.query_row(&sql, [], |row| row.get(0))
}

/// The bytes of a table and its indexes, or `None` when SQLite has no `dbstat` table.
pub fn table_bytes(db: &Connection, table: &str) -> rusqlite::Result<Option<i64>> {
    let Ok(mut statement) = db.prepare(
        "SELECT coalesce(sum(d.pgsize), 0) FROM sqlite_schema s \
         JOIN dbstat d ON d.name = s.name WHERE s.tbl_name = ?1",
    ) else {
        return Ok(None);
    };
    statement.query_row([table], |row| row.get(0)).map(Some)
}

/// How much a database holds, for comparing a backup with the live instance.
pub struct Counts {
    pub accounts: i64,
    pub apps: i64,
    pub records: i64,
    pub attachments: i64,
    pub archived: i64,
}

pub fn counts(db: &Connection) -> rusqlite::Result<Counts> {
    let one = |sql: &str| db.query_row(sql, [], |row| row.get::<_, i64>(0));
    let business: Vec<String> = db
        .prepare(
            "SELECT name FROM pragma_table_list WHERE schema='main' AND type='table'
             AND substr(name,1,3)<>'FW_' AND substr(name,1,7)<>'sqlite_' AND name<>'web_identity'",
        )?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut records = 0;
    for table in business {
        records += row_count(db, &table)?;
    }
    Ok(Counts {
        accounts: one("SELECT count(*) FROM FW_Account")?,
        apps: one("SELECT count(DISTINCT name) FROM FW_Artifact WHERE kind='app'")?,
        records,
        attachments: one("SELECT count(*) FROM FW_Attachment")?,
        archived: one("SELECT count(*) FROM FW_ArchiveDocument WHERE restoredAt IS NULL")?,
    })
}

/// A database with one table large enough to be stopped by a zero time limit.
#[cfg(test)]
pub fn sample_database(path: &std::path::Path) {
    Connection::open(path)
        .unwrap()
        .execute_batch(
            "CREATE TABLE parent(id INTEGER PRIMARY KEY);
             INSERT INTO parent VALUES(1);
             CREATE TABLE bulk(id INTEGER PRIMARY KEY, v TEXT, p REFERENCES parent(id));
             WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM c WHERE x < 20000)
             INSERT INTO bulk(v, p) SELECT hex(randomblob(40)), 1 FROM c;",
        )
        .unwrap();
}

/// Takes the database for one writer, so that every reader is answered "busy".
#[cfg(test)]
pub fn lock_out_readers(db: &Connection) {
    db.execute_batch("BEGIN EXCLUSIVE; INSERT INTO parent VALUES(2)")
        .unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers_are_quoted() {
        assert_eq!(quoted("FW_Account"), "\"FW_Account\"");
        assert_eq!(quoted("a\"b"), "\"a\"\"b\"");
    }
}
