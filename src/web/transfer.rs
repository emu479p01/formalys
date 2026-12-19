use super::{
    db::{Error, Result, digest, random},
    fields,
    form::{Field, Form},
    records::{Access, FORBIDDEN},
    validation,
};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

const FORMAT: &str = "formalys.records.v1";
const MAX_ROWS: usize = 100;
/// Leaves room for the request envelope inside the 32 KiB body limit.
const MAX_BYTES: usize = 24_000;
const PREVIEW_SECONDS: i64 = 600;

/// Record data only: no accounts, keys or grants. Field IDs are local to one
/// database, so the portable package describes fields without them.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Package {
    format: String,
    app: String,
    fields: Vec<Field>,
    rows: Vec<Row>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    id: i64,
    values: Vec<Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Import {
    package: Package,
    pub token: Option<String>,
}

fn serialized(package: &Package) -> Result<String> {
    serde_json::to_string(package).map_err(|_| Error(500, "could not encode package"))
}

/// Check the whole batch before anything is written. Rows are positional, so the
/// ordered definitions must be equal; IDs from another database do not count.
fn valid(package: &Package, app: &str, form: &Form) -> bool {
    if package.format != FORMAT
        || package.app != app
        || !fields::same_definitions(&package.fields, &form.fields)
        || package.rows.len() > MAX_ROWS
    {
        return false;
    }
    let mut ids = HashSet::new();
    package
        .rows
        .iter()
        .all(|row| row.id > 0 && ids.insert(row.id))
        && package.rows.iter().all(|row| {
            validation::valid(form, &row.values)
                && form.references().all(|i| {
                    row.values[i].is_null()
                        || row.values[i].as_i64().is_some_and(|id| ids.contains(&id))
                })
        })
}

impl Access<'_> {
    pub(super) fn export(&self, db: &Connection, form: &Form) -> Result<Value> {
        let mut stmt = db.prepare("SELECT id,body FROM records WHERE app=? ORDER BY id LIMIT ?")?;
        let mut found = stmt.query(params![self.app, MAX_ROWS as i64 + 1])?;
        let mut rows = Vec::new();
        while let Some(row) = found.next()? {
            let values = fields::project(form, &row.get::<_, String>(1)?)?;
            rows.push(Row {
                id: row.get(0)?,
                values,
            });
        }
        if rows.len() > MAX_ROWS {
            return Err(Error(413, "export is limited to 100 records"));
        }
        let package = Package {
            format: FORMAT.to_owned(),
            app: self.app.to_owned(),
            fields: fields::public(&form.fields),
            rows,
        };
        if serialized(&package)?.len() > MAX_BYTES {
            return Err(Error(413, "export is larger than 24000 bytes"));
        }
        Ok(json!(package))
    }

    /// Without a token this previews the batch, with one it applies that preview once.
    pub(super) fn import(&self, db: &Connection, form: &Form, import: Import) -> Result<Value> {
        if !self.write {
            return Err(FORBIDDEN);
        }
        let Import { package, token } = import;
        let body = serialized(&package)?;
        if let Some(token) = &token {
            let consumed = db.execute(
                "DELETE FROM import_previews WHERE user=? AND token=? AND app=? AND package=?
                AND revision=? AND expires>unixepoch()",
                params![
                    self.user,
                    digest(token),
                    self.app,
                    digest(&body),
                    form.revision
                ],
            )?;
            if consumed != 1 {
                return Err(Error(409, "preview expired or changed, preview again"));
            }
        }
        if body.len() > MAX_BYTES || !valid(&package, self.app, form) {
            return Err(Error(422, "package does not match this app and form"));
        }
        let count = package.rows.len();
        if token.is_none() {
            let token = random()?;
            db.execute(
                "INSERT OR REPLACE INTO import_previews VALUES(?,?,?,?,?,unixepoch()+?)",
                params![
                    self.user,
                    digest(&token),
                    self.app,
                    digest(&body),
                    form.revision,
                    PREVIEW_SECONDS
                ],
            )?;
            return Ok(json!({"token":token,"count":count}));
        }
        self.append(db, form, package.rows)?;
        Ok(json!({"ok":true,"count":count}))
    }

    /// Two passes so references may point forwards, backwards or at their own row.
    fn append(&self, db: &Connection, form: &Form, rows: Vec<Row>) -> Result<()> {
        let mut ids = HashMap::new();
        for row in &rows {
            db.execute(
                "INSERT INTO records(app,version,form_revision,body) VALUES(?,1,?,?)",
                params![self.app, form.revision, fields::keyed(form, &row.values)],
            )?;
            ids.insert(row.id, db.last_insert_rowid());
        }
        for mut row in rows {
            let new_id = ids[&row.id];
            for i in form.references() {
                if let Some(old) = row.values[i].as_i64() {
                    row.values[i] = json!(ids[&old]);
                }
            }
            db.execute(
                "UPDATE records SET body=? WHERE app=? AND id=?",
                params![fields::keyed(form, &row.values), self.app, new_id],
            )?;
        }
        Ok(())
    }
}
