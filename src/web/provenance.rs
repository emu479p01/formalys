//! The designer's field layer history: what each layer, from a field's owner up
//! to the one asked for, contributes to it. It reads the session app's saved
//! layers only. Composition stays in `layers`; nothing here writes.
use super::{
    db::{Error, Result},
    form::{Field, Form},
    layers::{self, Layer},
};
use rusqlite::Connection;
use serde::Deserialize;
use serde_json::{Value, json};

pub(super) const STALE: Error = Error(409, "form changed, reload to see provenance");
pub(super) const OVERRIDES_STALE: Error = Error(409, "form changed, reload to see label overrides");
const INVALID: Error = Error(422, "invalid query");
const UNKNOWN: Error = Error(404, "unknown field");
const MAX_FIELD_BYTES: usize = 200;

/// One field, seen through one layer.
pub struct Query {
    pub(super) layer: Layer,
    pub(super) field: String,
}

impl Query {
    pub fn parse(uri: &axum::http::Uri) -> Result<Self> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Raw {
            layer: String,
            field: String,
        }
        let axum::extract::Query(raw) =
            axum::extract::Query::<Raw>::try_from_uri(uri).map_err(|_| INVALID)?;
        if raw.field.is_empty() || raw.field.len() > MAX_FIELD_BYTES {
            return Err(INVALID);
        }
        Ok(Self {
            layer: Layer::parse(&raw.layer).ok_or(INVALID)?,
            field: raw.field,
        })
    }
}

/// `published` is the app's saved form, whose order every view keeps. A field
/// added above the layer asked for is as unknown as one that never existed.
pub(super) fn read(db: &Connection, app: &str, published: &Form, query: &Query) -> Result<Value> {
    let stack = layers::load(db, app)?.ok_or(layers::NOT_LAYERED)?;
    let id = query.field.as_str();
    let through = stack.view(query.layer, published)?;
    let (field, owner) = through.field(id).zip(through.owner(id)).ok_or(UNKNOWN)?;

    let mut steps = Vec::new();
    // The field as the layers below the current step leave it.
    let mut below: Option<Field> = None;
    let mut label_layer = owner;
    // Label from layers strictly below `through`; never reads a higher layer.
    let mut inherited_label = Value::Null;
    let mut origins: Vec<(String, Layer)> = Vec::new();
    for layer in Layer::ALL
        .into_iter()
        .filter(|l| (owner..=query.layer).contains(l))
    {
        let view = stack.view(layer, published)?;
        let now = view.field(id).ok_or(layers::CORRUPT)?;
        for option in now.options.iter().flatten() {
            if !origins.iter().any(|(value, _)| value == option) {
                origins.push((option.clone(), layer));
            }
        }
        // An owner defines its field; only higher layers patch it.
        let patch = below
            .as_ref()
            .and_then(|_| stack.patch(layer, id))
            .filter(|(label, options)| label.is_some() || !options.is_empty());
        let (label, options) = patch.unwrap_or((None, &[]));
        if layer == query.layer && owner < query.layer {
            let inherited = below.as_ref().ok_or(layers::CORRUPT)?;
            inherited_label = json!({"label": inherited.label, "layer": label_layer.name()});
        }
        if label.is_some() {
            label_layer = layer;
        }
        let supplied = |option: &String| {
            below
                .as_ref()
                .and_then(|f| f.options.as_ref())
                .is_some_and(|list| list.contains(option))
        };
        let (present, appended): (Vec<&String>, Vec<&String>) =
            options.iter().partition(|option| supplied(option));
        let mut step = json!({
            "layer": layer.name(),
            "contribution": match (&below, patch) {
                (None, _) => "defined",
                (Some(_), Some(_)) => "patched",
                (Some(_), None) => "none",
            },
            "label_override": label,
            "options_appended": appended,
            "options_already_present": present,
            "result": {"label": now.label, "options": now.options},
        });
        if below.is_none() {
            step["defined"] = json!({"label": now.label, "kind": now.kind,
                "required": now.required, "options": now.options});
        }
        steps.push(step);
        below = Some(now.clone());
    }

    let options = field.options.as_ref().map(|list| {
        list.iter()
            .map(|value| {
                let (_, layer) = origins
                    .iter()
                    .find(|(seen, _)| seen == value)
                    .ok_or(layers::CORRUPT)?;
                Ok(json!({"value": value, "layer": layer.name()}))
            })
            .collect::<Result<Vec<_>>>()
    });
    Ok(json!({
        "ok": true,
        "app": app,
        "revision": published.revision,
        "core": stack.core.core,
        "version": stack.core.version,
        "through": query.layer.name(),
        "field": {"id": id, "owner": owner.name(), "kind": field.kind,
            "required": field.required},
        "steps": steps,
        "effective": {"label": field.label, "label_layer": label_layer.name(),
            "kind": field.kind, "required": field.required,
            "options": options.transpose()?},
        "saved_state": true,
        "inherited_label": inherited_label,
    }))
}

/// One layer's saved local label overrides.
pub struct LayerQuery {
    pub(super) layer: Layer,
}

impl LayerQuery {
    pub fn parse(uri: &axum::http::Uri) -> Result<Self> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Raw {
            layer: String,
        }
        let axum::extract::Query(raw) =
            axum::extract::Query::<Raw>::try_from_uri(uri).map_err(|_| INVALID)?;
        Ok(Self {
            layer: Layer::parse(&raw.layer).ok_or(INVALID)?,
        })
    }
}

/// Saved local label overrides on `query.layer`. Overlays strictly above
/// `query.layer` are never read or deserialized, and each layer view `<= query.layer`
/// is composed once and reused across all rows.
pub(super) fn overrides(
    db: &Connection,
    app: &str,
    revision: i64,
    order: &[String],
    query: &LayerQuery,
) -> Result<Value> {
    let stack = layers::load_through(db, app, query.layer)?.ok_or(layers::NOT_LAYERED)?;
    let mut views: Vec<(Layer, layers::View)> = Vec::new();
    for layer in Layer::ALL.into_iter().filter(|l| *l <= query.layer) {
        views.push((layer, stack.view_ordered(layer, order)?));
    }
    let through = &views.last().ok_or(layers::CORRUPT)?.1;
    let mut listed = Vec::new();
    for field in &through.fields {
        let id = field.id.as_deref().ok_or(layers::CORRUPT)?;
        let owner = through.owner(id).ok_or(layers::CORRUPT)?;
        if owner == query.layer {
            continue;
        }
        let Some((Some(current_label), _)) = stack.patch(query.layer, id) else {
            continue;
        };
        let (inherited_text, inherited_source) =
            inherited_below(&stack, &views, owner, query.layer, id)?;
        listed.push(json!({
            "field": {"id": id, "owner": owner.name(), "kind": field.kind,
                "required": field.required},
            "current_label": current_label,
            "inherited_label": {"label": inherited_text, "layer": inherited_source.name()},
            "redundant": current_label == inherited_text,
        }));
    }
    Ok(json!({
        "ok": true,
        "app": app,
        "revision": revision,
        "core": stack.core.core,
        "version": stack.core.version,
        "layer": query.layer.name(),
        "saved_state": true,
        "overrides": listed,
    }))
}

/// Label and source from pre-composed views `owner..query.layer`, never above `query.layer`.
fn inherited_below(
    stack: &layers::Stack,
    views: &[(Layer, layers::View)],
    owner: Layer,
    through: Layer,
    id: &str,
) -> Result<(String, Layer)> {
    let defined = views
        .iter()
        .find(|(layer, _)| *layer == owner)
        .map(|(_, view)| view)
        .ok_or(layers::CORRUPT)?;
    let mut text = defined.field(id).ok_or(layers::CORRUPT)?.label.clone();
    let mut source = owner;
    for layer in Layer::ALL
        .into_iter()
        .filter(|l| owner < *l && *l < through)
    {
        if let Some((Some(label), _)) = stack.patch(layer, id) {
            text = label.to_owned();
            source = layer;
        }
    }
    let below = Layer::ALL
        .into_iter()
        .rfind(|l| *l < through)
        .ok_or(layers::CORRUPT)?;
    let seen = views
        .iter()
        .find(|(layer, _)| *layer == below)
        .map(|(_, view)| view)
        .ok_or(layers::CORRUPT)?;
    if seen.field(id).ok_or(layers::CORRUPT)?.label != text {
        return Err(layers::CORRUPT);
    }
    Ok((text, source))
}
