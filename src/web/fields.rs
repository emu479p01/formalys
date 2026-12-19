//! Durable field identity: server-issued IDs, the rules that carry an ID from one
//! form to the next, and the projection between ID-keyed record bodies and the
//! positional public arrays.
use super::{
    db::{Error, Result, random},
    form::{Field, Form},
};
use serde_json::{Map, Value};
use std::collections::HashSet;

/// Fields created by this application live in the `isv.` namespace.
pub fn new_id() -> Result<String> {
    Ok(format!("isv.f{}", &random()?[..16]))
}

/// Issue an ID to every field that has none.
pub fn fill(fields: &mut [Field]) -> Result<()> {
    for field in fields.iter_mut().filter(|f| f.id.is_none()) {
        field.id = Some(new_id()?);
    }
    Ok(())
}

/// The wire and package shape that predates IDs.
pub fn public(fields: &[Field]) -> Vec<Field> {
    fields
        .iter()
        .map(|f| Field {
            id: None,
            ..f.clone()
        })
        .collect()
}

/// Ordered definitions are equal, whatever IDs either side carries.
pub fn same_definitions(a: &[Field], b: &[Field]) -> bool {
    public(a) == public(b)
}

/// A change to one field that its stored values survive.
fn widens(old: &Field, new: &Field) -> bool {
    old.kind == new.kind
        && (old.required || !new.required)
        && match (&old.options, &new.options) {
            (None, None) => true,
            (Some(old), Some(new)) => new.starts_with(old),
            _ => false,
        }
}

fn same_label(a: &Field, b: &Field) -> bool {
    a.label.to_lowercase() == b.label.to_lowercase()
}

/// Whether position alone safely identifies the leading fields of `next` with
/// those of `current`: nothing removed, every position widens its predecessor and
/// no existing label turns up somewhere else (a shuffle).
pub fn positional(current: &Form, next: &Form) -> bool {
    keeps_positions_compatible(current, next)
        && next.fields.iter().enumerate().all(|(i, new)| {
            current
                .fields
                .iter()
                .enumerate()
                .all(|(j, old)| i == j || !same_label(old, new))
        })
}

fn keeps_positions_compatible(current: &Form, next: &Form) -> bool {
    next.fields.len() >= current.fields.len()
        && current
            .fields
            .iter()
            .zip(&next.fields)
            .all(|(old, new)| widens(old, new))
}

/// Schema 6 permitted compatible changes by position even if labels swapped.
pub(super) fn legacy_compatible(current: &Form, next: &Form) -> bool {
    keeps_positions_compatible(current, next)
        && next.fields[current.fields.len()..]
            .iter()
            .all(|field| !field.required)
}

pub(super) fn inherit_by_label(from: &[Field], to: &mut [Field]) {
    for new in to {
        new.id = from
            .iter()
            .find(|old| old.kind == new.kind && same_label(old, new))
            .and_then(|old| old.id.clone());
    }
}

/// Copy IDs from `from` onto the same positions of `to`.
pub fn inherit(from: &[Field], to: &mut [Field]) {
    for (old, new) in from.iter().zip(to) {
        new.id.clone_from(&old.id);
    }
}

/// Settle the ID of every field of a proposed form before it is saved.
///
/// A request that names any ID is ID-aware: the IDs must be distinct fields of
/// `current`, and fields without one are new. A request with no IDs comes from an
/// older client and is read by position while that is unambiguous; otherwise it is
/// refused while records exist, and with no records only an unchanged label and
/// kind keeps an ID.
///
/// With records, a rename in place is anchored by the values that stay under it.
/// Without them it cannot be told from replacing the field, so a renamed field a
/// saved view depends on (`viewed`) gets a new ID and the view is left unfit
/// rather than pointed at something else.
pub fn identify(
    current: &Form,
    mut next: Form,
    explicit_ids: bool,
    records: bool,
    viewed: &HashSet<String>,
    locked: Error,
) -> Result<Form> {
    if explicit_ids || next.fields.iter().any(|f| f.id.is_some()) {
        let mut known: HashSet<&str> = current
            .fields
            .iter()
            .filter_map(|f| f.id.as_deref())
            .collect();
        if !next
            .fields
            .iter()
            .filter_map(|f| f.id.as_deref())
            .all(|id| known.remove(id))
        {
            return Err(Error(422, "unknown or duplicate field id"));
        }
    } else if positional(current, &next) {
        inherit(&current.fields, &mut next.fields);
        if !records {
            for (old, new) in current.fields.iter().zip(&mut next.fields) {
                if !same_label(old, new) && old.id.as_ref().is_some_and(|id| viewed.contains(id)) {
                    new.id = None;
                }
            }
        }
    } else if records {
        return Err(locked);
    } else {
        inherit_by_label(&current.fields, &mut next.fields);
    }
    fill(&mut next.fields)?;
    Ok(next)
}

/// Whether `next` only evolves `current` in ways stored records survive: every
/// field stays under its ID with the same kind, required never tightened, choice
/// options only appended, and new fields optional. Order is free.
pub fn compatible(current: &Form, next: &Form) -> bool {
    current.fields.iter().all(|old| {
        next.fields
            .iter()
            .any(|new| new.id == old.id && widens(old, new))
    }) && next
        .fields
        .iter()
        .all(|new| !new.required || current.fields.iter().any(|old| old.id == new.id))
}

/// A stored record body as values in the form's current order; absent is null.
pub fn project(form: &Form, body: &str) -> Result<Vec<Value>> {
    let mut stored: Map<String, Value> =
        serde_json::from_str(body).map_err(|_| Error(500, "invalid stored record"))?;
    Ok(form
        .fields
        .iter()
        .map(|f| {
            f.id.as_ref()
                .and_then(|id| stored.remove(id))
                .unwrap_or(Value::Null)
        })
        .collect())
}

/// Values in form order as the stored, ID-keyed record body.
pub fn keyed(form: &Form, values: &[Value]) -> String {
    let body: Map<String, Value> = form
        .fields
        .iter()
        .zip(values)
        .filter_map(|(f, v)| Some((f.id.clone()?, v.clone())))
        .collect();
    Value::Object(body).to_string()
}

/// The SQLite JSON path of one field inside a record body.
pub fn path(field: &Field) -> String {
    format!("$.\"{}\"", field.id.as_deref().unwrap_or_default())
}
