//! Saved views: a named search, sort and value filter stored per app.
//! The wire names fields by position; storage names them by durable field ID, so a
//! view can never drift to another field. Queries are checked with the same `Sort`
//! and `Filter` rules as the record list.
use super::{
    db::{Error, Result},
    form::Form,
    records::{Access, FORBIDDEN, Filter, Match, Sort, searchable},
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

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
/// A query as requests and responses carry it.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Query {
    q: String,
    sort: SortIn,
    filter: Option<FilterIn>,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct StoredSort {
    /// `"id"` for the record id, otherwise a field ID.
    by: String,
    dir: String,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct StoredFilter {
    field: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    value: Option<Operand>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    blank: Option<bool>,
}
/// What is stored in `saved_views.query`.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Stored {
    q: String,
    sort: StoredSort,
    filter: Option<StoredFilter>,
}
/// No field has this ID.
const LOST: &str = "";
/// The position sent for a field the form no longer has. No request accepts it.
const GONE: i64 = -1;

impl Query {
    /// Replace positions in `form` with field IDs.
    fn stored(self, form: Option<&Form>) -> Stored {
        let id = |index: i64| {
            usize::try_from(index)
                .ok()
                .and_then(|i| form?.fields.get(i)?.id.clone())
                .unwrap_or_else(|| LOST.to_string())
        };
        Stored {
            q: self.q,
            sort: StoredSort {
                by: match self.sort.by {
                    By::Id(t) if t == "id" => t,
                    By::Id(_) => LOST.to_string(),
                    By::Index(i) => id(i),
                },
                dir: self.sort.dir,
            },
            filter: self.filter.map(|f| StoredFilter {
                field: id(f.field),
                value: f.value,
                blank: f.blank,
            }),
        }
    }
}

impl Stored {
    /// Replace field IDs with their positions in `form`.
    fn wire(self, form: &Form) -> Query {
        let index = |id: &str| {
            form.fields
                .iter()
                .position(|f| f.id.as_deref() == Some(id))
                .and_then(|i| i64::try_from(i).ok())
                .unwrap_or(GONE)
        };
        Query {
            q: self.q,
            sort: SortIn {
                by: match self.sort.by.as_str() {
                    "id" => By::Id(self.sort.by),
                    other => By::Index(index(other)),
                },
                dir: self.sort.dir,
            },
            filter: self.filter.map(|f| FilterIn {
                field: index(&f.field),
                value: f.value,
                blank: f.blank,
            }),
        }
    }
}

/// The readable saved queries of the app.
fn saved(db: &Connection, app: &str) -> Result<Vec<Stored>> {
    let queries = db
        .prepare("SELECT query FROM saved_views WHERE app=?")?
        .query_map([app], |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    Ok(queries
        .iter()
        .filter_map(|query| serde_json::from_str::<Stored>(query).ok())
        .collect())
}

/// How many saved views of the app sort or filter by each field ID.
pub(super) fn referenced(db: &Connection, app: &str) -> Result<HashMap<String, i64>> {
    let mut views = HashMap::new();
    for query in saved(db, app)? {
        // A view that sorts and filters by one field counts once.
        let fields: HashSet<String> = [Some(query.sort.by), query.filter.map(|f| f.field)]
            .into_iter()
            .flatten()
            .collect();
        for field in fields {
            *views.entry(field).or_insert(0) += 1;
        }
    }
    Ok(views)
}

/// How many saved views of the app filter by each (field ID, option) pair.
pub(super) fn filtered(db: &Connection, app: &str) -> Result<HashMap<(String, String), i64>> {
    let mut views = HashMap::new();
    for filter in saved(db, app)?.into_iter().filter_map(|query| query.filter) {
        if let Some(Operand::Text(option)) = filter.value {
            *views.entry((filter.field, option)).or_insert(0) += 1;
        }
    }
    Ok(views)
}

/// Rewrite a schema 6 positional query against the form it was saved under.
/// `None` leaves an unreadable query as it is: it already lists as invalid.
pub(super) fn upgrade(query: &str, saved_against: Option<&Form>) -> Option<String> {
    let query = serde_json::from_str::<Query>(query).ok()?;
    Some(json!(query.stored(saved_against)).to_string())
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
        revision: Option<i64>,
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
                let (q, sort, filter, valid) = match serde_json::from_str::<Stored>(&query) {
                    Ok(stored) => {
                        let query = stored.wire(form);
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
                revision,
                q,
                sort,
                filter,
            } => {
                if revision.is_some_and(|revision| revision != form.revision) {
                    return Err(Error(409, "form changed, reload before saving a view"));
                }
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
                        json!(query.stored(Some(form))).to_string(),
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
