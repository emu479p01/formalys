//! Removing an application with its data. The metadata goes through the same
//! change-set commit as every other change; what is here says what belongs to the
//! app, what keeps it, and deletes its rows and tables inside that transaction.
//! The SQL for business tables lives here, so routes never touch them.
use super::appdata::{self, safe_ident};
use super::exchange::entity_def;
use super::record::DataError;
use super::{archive, files, orphans};
use crate::meta::{Registry, SYSTEM_FIELDS, history, is_executable_kind};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// What a removal would take with it, and why it cannot run yet.
pub struct Plan {
    pub app: String,
    pub label: String,
    /// Physical tables of the app, also those its metadata no longer describes.
    pub tables: Vec<(String, i64)>,
    pub attachments: i64,
    pub accounts: i64,
    pub blockers: Vec<String>,
    /// Columns the app added to tables of other apps, which go with it.
    pub fields: Vec<ExtensionField>,
    /// Data entities of the app that were deleted earlier and go with it, with the
    /// number of their archived documents that go.
    pub deleted_entities: Vec<(String, i64)>,
    /// Columns that no metadata describes and whose owner cannot be proved. They stay.
    pub staying_fields: Vec<ExtensionField>,
    /// Entities with archived documents that stay without a provable owner, and
    /// their number.
    pub staying_documents: Vec<(String, i64)>,
    /// Code of other apps that names a table of the app. A warning, not a blocker.
    pub code: Vec<CodeMention>,
    entities: Vec<String>,
    /// Archived documents that hold rows of the app only.
    documents: Vec<String>,
    views: Vec<String>,
    functions: Vec<String>,
    menus: Vec<String>,
}

pub struct ExtensionField {
    pub table: String,
    pub field: String,
    /// Rows that have a value in it.
    pub records: i64,
}

pub struct CodeMention {
    pub app: String,
    pub kind: String,
    pub name: String,
}

/// What was deleted, and the files to delete once the transaction has committed.
#[derive(Default)]
pub struct Removed {
    pub tables: Vec<(String, i64)>,
    pub files: Vec<PathBuf>,
}

fn text<'a>(artifact: &'a Value, key: &str) -> &'a str {
    artifact.get(key).and_then(Value::as_str).unwrap_or("")
}

/// Names of one kind that exist before the removal and not after it.
fn gone(before: &[Value], after: &[Value], kind: &str) -> Vec<String> {
    let named = |artifacts: &[Value]| -> BTreeSet<String> {
        artifacts
            .iter()
            .filter(|artifact| text(artifact, "kind") == kind)
            .map(|artifact| text(artifact, "name").to_string())
            .collect()
    };
    named(before).difference(&named(after)).cloned().collect()
}

/// SQLite compares table names without case, so protection does too.
fn protected(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    !orphans::is_plain_ident(name)
        || lower.starts_with("fw_")
        || lower.starts_with("sqlite_")
        || lower == "web_identity"
}

fn table_exists(db: &Connection, name: &str) -> rusqlite::Result<bool> {
    Ok(db
        .query_row(
            "SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?1",
            [name],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

fn count(db: &Connection, sql: &str, value: &str) -> rusqlite::Result<i64> {
    db.query_row(sql, [value], |row| row.get(0))
}

/// Columns that table extensions of `app` add to tables that stay. One that history
/// says another definition had as well is left to [`undescribed_columns`].
fn extension_columns(
    db: &Connection,
    past: &Past,
    before: &[Value],
    after: &Registry,
    app: &str,
) -> rusqlite::Result<Vec<ExtensionField>> {
    let mut out = Vec::new();
    for artifact in before
        .iter()
        .filter(|item| text(item, "kind") == "tableExtension" && text(item, "app") == app)
    {
        let table = text(artifact, "table");
        let Some(kept) = after.table(table) else {
            continue;
        };
        if protected(table) || !table_exists(db, table)? {
            continue;
        }
        for field in artifact["fields"].as_array().into_iter().flatten() {
            let name = text(field, "name");
            let still_described = kept
                .fields
                .iter()
                .any(|item| item.name.eq_ignore_ascii_case(name));
            let present: i64 = db.query_row(
                "SELECT count(*) FROM pragma_table_info(?1) WHERE name=?2",
                params![table, name],
                |row| row.get(0),
            )?;
            let shared = past
                .fields
                .get(&(table.to_ascii_lowercase(), name.to_ascii_lowercase()))
                .is_some_and(|definers| definers.iter().any(|(name, ext)| name != app || !ext));
            if orphans::is_plain_ident(name) && !still_described && !shared && present > 0 {
                let records = db.query_row(
                    &format!("SELECT count(*) FROM \"{table}\" WHERE \"{name}\" IS NOT NULL"),
                    [],
                    |row| row.get(0),
                )?;
                out.push(ExtensionField {
                    table: table.to_string(),
                    field: name.to_string(),
                    records,
                });
            }
        }
    }
    Ok(out)
}

/// Who has defined a name: the app and whether it did so through a table extension.
type Definers = BTreeSet<(String, bool)>;

/// What history and the present metadata say about who defined what, by lower-case
/// names. Only a complete history proves anything.
struct Past {
    fields: BTreeMap<(String, String), Definers>,
    entities: BTreeMap<String, Entity>,
    tables: BTreeSet<String>,
    /// The apps that defined or extended each table.
    table_apps: BTreeMap<String, BTreeSet<String>>,
    complete: bool,
}

#[derive(Default)]
struct Entity {
    /// The spellings of the name.
    names: BTreeSet<String>,
    apps: BTreeSet<String>,
    /// Every root table a definition named, in lower case.
    roots: BTreeSet<String>,
}

impl Past {
    fn read(db: &Connection, before: &[Value]) -> rusqlite::Result<Self> {
        let history = history(db)?;
        let mut past = Past {
            fields: BTreeMap::new(),
            entities: BTreeMap::new(),
            tables: BTreeSet::new(),
            table_apps: BTreeMap::new(),
            complete: history.complete,
        };
        for artifact in history.upserts.iter().chain(before) {
            let app = text(artifact, "app");
            let kind = text(artifact, "kind");
            let extension = kind == "tableExtension";
            if kind == "dataEntity" {
                let name = text(artifact, "name");
                let entity = past.entities.entry(name.to_ascii_lowercase()).or_default();
                entity.names.insert(name.to_string());
                entity.apps.insert(app.to_string());
                entity
                    .roots
                    .insert(text(artifact, "rootTable").to_ascii_lowercase());
            }
            if kind != "table" && !extension {
                continue;
            }
            let table = text(artifact, if extension { "table" } else { "name" });
            if kind == "table" {
                past.tables.insert(table.to_ascii_lowercase());
            }
            past.table_apps
                .entry(table.to_ascii_lowercase())
                .or_default()
                .insert(app.to_string());
            for field in artifact["fields"].as_array().into_iter().flatten() {
                past.fields
                    .entry((
                        table.to_ascii_lowercase(),
                        text(field, "name").to_ascii_lowercase(),
                    ))
                    .or_default()
                    .insert((app.to_string(), extension));
            }
        }
        Ok(past)
    }

    /// Deleted entities that only `app` ever defined. A name that was ever
    /// a table is left out, because jobs are filed under either.
    fn deleted_entities(&self, before: &[Value], app: &str) -> Vec<String> {
        let present = |name: &str| {
            before.iter().any(|item| {
                text(item, "kind") == "dataEntity" && text(item, "name").eq_ignore_ascii_case(name)
            })
        };
        self.entities
            .iter()
            .filter(|(name, entity)| {
                self.complete
                    && entity.apps.len() == 1
                    && entity.apps.contains(app)
                    && !self.tables.contains(*name)
                    && !present(name)
            })
            .flat_map(|(_, entity)| entity.names.iter().cloned())
            .collect()
    }

    /// Whether history proves the entity to be another app's.
    fn entity_of_another(&self, entity: &str, app: &str) -> bool {
        self.complete
            && self
                .entities
                .get(&entity.to_ascii_lowercase())
                .is_some_and(|entity| !entity.apps.contains(app))
    }

    /// The root table of an entity, in lower case, when every definition of it
    /// named that one and only `app` ever defined it.
    fn only_root(&self, entity: &str, app: &str) -> Option<&str> {
        let entity = self.entities.get(&entity.to_ascii_lowercase())?;
        let proved = self.complete
            && entity.apps.len() == 1
            && entity.apps.contains(app)
            && entity.roots.len() == 1;
        entity.roots.first().filter(|_| proved).map(String::as_str)
    }

    /// Whether history proves that only `app` ever defined or extended the table.
    fn only_table_of(&self, table: &str, app: &str) -> bool {
        self.complete
            && self
                .table_apps
                .get(&table.to_ascii_lowercase())
                .is_some_and(|apps| apps.len() == 1 && apps.contains(app))
    }
}

/// Columns of tables that stay which no present metadata describes. The ones only a
/// table extension of `app` ever defined join `earlier`; the ones whose owner cannot
/// be proved are returned, and they stay.
fn undescribed_columns(
    db: &Connection,
    past: &Past,
    after: &[Value],
    removed: &[(String, i64)],
    app: &str,
    fields: &[ExtensionField],
    earlier: &mut Vec<ExtensionField>,
) -> rusqlite::Result<Vec<ExtensionField>> {
    let mut described = BTreeSet::new();
    for artifact in after {
        let table = match text(artifact, "kind") {
            "table" => text(artifact, "name"),
            "tableExtension" => text(artifact, "table"),
            _ => continue,
        };
        for field in artifact["fields"].as_array().into_iter().flatten() {
            described.insert((
                table.to_ascii_lowercase(),
                text(field, "name").to_ascii_lowercase(),
            ));
        }
    }
    let columns: Vec<(String, String)> = db
        .prepare(
            "SELECT t.name, c.name FROM sqlite_schema t, pragma_table_info(t.name) c
             WHERE t.type='table' ORDER BY t.name, c.cid",
        )?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mine = (app.to_string(), true);
    let mut staying = Vec::new();
    for (table, column) in columns {
        if protected(&table)
            || removed
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case(&table))
        {
            continue;
        }
        let key = (table.to_ascii_lowercase(), column.to_ascii_lowercase());
        let system = column.eq_ignore_ascii_case("FW_RowVersion")
            || SYSTEM_FIELDS
                .iter()
                .any(|name| column.eq_ignore_ascii_case(name));
        let listed = fields.iter().any(|item| {
            item.table.eq_ignore_ascii_case(&table) && item.field.eq_ignore_ascii_case(&column)
        });
        let definers = past.fields.get(&key);
        // `version` is the row version of an earlier release unless a field was named so.
        let legacy = key.1 == "version" && definers.is_none();
        if system || listed || legacy || described.contains(&key) {
            continue;
        }
        let proved = past.complete && definers.is_some();
        let gone = proved
            && definers.is_some_and(|definers| definers.len() == 1 && definers.contains(&mine));
        let theirs =
            proved && definers.is_some_and(|definers| definers.iter().all(|(name, _)| name != app));
        if theirs {
            continue;
        }
        let records = db.query_row(
            &format!(
                "SELECT count(*) FROM \"{table}\" WHERE \"{}\" IS NOT NULL",
                column.replace('"', "\"\"")
            ),
            [],
            |row| row.get(0),
        )?;
        let item = ExtensionField {
            table: table.clone(),
            field: column,
            records,
        };
        if gone && orphans::is_plain_ident(&item.field) {
            earlier.push(item);
        } else {
            staying.push(item);
        }
    }
    Ok(staying)
}

/// Whether any string in `value` has one of `names` as a whole word, without case,
/// as SQL reads a table name.
fn mentions(value: &Value, names: &[&str]) -> bool {
    match value {
        Value::String(text) => text
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .any(|word| names.iter().any(|name| word.eq_ignore_ascii_case(name))),
        Value::Array(items) => items.iter().any(|item| mentions(item, names)),
        Value::Object(map) => map.values().any(|item| mentions(item, names)),
        _ => false,
    }
}

/// Scripts, functions and reports that stay and name one of the tables. Their text
/// is not checked against the metadata, so they would fail only when they run.
fn code_mentions(after: &[Value], tables: &[(String, i64)]) -> Vec<CodeMention> {
    let names: Vec<&str> = tables.iter().map(|(name, _)| name.as_str()).collect();
    after
        .iter()
        .filter(|item| {
            let kind = text(item, "kind");
            let read = if is_executable_kind(kind) {
                item.get("code")
            } else if kind == "report" {
                Some(*item)
            } else {
                None
            };
            read.is_some_and(|value| mentions(value, &names))
        })
        .map(|item| CodeMention {
            app: text(item, "app").into(),
            kind: text(item, "kind").into(),
            name: text(item, "name").into(),
        })
        .collect()
}

fn entity_tables(registry: &Registry, entity: &str) -> Vec<String> {
    entity_def(registry, entity)
        .map(|def| {
            std::iter::once(def.root)
                .chain(def.lines.into_iter().map(|line| line.table))
                .collect()
        })
        .unwrap_or_default()
}

/// The tables an archived document holds rows of. A document of an earlier release
/// does not record its root table: `root` is then a guess from today's entity, or
/// `None`. A guess is only a reason to keep something, never to delete a document.
struct Document {
    recorded: bool,
    /// Every line group and attachment names its table. Without that nothing
    /// shows whose rows it holds.
    whole: bool,
    root: Option<String>,
    others: Vec<String>,
}

fn document_tables(
    db: &Connection,
    registry: &Registry,
    entity: &str,
    payload: &Value,
) -> Result<Document, DataError> {
    let mut root = payload["table"].as_str().map(str::to_string);
    let recorded = root.is_some();
    if root.is_none()
        && let Some(def) = entity_def(registry, entity)
    {
        root = header_fits(db, payload, &def.root)?.then_some(def.root);
    }
    let mut whole = true;
    let mut others = Vec::new();
    for (part, key) in [("lines", "table"), ("attachments", "parentTable")] {
        let entries = match &payload[part] {
            Value::Null => continue,
            Value::Array(entries) => entries,
            _ => {
                whole = false;
                continue;
            }
        };
        for entry in entries {
            match entry[key].as_str() {
                Some(table) => others.push(table.to_string()),
                None => whole = false,
            }
            whole &= match &entry["rows"] {
                Value::Null => true,
                Value::Array(rows) => rows.iter().all(Value::is_object),
                _ => false,
            };
        }
    }
    Ok(Document {
        recorded,
        whole,
        root,
        others,
    })
}

/// Whether every value of the header is a column of `table`.
fn header_fits(db: &Connection, payload: &Value, table: &str) -> Result<bool, DataError> {
    let columns = appdata::columns_of(db, table)?;
    Ok(payload["header"].as_object().is_some_and(|header| {
        header
            .keys()
            .all(|key| key == "_archiveRecordId" || columns.contains(key))
    }))
}

/// Whether history proves that a document without a recorded root table holds
/// rows of `app` only. Equal column names are not enough.
fn proved_own(
    db: &Connection,
    past: &Past,
    tables: &[(String, i64)],
    app: &str,
    entity: &str,
    document: &Document,
    payload: &Value,
) -> Result<bool, DataError> {
    let goes = |table: &str| {
        past.only_table_of(table, app)
            && tables
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case(table))
    };
    let Some(root) = past.only_root(entity, app).filter(|root| goes(root)) else {
        return Ok(false);
    };
    Ok(document.others.iter().all(|table| goes(table)) && header_fits(db, payload, root)?)
}

/// Whether the document has a value slot for `field` of `table`, which a restore
/// would then not find.
fn names_field(document: &Document, payload: &Value, table: &str, field: &str) -> bool {
    let has = |row: &Value| row.as_object().is_some_and(|row| row.contains_key(field));
    (document.root.as_deref() == Some(table) && has(&payload["header"]))
        || payload["lines"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|line| line["table"] == table)
            .flat_map(|line| line["rows"].as_array().into_iter().flatten())
            .any(has)
}

/// An archived document is the only copy of the records in it. It goes only when
/// all of them are the app's, and one that stays must remain restorable. Returns
/// the documents that go. One without a recorded root table that may hold rows of
/// the app, but is not proved to hold only those, stays and joins `unproven`. A
/// field that was deleted earlier and that a remaining document names moves from `earlier` to `staying` and holds nothing back.
#[allow(clippy::too_many_arguments)]
fn plan_archive(
    db: &Connection,
    state_dir: &Path,
    registry: &Registry,
    past: &Past,
    app: &str,
    tables: &[(String, i64)],
    // All entities that go, and the ones of them that were deleted earlier.
    (owned_entities, deleted_entities): (&[String], &[String]),
    fields: &[ExtensionField],
    earlier: &mut Vec<ExtensionField>,
    staying: &mut Vec<ExtensionField>,
    blockers: &mut Vec<String>,
    unproven: &mut BTreeSet<String>,
) -> Result<Vec<(String, String)>, DataError> {
    let rows: Vec<(String, String)> = db
        .prepare("SELECT archiveId, entityName FROM FW_ArchiveDocument ORDER BY entityName")
        .and_then(|mut stmt| {
            stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<rusqlite::Result<_>>()
        })
        .map_err(|_| DataError::Internal)?;
    let mine = |table: &str| tables.iter().any(|(name, _)| name == table);
    let mut removable = Vec::new();
    let mut reasons = BTreeSet::new();
    for (id, entity) in rows {
        let entity_mine = owned_entities.contains(&entity);
        // A document of an entity deleted earlier goes only when it can be read and
        // holds rows of the app; otherwise it stays and holds nothing back.
        let deleted = deleted_entities.contains(&entity);
        let today = entity_tables(registry, &entity);
        let Ok(Some(stored)) = archive::read_document(db, state_dir, &id) else {
            if (entity_mine && !deleted)
                || today
                    .iter()
                    .any(|table| mine(table) || fields.iter().any(|field| field.table == *table))
            {
                reasons.insert(format!("An archived document of '{entity}' cannot be read"));
            }
            // It may name a field that was deleted earlier.
            staying.extend(earlier.extract_if(.., |field| today.contains(&field.table)));
            continue;
        };
        let document = document_tables(db, registry, &entity, &stored.payload)?;
        let held: Vec<&str> = document
            .root
            .iter()
            .chain(&document.others)
            .map(String::as_str)
            .collect();
        if !document.recorded
            && document.whole
            && proved_own(db, past, tables, app, &entity, &document, &stored.payload)?
        {
            removable.push((id, entity));
            continue;
        }
        if (entity_mine && !deleted) || held.iter().any(|table| mine(table)) {
            if document.recorded {
                if !held.iter().all(|table| mine(table)) {
                    reasons.insert(format!(
                        "Archived documents of '{entity}' hold records of another app"
                    ));
                    continue;
                }
                if document.whole {
                    removable.push((id, entity));
                    continue;
                }
            }
            // It stays, so like any other it must not lose a field it names.
            unproven.insert(id);
        }
        for field in fields {
            if names_field(&document, &stored.payload, &field.table, &field.field) {
                reasons.insert(format!(
                    "Archived documents of '{entity}' name the field '{}.{}' of this app and could not be restored without it",
                    field.table, field.field
                ));
            }
        }
        staying.extend(earlier.extract_if(.., |field| {
            names_field(&document, &stored.payload, &field.table, &field.field)
        }));
    }
    blockers.extend(reasons);
    Ok(removable)
}

/// Entity names with a number of documents.
type EntityCounts = Vec<(String, i64)>;

/// What the plan says about entities that no metadata describes: the deleted ones
/// of the app that have anything to delete, and the documents that stay without a
/// provable owner: those of entities nothing describes, and the `unproven` ones.
fn leftover_entities(
    db: &Connection,
    past: &Past,
    before: &[Value],
    deleted: &[String],
    removable: &[(String, String)],
    unproven: &BTreeSet<String>,
    app: &str,
) -> rusqlite::Result<(EntityCounts, EntityCounts)> {
    let mut going = Vec::new();
    for entity in deleted {
        let documents = removable.iter().filter(|(_, name)| name == entity).count() as i64;
        let other: i64 = count(
            db,
            "SELECT (SELECT count(*) FROM FW_ArchivePolicy WHERE entityName=?1)
                 + (SELECT count(*) FROM FW_DataJob WHERE entityName=?1)",
            entity,
        )?;
        if documents + other > 0 {
            going.push((entity.clone(), documents));
        }
    }
    let described: BTreeSet<&str> = before
        .iter()
        .filter(|item| text(item, "kind") == "dataEntity")
        .map(|item| text(item, "name"))
        .collect();
    let mut staying = BTreeMap::new();
    let documents: Vec<(String, String)> = db
        .prepare("SELECT archiveId, entityName FROM FW_ArchiveDocument")?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (id, entity) in documents {
        let ownerless =
            !described.contains(entity.as_str()) && !past.entity_of_another(&entity, app);
        if (ownerless || unproven.contains(&id)) && !removable.iter().any(|(gone, _)| *gone == id) {
            *staying.entry(entity).or_insert(0) += 1;
        }
    }
    Ok((going, staying.into_iter().collect()))
}

/// An import or archive run in progress still writes to what would be dropped.
fn running_jobs(
    db: &Connection,
    registry: &Registry,
    tables: &[(String, i64)],
    owned_entities: &[String],
) -> rusqlite::Result<Vec<String>> {
    let mine = |name: &str| tables.iter().any(|(table, _)| table == name);
    let running: Vec<String> = db
        .prepare("SELECT DISTINCT entityName FROM FW_DataJob WHERE status='running' ORDER BY 1")?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(running
        .into_iter()
        .filter(|name| {
            mine(name)
                || owned_entities.contains(name)
                || entity_tables(registry, name)
                    .iter()
                    .any(|table| mine(table))
        })
        .map(|name| format!("An import or archive of '{name}' is running; wait until it ends"))
        .collect())
}

/// Reads what belongs to `app`. `after` is the metadata without the app. Call it
/// inside the removing transaction to rely on the answer.
pub fn plan(
    db: &Connection,
    state_dir: &Path,
    registry: &Registry,
    before: &[Value],
    after: &[Value],
    after_registry: &Registry,
    app: &str,
) -> Result<Plan, DataError> {
    let failed = |_: rusqlite::Error| DataError::Internal;
    let label = registry
        .app(app)
        .and_then(|manifest| manifest.label.clone())
        .unwrap_or_else(|| app.to_string());
    let mut blockers = Vec::new();

    // Tables of the app now, and tables it left behind earlier.
    let mut owned: BTreeSet<String> = appdata::owned_tables(registry, app).into_iter().collect();
    let kept: Vec<(String, String)> = after
        .iter()
        .filter(|item| text(item, "kind") == "table")
        .map(|item| {
            (
                text(item, "name").to_ascii_lowercase(),
                text(item, "app").into(),
            )
        })
        .collect();
    for table in &owned {
        let lower = table.to_ascii_lowercase();
        if let Some((_, other)) = kept.iter().find(|(name, _)| *name == lower) {
            blockers.push(format!("App '{other}' also defines the table '{table}'"));
        }
    }
    let left: Vec<String> = db
        .prepare("SELECT name FROM FW_OrphanTable WHERE app=?1")
        .and_then(|mut stmt| {
            stmt.query_map([app], |row| row.get(0))?
                .collect::<rusqlite::Result<_>>()
        })
        .map_err(failed)?;
    owned.extend(left);
    let mut tables = Vec::new();
    for table in owned {
        let lower = table.to_ascii_lowercase();
        if protected(&table) || kept.iter().any(|(name, _)| *name == lower) {
            continue;
        }
        let records = if table_exists(db, &table).map_err(failed)? {
            appdata::row_count(db, &table)?
        } else {
            0
        };
        tables.push((table, records));
    }

    let past = Past::read(db, before).map_err(failed)?;
    let mut fields = extension_columns(db, &past, before, after_registry, app).map_err(failed)?;
    let mut earlier = Vec::new();
    let mut staying_fields =
        undescribed_columns(db, &past, after, &tables, app, &fields, &mut earlier)
            .map_err(failed)?;
    for reference in appdata::delete_blockers(db, registry, app)? {
        // A reference in a column that goes with the app holds nothing back.
        let dropped = fields
            .iter()
            .any(|item| reference.starts_with(&format!("{}.{} ", item.table, item.field)));
        if !dropped {
            blockers.push(format!("Records of another app refer to it: {reference}"));
        }
    }

    let mut owned_entities = gone(before, after, "dataEntity");
    let deleted = past.deleted_entities(before, app);
    owned_entities.extend(deleted.iter().cloned());
    let mut unproven = BTreeSet::new();
    let documents = plan_archive(
        db,
        state_dir,
        registry,
        &past,
        app,
        &tables,
        (&owned_entities, &deleted),
        &fields,
        &mut earlier,
        &mut staying_fields,
        &mut blockers,
        &mut unproven,
    )?;
    fields.append(&mut earlier);
    let (deleted_entities, staying_documents) =
        leftover_entities(db, &past, before, &deleted, &documents, &unproven, app)
            .map_err(failed)?;
    blockers.extend(running_jobs(db, registry, &tables, &owned_entities).map_err(failed)?);

    let mut attachments = 0;
    for (table, _) in &tables {
        attachments += count(
            db,
            "SELECT count(*) FROM FW_Attachment WHERE parentTable=?1",
            table,
        )
        .map_err(failed)?;
    }
    let mut roles = gone(before, after, "role");
    roles.push(format!("{app}:admin"));
    let accounts = db
        .query_row(
            "SELECT count(*) FROM (
                 SELECT account_id FROM FW_AppAccess WHERE app=?1
                 UNION SELECT account_id FROM FW_UserRole
                     WHERE role IN (SELECT value FROM json_each(?2)))",
            params![app, serde_json::json!(roles).to_string()],
            |row| row.get(0),
        )
        .map_err(failed)?;

    Ok(Plan {
        code: code_mentions(after, &tables),
        app: app.to_string(),
        label,
        tables,
        attachments,
        accounts,
        blockers,
        fields,
        deleted_entities,
        staying_fields,
        staying_documents,
        entities: owned_entities,
        documents: documents.into_iter().map(|(id, _)| id).collect(),
        views: gone(before, after, "view"),
        functions: gone(before, after, "function"),
        menus: gone(before, after, "menu"),
    })
}

/// Deletes the app's rows and tables inside the caller's transaction. Grants,
/// roles, AI settings and history of the app go with the metadata commit, and
/// audit rows stay. Attachment files are retired as for any removed attachment.
pub fn purge(
    db: &Connection,
    state_dir: &Path,
    plan: &Plan,
    now: i64,
) -> rusqlite::Result<Removed> {
    let app = plan.app.as_str();
    let mut removed = Removed::default();

    // History is immutable to everything else; the rule is put back below.
    let keep: Option<String> = db
        .query_row(
            "SELECT sql FROM sqlite_schema WHERE type='trigger' AND name='FW_RecordHistory_keep_delete'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    db.execute_batch("DROP TRIGGER IF EXISTS FW_RecordHistory_keep_delete")?;

    // Entities and tables are both names an import or archive job is filed under.
    let mut jobs: BTreeSet<&str> = plan.entities.iter().map(String::as_str).collect();
    jobs.extend(plan.tables.iter().map(|(name, _)| name.as_str()));
    for name in jobs {
        let paths: Vec<(Option<String>, Option<String>)> = db
            .prepare("SELECT inputPath, resultPath FROM FW_DataJob WHERE entityName=?1")?
            .query_map([name], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let jobs_dir = state_dir.join("jobs");
        removed.files.extend(
            paths
                .into_iter()
                .flat_map(|(input, result)| [input, result])
                .flatten()
                .map(PathBuf::from)
                .filter(|path| path.starts_with(&jobs_dir)),
        );
        db.execute("DELETE FROM FW_DataJob WHERE entityName=?1", [name])?;
    }

    // Archived documents of the app's records. The plan refused mixed ones.
    for id in &plan.documents {
        let path: String = db.query_row(
            "SELECT payloadPath FROM FW_ArchiveDocument WHERE archiveId=?1",
            [id],
            |row| row.get(0),
        )?;
        let blobs: Vec<String> = db
            .prepare("SELECT sha256 FROM FW_ArchiveBlobRef WHERE archiveId=?1")?
            .query_map([id], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        db.execute("DELETE FROM FW_ArchiveBlobRef WHERE archiveId=?1", [id])?;
        db.execute("DELETE FROM FW_ArchiveDocument WHERE archiveId=?1", [id])?;
        for sha in blobs {
            // The archive keeps its own copy, needed while any document names it.
            let others: i64 = db.query_row(
                "SELECT count(*) FROM FW_ArchiveBlobRef WHERE sha256=?1",
                [&sha],
                |row| row.get(0),
            )?;
            if others == 0 {
                removed.files.push(files::blob_path(
                    &archive::root(state_dir).join("blobs"),
                    &sha,
                ));
            }
            if !files::blob_referenced(db, &sha) {
                db.execute(
                    "INSERT OR REPLACE INTO FW_BlobRetired(sha256, retiredAt) VALUES(?1, ?2)",
                    params![sha, now],
                )?;
            }
        }
        if Path::new(&path)
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
        {
            removed.files.push(archive::root(state_dir).join(path));
        }
    }
    for entity in &plan.entities {
        db.execute("DELETE FROM FW_ArchivePolicy WHERE entityName=?1", [entity])?;
    }

    for (table, records) in &plan.tables {
        let attachments: Vec<String> = db
            .prepare("SELECT attachmentId FROM FW_Attachment WHERE parentTable=?1")?
            .query_map([table], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for id in attachments {
            files::remove_row(db, &id, now).map_err(|_| rusqlite::Error::ExecuteReturnedResults)?;
        }
        for sql in [
            "DELETE FROM FW_RecordHistory WHERE tableName=?1",
            "DELETE FROM FW_RecordDraft WHERE tableName=?1",
            "DELETE FROM FW_SavedFilter WHERE tableName=?1",
            "DELETE FROM FW_ManagedIndex WHERE tableName=?1",
            "DELETE FROM FW_FunctionSecretField WHERE table_name=?1",
            "DELETE FROM FW_OrphanTable WHERE name=?1",
        ] {
            db.execute(sql, [table])?;
        }
        db.execute_batch(&format!(
            "DROP TABLE IF EXISTS \"{}\"",
            safe_ident(table).map_err(|_| rusqlite::Error::InvalidParameterName(table.clone()))?
        ))?;
        removed.tables.push((table.clone(), *records));
    }
    if let Some(sql) = keep {
        db.execute_batch(&sql)?;
    }

    for ExtensionField {
        table,
        field: column,
        ..
    } in &plan.fields
    {
        let (Ok(table), Ok(column)) = (safe_ident(table), safe_ident(column)) else {
            return Err(rusqlite::Error::InvalidParameterName(column.clone()));
        };
        let indexes: Vec<String> = db
            .prepare(
                "SELECT i.name FROM pragma_index_list(?1) i
                 WHERE i.origin='c' AND EXISTS
                     (SELECT 1 FROM pragma_index_info(i.name) c WHERE c.name=?2)",
            )?
            .query_map([table, column], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for index in indexes {
            db.execute(
                "DELETE FROM FW_ManagedIndex WHERE tableName=?1 AND indexName=?2",
                params![table, index],
            )?;
            db.execute_batch(&format!("DROP INDEX \"{}\"", index.replace('"', "\"\"")))?;
        }
        db.execute_batch(&format!("ALTER TABLE \"{table}\" DROP COLUMN \"{column}\""))?;
    }

    db.execute("DELETE FROM FW_RecordDraft WHERE app=?1", [app])?;
    db.execute("DELETE FROM FW_SavedFilter WHERE app=?1", [app])?;
    // The licence goes; its sequence stays, so an older one is still refused when
    // the app is imported again.
    db.execute("UPDATE FW_ModelLicense SET json='' WHERE app=?1", [app])?;
    db.execute(
        "DELETE FROM FW_DataPreview WHERE kind='app-data' AND scope=?1",
        [app],
    )?;
    for menu in &plan.menus {
        db.execute("DELETE FROM FW_NavigationItem WHERE menu_name=?1", [menu])?;
    }
    // A token keeps its other views or functions; one left with none is revoked.
    for (tokens, scope, column, names) in [
        ("FW_ViewToken", "FW_ViewTokenScope", "viewName", &plan.views),
        (
            "FW_FunctionToken",
            "FW_FunctionTokenScope",
            "functionName",
            &plan.functions,
        ),
    ] {
        for name in names {
            let ids: Vec<i64> = db
                .prepare(&format!("SELECT tokenId FROM {scope} WHERE {column}=?1"))?
                .query_map([name], |row| row.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            db.execute(&format!("DELETE FROM {scope} WHERE {column}=?1"), [name])?;
            for id in ids {
                db.execute(
                    &format!(
                        "UPDATE {tokens} SET revokedAt=?2 WHERE id=?1 AND revokedAt IS NULL
                         AND NOT EXISTS (SELECT 1 FROM {scope} WHERE tokenId=?1)"
                    ),
                    params![id, now],
                )?;
            }
        }
    }
    Ok(removed)
}

/// Deletes the files of a committed removal. Returns a line for the log for each
/// one that stays, with its name only.
pub fn delete_files(paths: &[PathBuf]) -> Vec<String> {
    paths
        .iter()
        .filter_map(|path| match std::fs::remove_file(path) {
            Err(error) if error.kind() != ErrorKind::NotFound => Some(format!(
                "Formalys: a file of a removed application could not be deleted: {} ({})",
                path.file_name().unwrap_or_default().to_string_lossy(),
                error.kind()
            )),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_file_that_stays_is_reported_without_its_path() {
        let dir = std::env::temp_dir().join(format!(
            "formalys-unlink-{:032x}",
            getrandom::u64().unwrap()
        ));
        // A directory cannot be unlinked as a file.
        std::fs::create_dir_all(dir.join("stays")).unwrap();
        let lines = super::delete_files(&[dir.join("stays"), dir.join("gone")]);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains("stays"), "{lines:?}");
        assert!(!lines[0].contains("formalys-unlink"), "{lines:?}");
    }
}
