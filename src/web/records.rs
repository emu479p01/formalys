use super::{
    db::{Error, Result},
    form::Form,
    transfer::Import,
    validation,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Page {
    page: Option<u32>,
    q: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields, tag = "op", rename_all = "lowercase")]
enum Change {
    Create {
        revision: i64,
        values: Vec<Value>,
    },
    Update {
        id: i64,
        version: i64,
        revision: i64,
        values: Vec<Value>,
    },
    Delete {
        id: i64,
        version: i64,
        revision: i64,
    },
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Grant {
    user: String,
    editor: bool,
}

pub enum Request {
    List(Page),
    Change(Vec<u8>),
    Members,
    Grant(Vec<u8>),
    Catalog,
    SaveCatalog(Vec<u8>),
    Export,
    Import(Vec<u8>),
}
pub struct Access<'a> {
    pub app: &'a str,
    pub user: &'a str,
    pub admin: bool,
    pub design: bool,
    pub dev: bool,
    pub write: bool,
}
pub(super) const FORBIDDEN: Error = Error(403, "permission denied");
const STALE: Error = Error(409, "record or form changed, refresh before retrying");

impl Access<'_> {
    pub fn run(&self, db: &Connection, form: &Form, request: Request) -> Result<Value> {
        let mut action = "record.change";
        let mut target = None;
        let result = match request {
            Request::List(page) => return self.list(db, form, page),
            Request::Catalog => return self.catalog(db),
            Request::Export => return self.export(db, form),
            Request::SaveCatalog(bytes) => {
                action = "catalog.save";
                self.save_catalog(db, &bytes)
            }
            Request::Import(bytes) => {
                let import = serde_json::from_slice::<Import>(&bytes);
                action = match &import {
                    Ok(i) if i.token.is_none() => "import.preview",
                    _ => "record.import",
                };
                match import {
                    _ if !self.write => Err(FORBIDDEN),
                    Ok(import) => self.import(db, form, import),
                    Err(_) => Err(Error(422, "invalid import request")),
                }
            }
            Request::Members if self.admin => return self.members(db),
            Request::Members => {
                action = "members.read";
                Err(FORBIDDEN)
            }
            Request::Grant(bytes) => {
                action = "member.change";
                let grant = serde_json::from_slice::<Grant>(&bytes);
                if let Ok(g) = &grant
                    && formalys::validate_identifier(&g.user).is_ok()
                {
                    target = Some(g.user.clone());
                    action = if g.editor {
                        "member.grant"
                    } else {
                        "member.revoke"
                    };
                }
                match grant {
                    _ if !self.admin || !self.dev => Err(FORBIDDEN),
                    Ok(g) if target.is_some() && g.user != self.user => {
                        let count = db.execute(
                            "UPDATE principals SET editor=? WHERE user=? AND app=?
                            AND role='viewer' AND app_admin=0",
                            params![g.editor, g.user, self.app],
                        )?;
                        if count == 1 {
                            Ok(json!({"ok":true}))
                        } else {
                            Err(FORBIDDEN)
                        }
                    }
                    Ok(_) => Err(FORBIDDEN),
                    Err(_) => Err(Error(422, "expected user and editor flag")),
                }
            }
            Request::Change(bytes) => {
                if !self.write {
                    Err(FORBIDDEN)
                } else {
                    match serde_json::from_slice::<Change>(&bytes) {
                        Err(_) => Err(Error(422, "invalid record request")),
                        Ok(change) => {
                            match &change {
                                Change::Create { .. } => action = "record.create",
                                Change::Update { id, .. } => {
                                    action = "record.update";
                                    target = Some(id.to_string())
                                }
                                Change::Delete { id, .. } => {
                                    action = "record.delete";
                                    target = Some(id.to_string())
                                }
                            }
                            let outcome = self.change(db, form, change);
                            if let Ok(v) = &outcome {
                                target = Some(v["id"].to_string())
                            }
                            outcome
                        }
                    }
                }
            }
        };
        // The caller commits domain denials, but rolls back storage and audit failures.
        if matches!(&result, Err(Error(500.., _))) {
            return result;
        }
        db.execute(
            "INSERT INTO events(app,user,action,revision,ok,target) VALUES(?,?,?,?,?,?)",
            params![
                self.app,
                self.user,
                action,
                form.revision,
                result.is_ok(),
                target
            ],
        )?;
        result
    }
    fn change(&self, db: &Connection, form: &Form, change: Change) -> Result<Value> {
        let (revision, existing, values) = match change {
            Change::Create { revision, values } => (revision, None, Some(values)),
            Change::Update {
                id,
                version,
                revision,
                values,
            } => (revision, Some((id, version)), Some(values)),
            Change::Delete {
                id,
                version,
                revision,
            } => (revision, Some((id, version)), None),
        };
        if revision != form.revision {
            return Err(STALE);
        }
        if let Some((id, version)) = existing {
            let current: i64 = db
                .query_row(
                    "SELECT version FROM records WHERE app=? AND id=?",
                    params![self.app, id],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or(Error(404, "record not found"))?;
            if version != current {
                return Err(STALE);
            }
        }
        let (id, version) = if let Some(values) = values {
            if !validation::valid(form, &values) {
                return Err(Error(422, "check field types, lengths and required values"));
            }
            for i in form.references() {
                if let Some(target) = values[i].as_i64()
                    && !db.query_row(
                        "SELECT EXISTS(SELECT 1 FROM records WHERE app=? AND id=?)",
                        params![self.app, target],
                        |r| r.get::<_, bool>(0),
                    )?
                {
                    return Err(Error(422, "referenced record not found"));
                }
            }
            let body = json!(values).to_string();
            if let Some((id, version)) = existing {
                db.execute("UPDATE records SET body=?,version=version+1,form_revision=? WHERE app=? AND id=?",params![body,revision,self.app,id])?;
                (id, version + 1)
            } else {
                db.execute(
                    "INSERT INTO records(app,version,form_revision,body) VALUES(?,1,?,?)",
                    params![self.app, revision, body],
                )?;
                (db.last_insert_rowid(), 1)
            }
        } else {
            let (id, version) = existing.ok_or(Error(422, "missing record"))?;
            // A record may go while it only references itself.
            for i in form.references() {
                if db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM records
                    WHERE app=?1 AND id<>?2 AND json_extract(body,?3)=?2)",
                    params![self.app, id, format!("$[{i}]")],
                    |r| r.get::<_, bool>(0),
                )? {
                    return Err(Error(409, "record is referenced by another record"));
                }
            }
            db.execute(
                "DELETE FROM records WHERE app=? AND id=?",
                params![self.app, id],
            )?;
            (id, version)
        };
        Ok(json!({"ok":true,"id":id,"version":version}))
    }
    fn list(&self, db: &Connection, form: &Form, p: Page) -> Result<Value> {
        let page = p.page.unwrap_or(1);
        let q = p.q.unwrap_or_default();
        if page == 0 || q.chars().count() > 100 || q.chars().any(char::is_control) {
            return Err(Error(422, "invalid page or search"));
        }
        let filter = "FROM records WHERE app=?1 AND (?2='' OR EXISTS(
            SELECT 1 FROM json_each(records.body)
            WHERE instr(lower(CASE type WHEN 'true' THEN 'true' WHEN 'false' THEN 'false'
                ELSE CAST(value AS TEXT) END),lower(?2))>0))";
        let total: i64 = db.query_row(
            &format!("SELECT count(*) {filter}"),
            params![self.app, q],
            |r| r.get(0),
        )?;
        let mut stmt = db.prepare(&format!(
            "SELECT id,version,body {filter} ORDER BY id DESC LIMIT 20 OFFSET ?3"
        ))?;
        let mut rows = stmt.query(params![self.app, q, i64::from(page - 1) * 20])?;
        let mut records = Vec::new();
        while let Some(row) = rows.next()? {
            let values: Vec<Value> = serde_json::from_str(&row.get::<_, String>(2)?)
                .map_err(|_| Error(500, "invalid stored record"))?;
            records.push(
                json!({"id":row.get::<_,i64>(0)?,"version":row.get::<_,i64>(1)?,"values":values}),
            );
        }
        Ok(
            json!({"records":records,"page":page,"total":total,"revision":form.revision,"can_write":self.write}),
        )
    }
    fn members(&self, db: &Connection) -> Result<Value> {
        let mut stmt=db.prepare("SELECT user,CASE WHEN app_admin THEN 'app-admin' ELSE role END,editor FROM principals WHERE app=? ORDER BY user")?;
        let members=stmt.query_map([self.app],|r| Ok(json!({"user":r.get::<_,String>(0)?,"role":r.get::<_,String>(1)?,"editor":r.get::<_,bool>(2)?})))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(json!({"members":members,"manageable":self.dev}))
    }
}
