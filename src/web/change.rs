//! Moving one app to a version of its core: the form it would publish, the impact
//! report, and what such a move would strand. Shared by the operator commands and
//! the designer's read-only review. Nothing here writes.
use super::{
    db::{self, Error, Result},
    fields,
    form::{Field, Form},
    layers::{self, Clash, Stack},
    views,
};
use rusqlite::{Connection, params};
use serde::Deserialize;
use serde_json::{Value, json};

const UNKNOWN_VERSION: Error = Error(404, "unknown core version");

/// What applying one core version to an app would publish.
pub struct Change {
    pub current: Form,
    pub next: Form,
    /// The core version the app is bound to, 0 when unbound.
    pub from: i64,
    pub records: i64,
    pub stack: Stack,
}

/// Compose the app's form on `version` of `name`, in any direction. The app's
/// overlays are kept; a version they do not fit is refused.
pub fn compose(db: &Connection, app: &str, name: &str, version: i64) -> Result<Change> {
    let current = db::load(db, app)?;
    let bound = layers::load(db, app)?;
    let from = match &bound {
        Some(stack) if stack.core.core != name => {
            return Err(Error(409, "app is bound to a different core"));
        }
        Some(stack) => stack.core.version,
        None => 0,
    };
    let core = layers::core(db, name, version)?.ok_or(UNKNOWN_VERSION)?;
    let stack = match bound {
        Some(mut stack) => {
            stack.core = core;
            stack
        }
        None => {
            let mut stack = Stack::new(core);
            stack.adopt(&current);
            stack
        }
    };
    let next = stack.effective(&current).map_err(|clash: Clash| {
        eprintln!("{}: {}", clash.reason, clash.detail);
        Error::from(clash)
    })?;
    let records: i64 = db.query_row("SELECT count(*) FROM records WHERE app=?", [app], |r| {
        r.get(0)
    })?;
    Ok(Change {
        current,
        next,
        from,
        records,
        stack,
    })
}

/// [`compose`], refusing a move that would strand stored data.
pub fn assess(db: &Connection, app: &str, name: &str, version: i64) -> Result<Change> {
    let change = compose(db, app, name, version)?;
    change.stranding(db, app)?;
    Ok(change)
}

fn options(field: &Field) -> &[String] {
    field.options.as_deref().unwrap_or_default()
}

/// Options of `from` that `to` no longer offers.
fn dropped<'a>(from: &'a Field, to: &Field) -> Vec<&'a String> {
    options(from)
        .iter()
        .filter(|o| !options(to).contains(o))
        .collect()
}

fn by_id<'a>(form: &'a Form, id: &Option<String>) -> Option<&'a Field> {
    form.fields.iter().find(|f| f.id == *id)
}

/// Whether any record of the app has a value (`present`) or lacks one.
fn any_record(db: &Connection, app: &str, field: &Field, present: bool) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM records WHERE app=?1
        AND (coalesce(json_type(body,?2),'null')<>'null')=?3)",
        params![app, fields::path(field), present],
        |r| r.get(0),
    )?)
}

impl Change {
    /// Records, saved views and overlays must all survive. Overlay references to
    /// a missing field are already refused while composing.
    fn stranding(&self, db: &Connection, app: &str) -> Result<()> {
        let viewed = views::referenced(db, app)?;
        let filtered = views::filtered(db, app)?;
        for old in &self.current.fields {
            let id = old.id.as_deref().unwrap_or_default();
            let Some(new) = by_id(&self.next, &old.id) else {
                if any_record(db, app, old, true)? {
                    return Err(Error(409, "records store values in a removed field"));
                }
                if viewed.contains(id) {
                    return Err(Error(409, "a saved view uses a removed field"));
                }
                continue;
            };
            if new.kind != old.kind {
                return Err(Error(409, "a core change cannot alter a field type"));
            }
            for option in dropped(old, new) {
                let stored: bool = db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM records WHERE app=? AND json_extract(body,?)=?)",
                    params![app, fields::path(old), option],
                    |r| r.get(0),
                )?;
                if stored {
                    return Err(Error(409, "records store a removed option"));
                }
                if filtered.contains(&(id.to_owned(), option.clone())) {
                    return Err(Error(409, "a saved view uses a removed option"));
                }
            }
        }
        for new in self.next.fields.iter().filter(|f| f.required) {
            let already = by_id(&self.current, &new.id).is_some_and(|old| old.required);
            if !already && any_record(db, app, new, false)? {
                return Err(Error(409, "records lack a value for a required field"));
            }
        }
        Ok(())
    }

    /// The explicit impact of this change on `app`.
    pub fn report(&self, app: &str) -> Value {
        let (mut added, mut relabelled, mut options_added) = (Vec::new(), Vec::new(), Vec::new());
        let (mut removed, mut options_removed, mut required) = (Vec::new(), Vec::new(), Vec::new());
        for field in &self.next.fields {
            let Some(old) = by_id(&self.current, &field.id) else {
                added.push(json!(field));
                continue;
            };
            if old.label != field.label {
                relabelled.push(json!({"id":field.id,"from":old.label,"to":field.label}));
            }
            if old.required != field.required {
                required.push(json!({"id":field.id,"from":old.required,"to":field.required}));
            }
            let new = dropped(field, old);
            if !new.is_empty() {
                options_added.push(json!({"id":field.id,"options":new}));
            }
            let gone = dropped(old, field);
            if !gone.is_empty() {
                options_removed.push(json!({"id":field.id,"options":gone}));
            }
        }
        for old in &self.current.fields {
            if by_id(&self.next, &old.id).is_none() {
                removed.push(json!(old));
            }
        }
        json!({"app":app,"core":self.stack.core.core,"from_version":self.from,
            "to_version":self.stack.core.version,"app_revision":self.current.revision,
            "records":self.records,"previous_title":self.current.title,"title":self.next.title,
            "added":added,"relabelled":relabelled,"options_added":options_added,
            "removed":removed,"options_removed":options_removed,"required_changed":required})
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Review {
    #[serde(default, deserialize_with = "present")]
    version: Option<i64>,
}

/// An explicit `null` is not an omitted version.
fn present<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Option<i64>, D::Error> {
    i64::deserialize(d).map(Some)
}

/// The designer's view of the app's own core family: the installed versions, and
/// with `{"version":n}` the impact of moving there. Read only.
pub fn review(db: &Connection, app: &str, bytes: &[u8]) -> Result<Value> {
    // serde would also accept a struct written as an array.
    let request = (bytes.trim_ascii_start().first() == Some(&b'{'))
        .then(|| serde_json::from_slice::<Review>(bytes).ok())
        .flatten()
        .ok_or(Error(422, "expected an optional version"))?;
    let stack = layers::load(db, app)?.ok_or(layers::NOT_LAYERED)?;
    let name = &stack.core.core;
    let versions = db
        .prepare("SELECT version FROM cores WHERE name=? ORDER BY version")?
        .query_map([name], |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<i64>>>()?;
    let mut reply = json!({"core":name,"current_version":stack.core.version,"versions":versions});
    if let Some(version) = request.version {
        reply["impact"] = assess(db, app, name, version)?.report(app);
    }
    Ok(reply)
}
