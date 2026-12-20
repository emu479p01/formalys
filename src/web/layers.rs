//! ISV/LOC/DEV/CUS layers. A bound app's published form is composed from one
//! immutable core version (ISV) plus the app's own LOC, DEV and CUS overlays.
//! Higher layers only add optional fields, append choice options and override
//! display labels and the title. `forms.body` holds the composed result, and its
//! field and option order is kept across every later composition.
use super::{
    db::{Error, Result, random},
    form::{Field, Form},
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Layer {
    Isv,
    Loc,
    Dev,
    Cus,
}

impl Layer {
    pub const ALL: [Self; 4] = [Self::Isv, Self::Loc, Self::Dev, Self::Cus];
    /// The layers an app stores itself, in precedence order.
    const OVERLAYS: [Self; 3] = [Self::Loc, Self::Dev, Self::Cus];

    pub fn name(self) -> &'static str {
        match self {
            Self::Isv => "ISV",
            Self::Loc => "LOC",
            Self::Dev => "DEV",
            Self::Cus => "CUS",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|layer| layer.name() == name)
    }

    /// The namespace of IDs issued to fields added by this layer.
    fn prefix(self) -> &'static str {
        match self {
            Self::Isv => "isv",
            Self::Loc => "loc",
            Self::Dev => "dev",
            Self::Cus => "cus",
        }
    }
}

pub const NOT_LAYERED: Error = Error(409, "form is not layered");
pub const LAYERED: Error = Error(409, "layered form, save through a layer");
pub const NO_RESTORE: Error = Error(409, "layered form, restore is not available");
const LOWER: Error = Error(
    409,
    "lower layer fields and options cannot be changed or removed",
);
const HIGHER: Error = Error(
    409,
    "higher layer fields and options cannot be changed here",
);
const ORDER: Error = Error(
    409,
    "another layer's fields and options cannot be reordered",
);
const DEPENDS: Error = Error(409, "a higher layer depends on this field");
const TIGHTEN: Error = Error(409, "a layer cannot make a field required");
const NEW_REQUIRED: Error = Error(422, "new fields in a layer must be optional");
const BAD_ID: Error = Error(422, "unknown or duplicate field id");
const OWN_INHERIT: Error = Error(422, "only lower-layer fields can inherit labels");
const INHERIT_MISMATCH: Error = Error(422, "inherited field label must match the inherited label");
const MAX_FIELD_BYTES: usize = 200;
pub(super) const CORRUPT: Error = Error(500, "invalid stored layers");

/// The reason whose `detail` is a field label, not a field ID.
pub const LABEL_CLASH: &str = "label collision between layers";
/// The reason whose `detail` names a layer, not a field.
pub const LIMIT_CLASH: &str = "composed form exceeds a title, label, option or field limit";

/// Why layers do not compose. `detail` names what collides.
#[derive(Debug)]
pub struct Clash {
    pub reason: &'static str,
    pub detail: String,
    /// The layer at which composition first fails.
    pub layer: Layer,
}

impl Clash {
    fn new(reason: &'static str, detail: &str, layer: Layer) -> Self {
        Self {
            reason,
            detail: detail.to_owned(),
            layer,
        }
    }
}

impl From<Clash> for Error {
    fn from(clash: Clash) -> Self {
        Self(409, clash.reason)
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CoreField {
    /// Stable across core versions; with the core name it forms the field ID.
    key: String,
    label: String,
    kind: String,
    required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    options: Option<Vec<String>>,
}

/// One published core version, as a file and as stored.
pub const MAX_CORE_BYTES: usize = 32_768;

/// One immutable core version, as the operator publishes it.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Core {
    pub core: String,
    pub version: i64,
    pub title: String,
    fields: Vec<CoreField>,
}

impl Core {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        // The limit applies to the canonical form that export carries, so a
        // compact spelling such as arrays cannot publish a version that a
        // portable package would refuse.
        serde_json::from_slice::<Self>(bytes)
            .ok()
            .filter(|c| c.valid() && serde_json::json!(c).to_string().len() <= MAX_CORE_BYTES)
            .ok_or(Error(422, "invalid core file"))
    }

    /// The rules every published version satisfies.
    pub fn valid(&self) -> bool {
        let mut keys = HashSet::new();
        let named = |name: &str| formalys::validate_identifier(name).is_ok();
        named(&self.core)
            && (1..=i64::from(i32::MAX)).contains(&self.version)
            && self
                .fields
                .iter()
                .all(|f| named(&f.key) && keys.insert(f.key.as_str()))
            && self.form().valid()
    }

    fn form(&self) -> Form {
        Form {
            revision: 1,
            title: self.title.clone(),
            fields: self
                .fields
                .iter()
                .map(|f| Field {
                    id: Some(format!("isv.{}.{}", self.core, f.key)),
                    label: f.label.clone(),
                    kind: f.kind.clone(),
                    required: f.required,
                    options: f.options.clone(),
                })
                .collect(),
        }
    }

    /// Whether apps bound to `previous` can move here without losing anything.
    pub fn extends(&self, previous: &Self) -> bool {
        super::fields::compatible(&previous.form(), &self.form())
    }
}

/// A higher layer's display label and appended options for a lower layer's field.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Patch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    label: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    options: Vec<String>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Overlay {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    /// Fields this layer adds.
    #[serde(default)]
    fields: Vec<Field>,
    #[serde(default)]
    patches: BTreeMap<String, Patch>,
}

/// The form as seen up to one layer, with each field's owner.
pub struct View {
    pub title: String,
    pub fields: Vec<Field>,
    owners: Vec<Layer>,
}

impl View {
    pub(super) fn field(&self, id: &str) -> Option<&Field> {
        find(&self.fields, id)
    }

    pub(super) fn owner(&self, id: &str) -> Option<Layer> {
        let i = self.fields.iter().position(|f| has_id(f, id))?;
        Some(self.owners[i])
    }

    /// `{fieldId: layer}`.
    fn owner_map(&self) -> Value {
        Value::Object(
            self.fields
                .iter()
                .zip(&self.owners)
                .filter_map(|(f, layer)| Some((f.id.clone()?, json!(layer.name()))))
                .collect::<Map<_, _>>(),
        )
    }

    /// Put fields in the order of `order` (published field IDs); anything new
    /// follows in layer order.
    fn arranged_ids(mut self, order: &[String]) -> Self {
        let mut pairs: Vec<(Field, Layer)> = self.fields.into_iter().zip(self.owners).collect();
        pairs.sort_by_key(|(f, _)| {
            f.id.as_deref()
                .and_then(|id| order.iter().position(|o| o == id))
                .unwrap_or(usize::MAX)
        });
        (self.fields, self.owners) = pairs.into_iter().unzip();
        self
    }

    /// Put fields and options in the order `previous` published them; anything
    /// new follows, in layer order.
    fn arranged(mut self, previous: &[Field]) -> Self {
        let mut pairs: Vec<(Field, Layer)> = self.fields.into_iter().zip(self.owners).collect();
        pairs.sort_by_key(|(f, _)| {
            previous
                .iter()
                .position(|p| p.id == f.id)
                .unwrap_or(usize::MAX)
        });
        for (field, _) in &mut pairs {
            let before = previous
                .iter()
                .find(|p| p.id == field.id)
                .and_then(|p| p.options.as_ref());
            if let (Some(options), Some(before)) = (&mut field.options, before) {
                options.sort_by_key(|o| before.iter().position(|b| b == o).unwrap_or(usize::MAX));
            }
        }
        (self.fields, self.owners) = pairs.into_iter().unzip();
        self
    }
}

fn has_id(field: &Field, id: &str) -> bool {
    field.id.as_deref() == Some(id)
}

fn find<'a>(fields: &'a [Field], id: &str) -> Option<&'a Field> {
    fields.iter().find(|f| has_id(f, id))
}

/// Put the items of `full` that a caller could not see back into `seen`, after
/// their old predecessor where possible. `movable` items belong to the saving
/// layer, so a hidden item never follows them past another layer's item.
fn keep_hidden<T: Clone>(
    seen: &mut Vec<T>,
    full: &[T],
    hidden: impl Fn(&T) -> bool,
    movable: impl Fn(&T) -> bool,
    same: impl Fn(&T, &T) -> bool,
) {
    for (i, item) in full.iter().enumerate() {
        if !hidden(item) {
            continue;
        }
        let at = |other: &T| seen.iter().position(|s| same(s, other));
        let fixed = |other: &&T| !movable(other);
        let earliest = full[..i]
            .iter()
            .filter(fixed)
            .filter_map(at)
            .map(|j| j + 1)
            .max()
            .unwrap_or(0);
        let latest = full[i + 1..]
            .iter()
            .filter(fixed)
            .filter_map(at)
            .min()
            .unwrap_or(seen.len());
        let wanted = full[..i].iter().rev().find_map(at).map_or(0, |j| j + 1);
        seen.insert(wanted.max(earliest).min(latest), item.clone());
    }
}

/// Whether the items of `seen` that satisfy `foreign` keep their order in `full`.
fn ordered<T>(
    seen: &[T],
    full: &[T],
    foreign: impl Fn(&T) -> bool,
    key: impl Fn(&T) -> &str,
) -> bool {
    seen.iter()
        .filter(|item| foreign(item))
        .filter_map(|item| full.iter().position(|f| key(f) == key(item)))
        .is_sorted()
}

/// The options a layer itself contributes after a save.
///
/// `posted` may be the view through the layer or the whole effective list, so
/// options of higher layers (`full` minus `through`) are either all there or all
/// absent. Lower options (`below`) must stay.
fn own_options(
    posted: &[String],
    full: &[String],
    through: &[String],
    below: &[String],
) -> Result<Vec<String>> {
    let higher: Vec<&String> = full.iter().filter(|o| !through.contains(o)).collect();
    if !below.iter().all(|o| posted.contains(o)) {
        return Err(LOWER);
    }
    let shown = higher.iter().filter(|o| posted.contains(o)).count();
    if shown != 0 && shown != higher.len() {
        return Err(HIGHER);
    }
    let foreign = |o: &String| below.contains(o) || higher.contains(&o);
    if !ordered(posted, full, foreign, String::as_str) {
        return Err(ORDER);
    }
    Ok(posted.iter().filter(|o| !foreign(o)).cloned().collect())
}

/// A layered form save. `inherit_labels` is accepted only on `POST /api/form?layer=`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayerSave {
    pub revision: i64,
    pub title: String,
    pub fields: Vec<Field>,
    #[serde(default)]
    pub inherit_labels: Vec<String>,
}

/// The layers of one bound app.
#[derive(Clone)]
pub struct Stack {
    pub core: Core,
    /// LOC, DEV, CUS.
    overlays: [Overlay; 3],
}

impl Stack {
    pub fn new(core: Core) -> Self {
        Self {
            core,
            overlays: Default::default(),
        }
    }

    fn overlay(&self, layer: Layer) -> Option<&Overlay> {
        Layer::OVERLAYS
            .iter()
            .position(|l| *l == layer)
            .map(|i| &self.overlays[i])
    }

    fn overlay_mut(&mut self, layer: Layer) -> Option<&mut Overlay> {
        Layer::OVERLAYS
            .iter()
            .position(|l| *l == layer)
            .map(|i| &mut self.overlays[i])
    }

    /// One overlay's own label override and appended options for a lower
    /// layer's field, if it patches it.
    pub(super) fn patch(&self, layer: Layer, id: &str) -> Option<(Option<&str>, &[String])> {
        let patch = self.overlay(layer)?.patches.get(id)?;
        Some((patch.label.as_deref(), &patch.options))
    }

    /// Each overlay's layer, the IDs of the fields it adds and of the lower
    /// fields it patches.
    pub fn overlays(&self) -> impl Iterator<Item = (Layer, Vec<&str>, Vec<&str>)> {
        Layer::OVERLAYS
            .into_iter()
            .zip(&self.overlays)
            .map(|(layer, overlay)| {
                let added = overlay.fields.iter().filter_map(|f| f.id.as_deref());
                let patched = overlay.patches.keys().map(String::as_str);
                (layer, added.collect(), patched.collect())
            })
    }

    /// Keep an existing app's title and fields, with their IDs, as its DEV layer.
    pub fn adopt(&mut self, form: &Form) {
        self.overlays[1] = Overlay {
            title: (form.title != self.core.title).then(|| form.title.clone()),
            fields: form.fields.clone(),
            patches: BTreeMap::new(),
        };
    }

    fn compose(&self, through: Layer) -> std::result::Result<View, Clash> {
        let base = self.core.form();
        let mut view = View {
            owners: vec![Layer::Isv; base.fields.len()],
            title: base.title,
            fields: base.fields,
        };
        for layer in Layer::OVERLAYS.into_iter().filter(|l| *l <= through) {
            let Some(overlay) = self.overlay(layer) else {
                continue;
            };
            if let Some(title) = &overlay.title {
                view.title.clone_from(title);
            }
            // Patches apply before this layer's fields exist, so only to lower ones.
            for (id, patch) in &overlay.patches {
                let field = view
                    .fields
                    .iter_mut()
                    .find(|f| has_id(f, id))
                    .ok_or_else(|| Clash::new("a layer overrides a missing field", id, through))?;
                if let Some(label) = &patch.label {
                    field.label.clone_from(label);
                }
                for option in &patch.options {
                    let list = field.options.as_mut().ok_or_else(|| {
                        Clash::new(
                            "options appended to a field that is not a choice",
                            id,
                            through,
                        )
                    })?;
                    // A lower layer can start supplying a choice already used above.
                    // Keep the patch so the higher layer retains its own contribution.
                    if !list.contains(option) {
                        list.push(option.clone());
                    }
                }
            }
            for field in &overlay.fields {
                if view.fields.iter().any(|f| f.id == field.id) {
                    let id = field.id.as_deref().unwrap_or_default();
                    return Err(Clash::new("field id collision between layers", id, through));
                }
                view.fields.push(field.clone());
                view.owners.push(layer);
            }
        }
        let mut labels = HashSet::new();
        if let Some(twice) = view
            .fields
            .iter()
            .find(|f| !labels.insert(f.label.to_lowercase()))
        {
            return Err(Clash::new(LABEL_CLASH, &twice.label, through));
        }
        let form = Form {
            revision: 1,
            title: view.title.clone(),
            fields: view.fields.clone(),
        };
        if !form.valid() {
            return Err(Clash::new(LIMIT_CLASH, through.name(), through));
        }
        Ok(view)
    }

    /// Every level must be a valid form of its own. Returns the effective form.
    pub fn check(&self) -> std::result::Result<View, Clash> {
        let mut view = self.compose(Layer::Isv)?;
        for layer in Layer::OVERLAYS {
            view = self.compose(layer)?;
        }
        Ok(view)
    }

    /// The effective form, keeping the order of `previous`.
    pub fn effective(&self, previous: &Form) -> std::result::Result<Form, Clash> {
        let view = self.check()?.arranged(&previous.fields);
        Ok(Form {
            revision: previous.revision,
            title: view.title,
            fields: view.fields,
        })
    }

    pub fn view(&self, through: Layer, published: &Form) -> Result<View> {
        let view = self.compose(through).map_err(|_| CORRUPT)?;
        Ok(view.arranged(&published.fields))
    }

    /// Like `view`, using only published field IDs for ordering (never reading
    /// full published field data).
    pub(super) fn view_ordered(&self, through: Layer, order: &[String]) -> Result<View> {
        let view = self.compose(through).map_err(|_| CORRUPT)?;
        Ok(view.arranged_ids(order))
    }

    /// The `layers` object of `GET /api/form`.
    pub fn describe(&self, view: &View, editable: &[Layer]) -> Value {
        json!({"core":self.core.core,"version":self.core.version,"owners":view.owner_map(),
            "editable":editable.iter().map(|l| l.name()).collect::<Vec<_>>()})
    }

    /// Apply a layer designer's save to that layer only and return the next
    /// effective form, still carrying the current revision.
    ///
    /// `posted` may be the view through the layer or the whole effective form:
    /// a value equal to either is unchanged, and higher layer fields may be
    /// left out.
    pub fn edit(
        &mut self,
        current: &Form,
        layer: Layer,
        posted: Form,
        inherit_labels: &[String],
    ) -> Result<Form> {
        let full = self.view(Layer::Cus, current)?;
        let through = self.view(layer, current)?;
        let previous = Layer::ALL.into_iter().rfind(|l| *l < layer).ok_or(LOWER)?;
        let below = self.view(previous, current)?;
        let mut inherit = HashSet::new();
        for id in inherit_labels {
            if id.is_empty() || id.len() > MAX_FIELD_BYTES || !inherit.insert(id.as_str()) {
                return Err(BAD_ID);
            }
            // `through` hides every field owned above `layer`, so a higher-layer
            // ID is as unknown as one that never existed.
            match through.owner(id) {
                Some(owner) if owner < layer => {}
                Some(owner) if owner == layer => return Err(OWN_INHERIT),
                _ => return Err(BAD_ID),
            }
        }
        let mut overlay = self.overlay(layer).ok_or(LOWER)?.clone();
        let mut seen = HashSet::new();
        let mut order = Vec::new();
        for mut field in posted.fields {
            let Some(id) = field.id.clone() else {
                if field.required {
                    return Err(NEW_REQUIRED);
                }
                field.id = Some(format!("{}.f{}", layer.prefix(), &random()?[..16]));
                overlay.fields.push(field.clone());
                order.push(field);
                continue;
            };
            let now = find(&current.fields, &id).ok_or(BAD_ID)?;
            if !seen.insert(id.clone()) {
                return Err(BAD_ID);
            }
            let owner = full.owner(&id).ok_or(CORRUPT)?;
            if owner > layer {
                if field != *now {
                    return Err(HIGHER);
                }
                order.push(field);
                continue;
            }
            let shown = through.field(&id).ok_or(CORRUPT)?;
            let relabelled = field.label != shown.label && field.label != now.label;
            let all = now.options.clone().unwrap_or_default();
            let here = shown.options.clone().unwrap_or_default();
            if owner < layer {
                if field.kind != now.kind || field.required != now.required {
                    return Err(LOWER);
                }
                let base = below.field(&id).ok_or(CORRUPT)?;
                let patch = overlay.patches.entry(id.clone()).or_default();
                if inherit.contains(id.as_str()) {
                    if field.label != base.label {
                        return Err(INHERIT_MISMATCH);
                    }
                    patch.label = None;
                } else if relabelled {
                    patch.label = (field.label != base.label).then(|| field.label.clone());
                }
                if let Some(list) = &field.options
                    && *list != all
                    && *list != here
                {
                    let low = base.options.clone().unwrap_or_default();
                    patch.options = own_options(list, &all, &here, &low)?;
                }
                if patch.label.is_none() && patch.options.is_empty() {
                    overlay.patches.remove(&id);
                }
            } else {
                if field.required && !now.required {
                    return Err(TIGHTEN);
                }
                let own = overlay
                    .fields
                    .iter_mut()
                    .find(|f| has_id(f, &id))
                    .ok_or(CORRUPT)?;
                if relabelled {
                    own.label.clone_from(&field.label);
                }
                if field.kind != own.kind {
                    own.kind.clone_from(&field.kind);
                    own.options.clone_from(&field.options);
                } else if let Some(list) = &field.options
                    && *list != all
                    && *list != here
                {
                    own.options = Some(own_options(list, &all, &here, &[])?);
                }
                own.required = field.required;
            }
            // Higher options the caller could not see keep their place.
            if let Some(list) = &mut field.options
                && field.kind == now.kind
            {
                let base = below.field(&id).and_then(|f| f.options.as_ref());
                let missing: Vec<&String> = all
                    .iter()
                    .filter(|o| !here.contains(o) && !list.contains(o))
                    .collect();
                keep_hidden(
                    list,
                    &all,
                    |o| missing.contains(&o),
                    |o| here.contains(o) && !base.is_some_and(|b| b.contains(o)),
                    |a, b| a == b,
                );
            }
            order.push(field);
        }
        for (field, owner) in full.fields.iter().zip(&full.owners) {
            let id = field.id.as_deref().ok_or(CORRUPT)?;
            if seen.contains(id) {
                continue;
            }
            if *owner < layer {
                return Err(LOWER);
            }
            if *owner == layer {
                let needed = Layer::OVERLAYS
                    .into_iter()
                    .filter(|l| *l > layer)
                    .filter_map(|l| self.overlay(l))
                    .any(|o| o.patches.contains_key(id));
                if needed {
                    return Err(DEPENDS);
                }
                overlay.fields.retain(|f| !has_id(f, id));
            }
        }
        let foreign = |f: &Field| {
            f.id.as_deref()
                .and_then(|id| full.owner(id))
                .is_some_and(|owner| owner != layer)
        };
        if !ordered(&order, &current.fields, foreign, |f| {
            f.id.as_deref().unwrap_or_default()
        }) {
            return Err(ORDER);
        }
        keep_hidden(
            &mut order,
            &current.fields,
            |f| {
                f.id.as_deref()
                    .is_some_and(|id| !seen.contains(id) && full.owner(id) > Some(layer))
            },
            |f| !foreign(f),
            |a, b| a.id == b.id,
        );
        if posted.title != through.title && posted.title != current.title {
            overlay.title = (posted.title != below.title).then_some(posted.title);
        }
        *self.overlay_mut(layer).ok_or(LOWER)? = overlay;
        let view = self.check()?.arranged(&order);
        Ok(Form {
            revision: current.revision,
            title: view.title,
            fields: view.fields,
        })
    }

    /// Insert or move the app's binding and write its overlays. The caller owns
    /// the transaction.
    pub fn store(&self, db: &Connection, app: &str) -> Result<()> {
        db.execute(
            "INSERT INTO bindings VALUES(?,?,?) ON CONFLICT(app) DO UPDATE SET version=excluded.version",
            params![app, self.core.core, self.core.version],
        )?;
        for layer in Layer::OVERLAYS {
            db.execute(
                "INSERT INTO overlays VALUES(?,?,?)
                ON CONFLICT(app,layer) DO UPDATE SET body=excluded.body",
                params![app, layer.name(), json!(self.overlay(layer)).to_string()],
            )?;
        }
        Ok(())
    }
}

pub fn core(db: &Connection, name: &str, version: i64) -> Result<Option<Core>> {
    let body: Option<String> = db
        .query_row(
            "SELECT body FROM cores WHERE name=? AND version=?",
            params![name, version],
            |r| r.get(0),
        )
        .optional()?;
    body.map(|body| serde_json::from_str(&body).map_err(|_| CORRUPT))
        .transpose()
}

/// The core name and version bound to `app`, if any. Reads `bindings` only.
pub fn binding(db: &Connection, app: &str) -> Result<Option<(String, i64)>> {
    db.query_row(
        "SELECT core,version FROM bindings WHERE app=?",
        [app],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
    .map_err(Into::into)
}

/// The layers of a bound app through `through` (inclusive); `None` for an
/// ordinary app. Overlays strictly above `through` are never read or parsed.
pub fn load_through(db: &Connection, app: &str, through: Layer) -> Result<Option<Stack>> {
    let Some((name, version)) = binding(db, app)? else {
        return Ok(None);
    };
    let mut stack = Stack::new(core(db, &name, version)?.ok_or(CORRUPT)?);
    for layer in Layer::OVERLAYS.into_iter().filter(|l| *l <= through) {
        let body: Option<String> = db
            .query_row(
                "SELECT body FROM overlays WHERE app=? AND layer=?",
                [app, layer.name()],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(body) = body {
            *stack.overlay_mut(layer).ok_or(CORRUPT)? =
                serde_json::from_str(&body).map_err(|_| CORRUPT)?;
        }
    }
    Ok(Some(stack))
}

/// The layers of a bound app; `None` for an ordinary one.
pub fn load(db: &Connection, app: &str) -> Result<Option<Stack>> {
    load_through(db, app, Layer::Cus)
}

/// The layers a session may edit: a DEV designer has DEV, plus explicit grants.
pub fn editable(db: &Connection, app: &str, user: &str, designer: bool) -> Result<Vec<Layer>> {
    if !designer {
        return Ok(Vec::new());
    }
    let mut layers = vec![Layer::Dev];
    for layer in [Layer::Loc, Layer::Cus] {
        if db.query_row(
            "SELECT EXISTS(SELECT 1 FROM layer_grants WHERE user=? AND app=? AND layer=?)",
            [user, app, layer.name()],
            |r| r.get(0),
        )? {
            layers.push(layer);
        }
    }
    Ok(layers)
}
