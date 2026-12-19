use super::{
    db::{Error, Result},
    form::Form,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};

const PAGE: usize = 20;
const BAD_QUERY: Error = Error(422, "invalid query");

/// Either one page of snapshots or one historical form, never both.
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Query {
    page: Option<u32>,
    revision: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Restore {
    /// The current revision the caller has seen.
    pub revision: i64,
    /// The snapshot to bring back.
    pub source: i64,
}

impl Restore {
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        // serde would also accept a struct written as an array.
        if bytes.trim_ascii_start().first() != Some(&b'{') {
            return None;
        }
        serde_json::from_slice::<Self>(bytes)
            .ok()
            .filter(|r| r.revision > 0 && r.source > 0)
    }
}

pub fn snapshot(
    db: &Connection,
    app: &str,
    form: &Form,
    user: Option<&str>,
    restored_from: Option<i64>,
) -> Result<()> {
    db.execute(
        "INSERT INTO form_history(app,revision,body,user,restored_from) VALUES(?,?,?,?,?)",
        params![
            app,
            form.revision,
            json!(form).to_string(),
            user,
            restored_from
        ],
    )?;
    Ok(())
}

fn load(db: &Connection, app: &str, revision: i64) -> Result<Form> {
    let body: String = db
        .query_row(
            "SELECT body FROM form_history WHERE app=? AND revision=?",
            params![app, revision],
            |r| r.get(0),
        )
        .optional()?
        .ok_or(Error(404, "revision not found"))?;
    serde_json::from_str(&body).map_err(|_| Error(500, "invalid stored form"))
}

pub fn read(db: &Connection, app: &str, query: Query) -> Result<Value> {
    let page = match (query.page, query.revision) {
        (None, Some(revision)) if revision > 0 => return Ok(json!(load(db, app, revision)?)),
        (page, None) => page.unwrap_or(1),
        _ => return Err(BAD_QUERY),
    };
    if page == 0 {
        return Err(BAD_QUERY);
    }
    let mut stmt = db.prepare(
        "SELECT revision,json_extract(body,'$.title'),user,at,restored_from FROM form_history
        WHERE app=? ORDER BY revision DESC LIMIT ? OFFSET ?",
    )?;
    // One row beyond the page tells whether another page follows.
    let mut items = stmt
        .query_map(
            params![app, PAGE as i64 + 1, i64::from(page - 1) * PAGE as i64],
            |r| {
                Ok(
                    json!({"revision":r.get::<_,i64>(0)?,"title":r.get::<_,String>(1)?,
                    "user":r.get::<_,Option<String>>(2)?,"at":r.get::<_,i64>(3)?,
                    "restored_from":r.get::<_,Option<i64>>(4)?}),
                )
            },
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let more = items.len() > PAGE;
    items.truncate(PAGE);
    Ok(json!({"page":page,"more":more,"items":items}))
}

/// The form a restore would publish, still carrying the current revision.
pub fn restored(db: &Connection, app: &str, current: &Form, request: &Restore) -> Result<Form> {
    if request.revision != current.revision {
        return Err(Error(409, "form changed, reload before restoring"));
    }
    if request.source == current.revision {
        return Err(Error(409, "that revision is already current"));
    }
    let mut form = load(db, app, request.source)?;
    form.revision = current.revision;
    if !form.valid() {
        return Err(Error(422, "that revision is no longer a valid form"));
    }
    Ok(form)
}
