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
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{cmp::Ordering, collections::HashSet};

pub(super) const UNKNOWN_VERSION: Error = Error(404, "unknown core version");

/// What applying one core version to an app would publish.
pub struct Change {
    pub current: Form,
    pub next: Form,
    /// The core version the app is bound to, 0 when unbound.
    pub from: i64,
    pub records: i64,
    pub stack: Stack,
}

/// One app's form and layers pointed at a core version, not yet composed.
struct Target {
    current: Form,
    from: i64,
    stack: Stack,
}

impl Target {
    fn load(db: &Connection, app: &str, name: &str, version: i64) -> Result<Self> {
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
        Ok(Self {
            current,
            from,
            stack,
        })
    }

    /// The change that publishes `next`, the composed form.
    fn change(self, db: &Connection, app: &str, next: Form) -> Result<Change> {
        let records: i64 =
            db.query_row("SELECT count(*) FROM records WHERE app=?", [app], |r| {
                r.get(0)
            })?;
        Ok(Change {
            current: self.current,
            next,
            from: self.from,
            records,
            stack: self.stack,
        })
    }
}

/// Compose the app's form on `version` of `name`, in any direction. The app's
/// overlays are kept; a version they do not fit is refused.
pub fn compose(db: &Connection, app: &str, name: &str, version: i64) -> Result<Change> {
    let target = Target::load(db, app, name, version)?;
    let next = target
        .stack
        .effective(&target.current)
        .map_err(|clash: Clash| {
            eprintln!("{}: {}", clash.reason, clash.detail);
            Error::from(clash)
        })?;
    target.change(db, app, next)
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

/// How many records of the app have a value (`present`) or lack one, counting
/// at most `limit` (-1 for all).
fn count_records(
    db: &Connection,
    app: &str,
    field: &Field,
    present: bool,
    limit: i64,
) -> Result<i64> {
    Ok(db.query_row(
        "SELECT count(*) FROM (SELECT 1 FROM records WHERE app=?1
        AND (coalesce(json_type(body,?2),'null')<>'null')=?3 LIMIT ?4)",
        params![app, fields::path(field), present, limit],
        |r| r.get(0),
    )?)
}

/// One thing that stops a change. `message` is the operator's refusal; the rest
/// names what causes it, without record values or saved view content.
#[derive(Default, Serialize)]
pub struct Finding {
    pub code: &'static str,
    pub message: &'static str,
    /// The field ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub option: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layer: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub records: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub views: Option<i64>,
}

impl Finding {
    fn of(code: &'static str, message: &'static str, field: &Field) -> Self {
        Self {
            code,
            message,
            field: field.id.clone(),
            label: Some(field.label.clone()),
            ..Self::default()
        }
    }

    fn conflict(clash: Clash) -> Self {
        let (field, label) = match clash.reason {
            layers::LABEL_CLASH => (None, Some(clash.detail)),
            layers::LIMIT_CLASH => (None, None),
            _ => (Some(clash.detail), None),
        };
        Self {
            code: "layer_conflict",
            message: clash.reason,
            field,
            label,
            layer: Some(clash.layer.name()),
            ..Self::default()
        }
    }
}

impl Change {
    /// Records, saved views and overlays must all survive. Overlay references to
    /// a missing field are already refused while composing.
    fn stranding(&self, db: &Connection, app: &str) -> Result<()> {
        match self.walk(db, app, true)?.first() {
            Some(finding) => Err(Error(409, finding.message)),
            None => Ok(()),
        }
    }

    /// Everything that would be stranded: the current fields in order, then the
    /// newly required ones.
    pub fn findings(&self, db: &Connection, app: &str) -> Result<Vec<Finding>> {
        self.walk(db, app, false)
    }

    /// [`Self::findings`] in order; with `first` it stops at the first one and
    /// only checks that records exist, as the operator's refusal needs no more.
    fn walk(&self, db: &Connection, app: &str, first: bool) -> Result<Vec<Finding>> {
        let limit = if first { 1 } else { -1 };
        let viewed = views::referenced(db, app)?;
        let filtered = views::filtered(db, app)?;
        let mut found = Vec::new();
        for old in &self.current.fields {
            let id = old.id.as_deref().unwrap_or_default();
            let Some(new) = by_id(&self.next, &old.id) else {
                let records = count_records(db, app, old, true, limit)?;
                if records > 0 {
                    found.push(Finding {
                        records: Some(records),
                        ..Finding::of(
                            "removed_field_has_values",
                            "records store values in a removed field",
                            old,
                        )
                    });
                    if first {
                        return Ok(found);
                    }
                }
                if let Some(&views) = viewed.get(id) {
                    found.push(Finding {
                        views: Some(views),
                        ..Finding::of(
                            "removed_field_in_view",
                            "a saved view uses a removed field",
                            old,
                        )
                    });
                    if first {
                        return Ok(found);
                    }
                }
                continue;
            };
            if new.kind != old.kind {
                found.push(Finding::of(
                    "type_changed",
                    "a core change cannot alter a field type",
                    old,
                ));
                if first {
                    return Ok(found);
                }
                // Options of another type say nothing more.
                continue;
            }
            for option in dropped(old, new) {
                let records: i64 = db.query_row(
                    "SELECT count(*) FROM (SELECT 1 FROM records
                    WHERE app=? AND json_extract(body,?)=? LIMIT ?)",
                    params![app, fields::path(old), option, limit],
                    |r| r.get(0),
                )?;
                if records > 0 {
                    found.push(Finding {
                        option: Some(option.clone()),
                        records: Some(records),
                        ..Finding::of(
                            "removed_option_stored",
                            "records store a removed option",
                            old,
                        )
                    });
                    if first {
                        return Ok(found);
                    }
                }
                if let Some(&views) = filtered.get(&(id.to_owned(), option.clone())) {
                    found.push(Finding {
                        option: Some(option.clone()),
                        views: Some(views),
                        ..Finding::of(
                            "removed_option_in_view",
                            "a saved view uses a removed option",
                            old,
                        )
                    });
                    if first {
                        return Ok(found);
                    }
                }
            }
        }
        for new in self.next.fields.iter().filter(|f| f.required) {
            let old = by_id(&self.current, &new.id);
            if old.is_some_and(|old| old.required) {
                continue;
            }
            let records = count_records(db, app, new, false, limit)?;
            if records > 0 {
                found.push(Finding {
                    records: Some(records),
                    ..Finding::of(
                        "required_missing",
                        "records lack a value for a required field",
                        old.unwrap_or(new),
                    )
                });
                if first {
                    return Ok(found);
                }
            }
        }
        Ok(found)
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

/// What each overlay holds, and which of its fields the change or a blocker
/// concerns. Every overlay is kept by a core change.
fn local_layers(
    stack: &Stack,
    current: &Form,
    impact: Option<&Value>,
    blockers: &[Finding],
) -> Value {
    let changed = [
        "removed",
        "relabelled",
        "options_added",
        "options_removed",
        "required_changed",
    ];
    let mut concerned: HashSet<&str> = changed
        .iter()
        .filter_map(|list| impact?[*list].as_array())
        .flatten()
        .filter_map(|entry| entry["id"].as_str())
        .collect();
    for blocker in blockers {
        if let Some(id) = &blocker.field {
            concerned.insert(id);
        } else if let Some(label) = &blocker.label {
            // A label collision names the label, so find who holds it.
            let label = label.to_lowercase();
            concerned.extend(
                current
                    .fields
                    .iter()
                    .filter(|f| f.label.to_lowercase() == label)
                    .filter_map(|f| f.id.as_deref()),
            );
        }
    }
    stack
        .overlays()
        .map(|(layer, added, patched)| {
            let touched: Vec<&str> = added
                .iter()
                .chain(&patched)
                .copied()
                .filter(|id| concerned.contains(id))
                .collect();
            let conflict = blockers.iter().any(|b| b.layer == Some(layer.name()));
            json!({"layer":layer.name(),"fields":added.len(),"patches":patched.len(),
                "touched":touched,"conflict":conflict})
        })
        .collect()
}

/// Whether the bound app can move to `version`, with the impact when its layers
/// compose. Its verdict is the one of [`assess`], with every blocker.
pub(super) fn assessment(
    db: &Connection,
    app: &str,
    name: &str,
    version: i64,
) -> Result<(Option<Value>, Value)> {
    let target = Target::load(db, app, name, version)?;
    let (from, revision) = (target.from, target.current.revision);
    let (impact, blockers, layers) = match target.stack.effective(&target.current) {
        Ok(next) => {
            let change = target.change(db, app, next)?;
            let impact = change.report(app);
            let blockers = change.findings(db, app)?;
            let layers = local_layers(&change.stack, &change.current, Some(&impact), &blockers);
            (Some(impact), blockers, layers)
        }
        Err(clash) => {
            let mut finding = Finding::conflict(clash);
            // Name a field the app already publishes by its label too.
            if finding.label.is_none()
                && finding.field.is_some()
                && let Some(field) = by_id(&target.current, &finding.field)
            {
                finding.label = Some(field.label.clone());
            }
            let blockers = vec![finding];
            let layers = local_layers(&target.stack, &target.current, None, &blockers);
            (None, blockers, layers)
        }
    };
    let direction = match version.cmp(&from) {
        Ordering::Greater => "upgrade",
        Ordering::Less => "rollback",
        Ordering::Equal => "unchanged",
    };
    let outcome = if !blockers.is_empty() {
        "blocked"
    } else if version == from {
        "unchanged"
    } else {
        "safe"
    };
    let assessment = json!({"version":version,"from_version":from,"app_revision":revision,
        "direction":direction,"outcome":outcome,"blockers":blockers,"layers":layers});
    Ok((impact, assessment))
}

/// The designer's view of the app's own core family: the installed versions, and
/// with `{"version":n}` the assessment and impact of moving there. A blocked move
/// is an answer, not an error. Read only.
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
        let (impact, assessment) = assessment(db, app, name, version)?;
        if let Some(impact) = impact {
            reply["impact"] = impact;
        }
        reply["assessment"] = assessment;
    }
    Ok(reply)
}
