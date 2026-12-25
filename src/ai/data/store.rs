//! Rows of the AI data policy, the data notice and the assistant's conversations.
use crate::{auth::crypto::now, meta::Registry};
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::BTreeSet;

/// A conversation has one mode for life.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Design,
    Assistant,
}

/// `FW_AiConversation.app` of a conversation. App names cannot contain `@`, so an older
/// server finds no app for an assistant conversation and shows nothing.
pub fn stored_app(app: &str, mode: Mode) -> String {
    match mode {
        Mode::Design => app.to_string(),
        Mode::Assistant => format!("@{app}"),
    }
}

/// The mode and plain app name of a stored conversation.
pub fn split_app(stored: &str) -> (Mode, &str) {
    match stored.strip_prefix('@') {
        Some(app) => (Mode::Assistant, app),
        None => (Mode::Design, stored),
    }
}

/// The Master Admin's switch for one app. A missing row or a failed read is off.
pub fn app_enabled(db: &Connection, app: &str) -> bool {
    db.query_row(
        "SELECT enabled FROM FW_AiDataApp WHERE app=?1",
        [app],
        |row| row.get::<_, bool>(0),
    )
    .optional()
    .ok()
    .flatten()
    .unwrap_or(false)
}

#[derive(Debug, Clone)]
pub struct TableRow {
    pub name: String,
    pub read: bool,
    pub create: bool,
    pub edit: bool,
}

pub(crate) fn tables(db: &Connection, app: &str) -> rusqlite::Result<Vec<TableRow>> {
    db.prepare(
        "SELECT table_name, can_read, can_create, can_edit FROM FW_AiDataTable
         WHERE app=?1 ORDER BY table_name",
    )?
    .query_map([app], |row| {
        Ok(TableRow {
            name: row.get(0)?,
            read: row.get(1)?,
            create: row.get(2)?,
            edit: row.get(3)?,
        })
    })?
    .collect()
}

pub(crate) fn open_fields(
    db: &Connection,
    app: &str,
    table: &str,
) -> rusqlite::Result<BTreeSet<String>> {
    db.prepare("SELECT field FROM FW_AiDataField WHERE app=?1 AND table_name=?2")?
        .query_map(params![app, table], |row| row.get(0))?
        .collect()
}

/// Replaces the whole policy of one app. The caller has validated every name.
pub(crate) fn replace(
    db: &Connection,
    app: &str,
    enabled: bool,
    tables: &[(TableRow, Vec<String>)],
    by: i64,
) -> rusqlite::Result<()> {
    db.execute("DELETE FROM FW_AiDataTable WHERE app=?1", [app])?;
    db.execute("DELETE FROM FW_AiDataField WHERE app=?1", [app])?;
    db.execute(
        "INSERT INTO FW_AiDataApp(app, enabled, updated_by, updated_at) VALUES(?1,?2,?3,?4)
         ON CONFLICT(app) DO UPDATE SET enabled=excluded.enabled,
             updated_by=excluded.updated_by, updated_at=excluded.updated_at",
        params![app, enabled, by, now()],
    )?;
    for (table, fields) in tables {
        db.execute(
            "INSERT INTO FW_AiDataTable(app, table_name, can_read, can_create, can_edit)
             VALUES(?1,?2,?3,?4,?5)",
            params![app, table.name, table.read, table.create, table.edit],
        )?;
        for field in fields {
            db.execute(
                "INSERT INTO FW_AiDataField(app, table_name, field) VALUES(?1,?2,?3)",
                params![app, table.name, field],
            )?;
        }
    }
    Ok(())
}

/// Whether the person accepted the notice that records go to this connection.
pub fn consented(db: &Connection, account: i64, connection: i64) -> rusqlite::Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM FW_AiDataConsent WHERE account_id=?1 AND connection_id=?2)",
        params![account, connection],
        |row| row.get(0),
    )
}

pub fn accept(db: &Connection, account: i64, connection: i64) -> rusqlite::Result<()> {
    db.execute(
        "INSERT OR IGNORE INTO FW_AiDataConsent(account_id, connection_id, accepted_at)
         VALUES(?1,?2,?3)",
        params![account, connection, now()],
    )?;
    Ok(())
}

/// Forgets everything about an app that is removed or created, so a later app of the same
/// name starts closed.
pub(crate) fn drop_app(db: &Connection, app: &str) -> rusqlite::Result<()> {
    for sql in [
        "DELETE FROM FW_AiDataApp WHERE app=?1",
        "DELETE FROM FW_AiDataTable WHERE app=?1",
        "DELETE FROM FW_AiDataField WHERE app=?1",
        "DELETE FROM FW_AiRecordProposal WHERE app=?1",
    ] {
        db.execute(sql, [app])?;
    }
    Ok(())
}

/// After a metadata change, closes every table and field that is gone or can no longer be
/// opened, so one added again later under the same name starts closed.
pub(crate) fn prune(db: &Connection, registry: &Registry) -> rusqlite::Result<()> {
    let owned = |app: &str, table: &str| {
        registry
            .table(table)
            .filter(|meta| meta.app.as_deref() == Some(app))
    };
    let tables: Vec<(String, String)> = db
        .prepare(
            "SELECT app, table_name FROM FW_AiDataTable
             UNION SELECT app, table_name FROM FW_AiDataField",
        )?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (app, table) in tables {
        let Some(meta) = owned(&app, &table) else {
            db.execute(
                "DELETE FROM FW_AiDataTable WHERE app=?1 AND table_name=?2",
                params![app, table],
            )?;
            db.execute(
                "DELETE FROM FW_AiDataField WHERE app=?1 AND table_name=?2",
                params![app, table],
            )?;
            continue;
        };
        for field in open_fields(db, &app, &table)? {
            let open = meta
                .fields
                .iter()
                .any(|item| item.name == field && super::policy::blocked(item).is_none());
            if !open {
                db.execute(
                    "DELETE FROM FW_AiDataField WHERE app=?1 AND table_name=?2 AND field=?3",
                    params![app, table, field],
                )?;
            }
        }
    }
    Ok(())
}
