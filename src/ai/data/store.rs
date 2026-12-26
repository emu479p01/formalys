//! Rows of the AI data policy, the data notice and the assistant's conversations.
use crate::{auth::crypto::now, meta::Registry};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// A conversation has one mode for life.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Design,
    Assistant,
}

const CURRENT: &str = "revision = (SELECT revision FROM FW_Revision WHERE id=1)";

/// Whether the app's policy still belongs to the metadata it was saved against.
pub(crate) fn current(db: &Connection, app: &str) -> rusqlite::Result<bool> {
    db.query_row(
        &format!("SELECT EXISTS(SELECT 1 FROM FW_AiDataApp WHERE app=?1 AND {CURRENT})"),
        [app],
        |row| row.get(0),
    )
}

/// The Master Admin's switch for one app. A missing row, a failed read or metadata that
/// changed out of sight is off.
pub fn app_enabled(db: &Connection, app: &str) -> bool {
    db.query_row(
        &format!("SELECT enabled FROM FW_AiDataApp WHERE app=?1 AND {CURRENT}"),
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
    if !current(db, app)? {
        // Proposed against metadata nobody followed: saving again does not bring them back.
        db.execute(
            &format!("{INVALIDATE} WHERE app=?1 AND status='pending'"),
            params![app, now()],
        )?;
        let saved: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM FW_AiDataApp WHERE app=?1)",
            [app],
            |row| row.get(0),
        )?;
        if saved {
            advance_generation(db)?;
        }
    }
    db.execute("DELETE FROM FW_AiDataTable WHERE app=?1", [app])?;
    db.execute("DELETE FROM FW_AiDataField WHERE app=?1", [app])?;
    db.execute(
        "INSERT INTO FW_AiDataApp(app, enabled, updated_by, updated_at, revision)
         VALUES(?1,?2,?3,?4,(SELECT revision FROM FW_Revision WHERE id=1))
         ON CONFLICT(app) DO UPDATE SET enabled=excluded.enabled,
             updated_by=excluded.updated_by, updated_at=excluded.updated_at,
             revision=excluded.revision",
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

const INVALIDATE: &str = "UPDATE FW_AiRecordProposal
    SET status='failed', error_code='metadata_changed', reviewed_at=?2";

pub(crate) fn generation(db: &Connection) -> rusqlite::Result<i64> {
    db.query_row(
        "SELECT generation FROM FW_AiViewGeneration WHERE id=1",
        [],
        |row| row.get(0),
    )
}

fn advance_generation(db: &Connection) -> rusqlite::Result<()> {
    db.execute(
        "UPDATE FW_AiViewGeneration SET generation = generation + 1 WHERE id=1",
        [],
    )?;
    Ok(())
}

/// Moves the policies that are current along with the revision this server is about to
/// write. Call before the revision changes, in the same transaction.
pub(crate) fn follow_revision(db: &Connection) -> rusqlite::Result<()> {
    advance_generation(db)?;
    db.execute(
        &format!("UPDATE FW_AiDataApp SET revision = revision + 1 WHERE {CURRENT}"),
        [],
    )?;
    Ok(())
}

/// What a field is. A field that comes back as something else is another field.
type Shape = BTreeSet<String>;

struct Table {
    app: String,
    fields: BTreeMap<String, (Shape, Option<String>)>,
}

/// The tables as the artifacts define them, extensions included.
fn shapes(artifacts: &[Value]) -> BTreeMap<String, Table> {
    let text =
        |value: &Value, key: &str| value.get(key).and_then(Value::as_str).map(str::to_string);
    let mut tables = BTreeMap::new();
    for artifact in artifacts.iter().filter(|a| a["kind"] == "table") {
        if let Some(name) = text(artifact, "name") {
            let app = text(artifact, "app").unwrap_or_default();
            tables.insert(
                name,
                Table {
                    app,
                    fields: BTreeMap::new(),
                },
            );
        }
    }
    for artifact in artifacts {
        let key = match artifact["kind"].as_str() {
            Some("table") => "name",
            Some("tableExtension") => "table",
            _ => continue,
        };
        let Some(table) = text(artifact, key).and_then(|name| tables.get_mut(&name)) else {
            continue;
        };
        for field in artifact["fields"].as_array().into_iter().flatten() {
            let Some(name) = text(field, "name") else {
                continue;
            };
            let target = text(&field["reference"], "table");
            let entry = table.fields.entry(name).or_default();
            entry.0.insert(format!(
                "{} {} {} {}",
                field["type"], field["encrypted"], field["enumName"], field["reference"]["table"]
            ));
            entry.1 = entry.1.take().or(target);
        }
    }
    tables
}

/// Tables, and fields of tables that stay, which one step of a change removed or replaced.
#[derive(Default)]
struct Gone {
    tables: BTreeSet<String>,
    fields: BTreeSet<(String, String)>,
}

/// Revokes the grants on everything a change set removes or replaces on the way, even when
/// the final names are the same, and fails the pending proposals that touch it. `stored` is
/// the metadata before the change.
pub(crate) fn revoke_replaced(
    db: &Connection,
    stored: &[Value],
    change_set: &Value,
) -> rusqlite::Result<()> {
    let before = shapes(stored);
    let mut gone = Gone::default();
    let mut apps = BTreeSet::new();
    let mut working = stored.to_vec();
    let mut previous = shapes(stored);
    for operation in change_set["operations"].as_array().into_iter().flatten() {
        let kind = operation["kind"].as_str().unwrap_or_default();
        let name = operation["name"].as_str().unwrap_or_default();
        if operation["op"] == "delete" {
            working.retain(|item| {
                let same = item["kind"] == kind
                    && item["name"] == name
                    && crate::meta::placed(
                        item,
                        operation["app"].as_str(),
                        operation["model"].as_str(),
                    );
                !same && !(kind == "app" && item["app"] == name)
            });
            if kind == "app" {
                apps.insert(name.to_string());
            }
        } else {
            let artifact = &operation["artifact"];
            let id = crate::meta::ArtifactId::of(artifact);
            working.retain(|item| crate::meta::ArtifactId::of(item) != id);
            working.push(artifact.clone());
        }
        let next = shapes(&working);
        for (name, table) in &previous {
            match next.get(name).filter(|now| now.app == table.app) {
                None => {
                    gone.tables.insert(name.clone());
                }
                Some(now) => {
                    for (field, shape) in &table.fields {
                        if now.fields.get(field).map(|f| &f.0) != Some(&shape.0) {
                            gone.fields.insert((name.clone(), field.clone()));
                        }
                    }
                }
            }
        }
        previous = next;
    }
    for app in apps {
        drop_app(db, &app)?;
    }
    for table in &gone.tables {
        db.execute("DELETE FROM FW_AiDataTable WHERE table_name=?1", [table])?;
        db.execute("DELETE FROM FW_AiDataField WHERE table_name=?1", [table])?;
    }
    for (table, field) in &gone.fields {
        db.execute(
            "DELETE FROM FW_AiDataField WHERE table_name=?1 AND field=?2",
            params![table, field],
        )?;
    }
    if gone.tables.is_empty() && gone.fields.is_empty() {
        return Ok(());
    }
    let pending: Vec<(i64, String, String)> = db
        .prepare(
            "SELECT id, table_name, body_json FROM FW_AiRecordProposal WHERE status='pending'",
        )?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (id, table, body) in pending {
        let body: serde_json::Map<String, Value> = serde_json::from_str(&body).unwrap_or_default();
        let meta = before.get(&table);
        let touched = gone.tables.contains(&table)
            || body.keys().any(|key| {
                gone.fields.contains(&(table.clone(), key.clone()))
                    // Its id may name another row in a replaced table.
                    || meta
                        .and_then(|meta| meta.fields.get(key))
                        .and_then(|field| field.1.as_ref())
                        .is_some_and(|target| gone.tables.contains(target))
            });
        if touched {
            db.execute(&format!("{INVALIDATE} WHERE id=?1"), params![id, now()])?;
        }
    }
    Ok(())
}
