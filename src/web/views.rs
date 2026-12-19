//! Saved views: a named search, sort and value filter stored per app.
//! Stored queries are checked with the same `Sort` and `Filter` rules as the record list.
use super::{
    db::{Error, Result},
    form::Form,
    records::{Access, FORBIDDEN, Filter, Match, Sort, searchable},
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const MAX_VIEWS: i64 = 20;

#[derive(Deserialize, Serialize)]
#[serde(untagged)]
enum By {
    Index(i64),
    Id(String),
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SortIn {
    by: By,
    dir: String,
}
#[derive(Deserialize, Serialize)]
#[serde(untagged)]
enum Operand {
    Flag(bool),
    Text(String),
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct FilterIn {
    field: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    value: Option<Operand>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    blank: Option<bool>,
}
/// What is stored in `saved_views.query`.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Query {
    q: String,
    sort: SortIn,
    filter: Option<FilterIn>,
}
impl Query {
    /// The 0.11 sort and 0.12 filter rules, against the given form.
    fn check(&self, form: &Form) -> Result<()> {
        if !searchable(&self.q) {
            return Err(Error(422, "invalid search"));
        }
        let by = match &self.sort.by {
            By::Id(t) if t == "id" => "id".to_string(),
            By::Index(i) => i.to_string(),
            By::Id(_) => return Err(Error(422, "invalid sort")),
        };
        Sort::parse(form, Some(&by), Some(&self.sort.dir))?;
        let Some(f) = &self.filter else {
            return Ok(());
        };
        let bad = Error(422, "invalid filter");
        let (value, blank) = match (&f.value, f.blank) {
            (Some(Operand::Text(v)), None) => (Some(v.clone()), None),
            (Some(Operand::Flag(b)), None) => (Some(b.to_string()), None),
            (None, Some(true)) => (None, Some("true")),
            _ => return Err(bad),
        };
        let parsed =
            Filter::parse(form, Some(&f.field.to_string()), value.as_deref(), blank)?.ok_or(bad)?;
        // The URL form cannot tell text from a flag; a stored value must match the field.
        let typed = matches!(
            (&parsed.by, &f.value),
            (Match::Text(_), Some(Operand::Text(_)))
                | (Match::Bool(_), Some(Operand::Flag(_)))
                | (Match::Blank, None)
        );
        typed.then_some(()).ok_or(Error(422, "invalid filter"))
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields, tag = "op", rename_all = "lowercase")]
enum Change {
    Create {
        name: String,
        q: String,
        sort: SortIn,
        filter: Option<FilterIn>,
    },
    Delete {
        id: i64,
    },
}
fn valid_name(name: &str) -> bool {
    name.trim() == name
        && (1..=60).contains(&name.chars().count())
        && !name.chars().any(char::is_control)
}

impl Access<'_> {
    pub(super) fn views(&self, db: &Connection, form: &Form) -> Result<Value> {
        let mut stmt = db.prepare("SELECT id,name,query,revision FROM saved_views WHERE app=?")?;
        let mut rows = stmt
            .query_map([self.app], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows.sort_by_key(|(id, name, ..)| (name.to_lowercase(), *id));
        let views = rows
            .into_iter()
            .map(|(id, name, query, revision)| {
                let (q, sort, filter, valid) = match serde_json::from_str::<Query>(&query) {
                    Ok(query) => {
                        let valid = query.check(form).is_ok();
                        (
                            json!(query.q),
                            json!(query.sort),
                            json!(query.filter),
                            valid,
                        )
                    }
                    Err(_) => (
                        json!(""),
                        json!({"by":"id","dir":"desc"}),
                        Value::Null,
                        false,
                    ),
                };
                json!({"id":id,"name":name,"q":q,"sort":sort,"filter":filter,
                    "revision":revision,"valid":valid})
            })
            .collect::<Vec<_>>();
        Ok(json!({"views":views}))
    }

    /// Audited as `view.create` or `view.delete`; the target is the view id, never its content.
    pub(super) fn change_view(
        &self,
        db: &Connection,
        form: &Form,
        bytes: &[u8],
        action: &mut &'static str,
        target: &mut Option<String>,
    ) -> Result<Value> {
        let change = match bytes.trim_ascii_start().first() {
            Some(b'{') => serde_json::from_slice::<Change>(bytes).ok(),
            _ => None,
        };
        // The refusal of a request that does not parse still names its operation when it can.
        *action = match serde_json::from_slice::<Value>(bytes)
            .ok()
            .and_then(|v| v["op"].as_str().map(str::to_owned))
            .as_deref()
        {
            Some("create") => "view.create",
            Some("delete") => "view.delete",
            _ => "view.change",
        };
        if let Some(Change::Delete { id }) = &change {
            *target = Some(id.to_string());
        }
        if !(self.design && self.dev) {
            return Err(FORBIDDEN);
        }
        match change.ok_or(Error(422, "invalid view request"))? {
            Change::Create {
                name,
                q,
                sort,
                filter,
            } => {
                if !valid_name(&name) {
                    return Err(Error(422, "invalid view name"));
                }
                let query = Query { q, sort, filter };
                query.check(form)?;
                let mut stmt = db.prepare("SELECT name FROM saved_views WHERE app=?")?;
                let names = stmt
                    .query_map([self.app], |r| r.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                let lower = name.to_lowercase();
                if names.iter().any(|n| n.to_lowercase() == lower) {
                    return Err(Error(409, "view name already exists"));
                }
                if names.len() as i64 >= MAX_VIEWS {
                    return Err(Error(409, "too many views"));
                }
                db.execute(
                    "INSERT INTO saved_views(app,name,query,revision,user) VALUES(?,?,?,?,?)",
                    params![
                        self.app,
                        name,
                        json!(query).to_string(),
                        form.revision,
                        self.user
                    ],
                )?;
                let id = db.last_insert_rowid();
                *target = Some(id.to_string());
                Ok(json!({"ok":true,"id":id}))
            }
            Change::Delete { id } => {
                let found = db
                    .query_row(
                        "SELECT 1 FROM saved_views WHERE app=? AND id=?",
                        params![self.app, id],
                        |_| Ok(()),
                    )
                    .optional()?;
                if found.is_none() {
                    return Err(Error(404, "view not found"));
                }
                db.execute(
                    "DELETE FROM saved_views WHERE app=? AND id=?",
                    params![self.app, id],
                )?;
                Ok(json!({"ok":true}))
            }
        }
    }
}
