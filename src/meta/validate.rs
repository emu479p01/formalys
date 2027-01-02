//! Semantic validation and registry construction for a complete artifact set.
use super::changeset::metadata_revision;
use super::locale::normalize_locale;
use super::merge::{apply_extension, normalize_legacy};
use super::registry::{Registry, RegistryParts};
use super::report_layout::validate_report_layout;
use super::schema::validate_artifact;
use super::types::*;
use crate::js::params;
use serde_json::Value;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

/// The longest version a model may carry.
const VERSION_CHARS: usize = 64;

/// What the order of two versions depends on.
struct Version<'a> {
    core: [&'a str; 3],
    pre: Option<&'a str>,
}

/// MAJOR.MINOR.PATCH with an optional `-prerelease`, as SemVer writes them:
/// no leading `v` or zeros, and no build metadata.
fn parse_version(text: &str) -> Option<Version<'_>> {
    if text.len() > VERSION_CHARS {
        return None;
    }
    let (core, pre) = match text.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (text, None),
    };
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    let number = |part: &str| digits(part) && (part == "0" || !part.starts_with('0'));
    let word = |part: &str| {
        !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    };
    if let Some(pre) = pre
        && !pre
            .split('.')
            .all(|part| word(part) && (!digits(part) || number(part)))
    {
        return None;
    }
    let mut parts = core.split('.');
    let core = [parts.next()?, parts.next()?, parts.next()?];
    (parts.next().is_none() && core.iter().all(|part| number(part)))
        .then_some(Version { core, pre })
}

pub(crate) fn is_version(text: &str) -> bool {
    parse_version(text).is_some()
}

/// Numbers without leading zeros, of any length.
fn number_order(a: &str, b: &str) -> Ordering {
    (a.len(), a).cmp(&(b.len(), b))
}

fn prerelease_order(a: &str, b: &str) -> Ordering {
    let numeric = |part: &str| part.bytes().all(|b| b.is_ascii_digit());
    let (mut a, mut b) = (a.split('.'), b.split('.'));
    loop {
        let order = match (a.next(), b.next()) {
            (None, None) => return Ordering::Equal,
            (None, _) => Ordering::Less,
            (_, None) => Ordering::Greater,
            (Some(a), Some(b)) => match (numeric(a), numeric(b)) {
                (true, true) => number_order(a, b),
                (true, false) => Ordering::Less,
                (false, true) => Ordering::Greater,
                (false, false) => a.cmp(b),
            },
        };
        if order != Ordering::Equal {
            return order;
        }
    }
}

/// SemVer order. `None` unless both are versions.
pub(crate) fn version_order(a: &str, b: &str) -> Option<Ordering> {
    let (a, b) = (parse_version(a)?, parse_version(b)?);
    let core = a
        .core
        .iter()
        .zip(b.core)
        .map(|(a, b)| number_order(a, b))
        .find(|order| *order != Ordering::Equal);
    Some(core.unwrap_or_else(|| match (a.pre, b.pre) {
        (None, None) => Ordering::Equal,
        // A release follows its prereleases.
        (None, _) => Ordering::Greater,
        (_, None) => Ordering::Less,
        (Some(a), Some(b)) => prerelease_order(a, b),
    }))
}

/// The model versions of an app manifest that are not written as versions.
pub(crate) fn version_diagnostics(manifest: &Value) -> Vec<SchemaDiagnostic> {
    manifest["models"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .filter(|(_, model)| {
            model
                .get("version")
                .is_some_and(|version| !version.as_str().is_some_and(is_version))
        })
        .map(|(index, model)| SchemaDiagnostic {
            path: format!("/models/{index}/version"),
            code: INVALID_VERSION.into(),
            message: format!(
                "Version of model '{}' must be MAJOR.MINOR.PATCH, optionally with -prerelease, \
                 such as 1.4.0 or 2.0.0-rc.1 (at most {VERSION_CHARS} characters)",
                model["name"].as_str().unwrap_or_default()
            ),
        })
        .collect()
}

/// Drops what `diagnostics` says of a version that is as it was stored: it was
/// accepted before versions were checked, and counts as none.
pub fn forgive_stored_versions(
    diagnostics: &mut Vec<SchemaDiagnostic>,
    manifest: &Value,
    stored: &[Value],
) {
    let Some(before) = stored
        .iter()
        .find(|item| kind_of(item) == "app" && name_of(item) == name_of(manifest))
        .and_then(|item| item["models"].as_array())
    else {
        return;
    };
    diagnostics.retain(|item| {
        item.code != INVALID_VERSION
            || !manifest["models"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
                .any(|(index, model)| {
                    item.path == format!("/models/{index}/version")
                        && before.iter().any(|old| {
                            old["name"] == model["name"]
                                && old.get("version") == model.get("version")
                        })
                })
    });
}

pub(crate) const INVALID_VERSION: &str = "invalid_version";

fn kind_of(artifact: &Value) -> &str {
    artifact.get("kind").and_then(Value::as_str).unwrap_or("")
}
fn name_of(artifact: &Value) -> &str {
    artifact.get("name").and_then(Value::as_str).unwrap_or("")
}
fn app_of(artifact: &Value) -> &str {
    if kind_of(artifact) == "app" {
        name_of(artifact)
    } else {
        artifact.get("app").and_then(Value::as_str).unwrap_or("")
    }
}
fn model_of(artifact: &Value) -> &str {
    artifact.get("model").and_then(Value::as_str).unwrap_or("")
}
type OwnerMap = HashMap<(String, String), String>;

fn owner_key(kind: &str, name: &str) -> (String, String) {
    (kind.to_string(), name.to_string())
}

fn owner_app<'a>(map: &'a OwnerMap, kind: &str, name: &str) -> &'a str {
    map.get(&owner_key(kind, name))
        .map(String::as_str)
        .unwrap_or("")
}

fn layer_of(artifact: &Value) -> Layer {
    Layer::parse(
        artifact
            .get("layer")
            .and_then(Value::as_str)
            .unwrap_or("SYS"),
    )
    .unwrap_or(Layer::SYS)
}

fn err(kind: &str, name: &str, error: impl Into<String>) -> RegistryError {
    RegistryError {
        kind: kind.into(),
        name: name.into(),
        error: error.into(),
    }
}

fn parse<T: serde::de::DeserializeOwned>(value: &Value) -> Option<T> {
    serde_json::from_value(value.clone()).ok()
}

/// Build an immutable registry from stored artifacts. Any semantic error fails the set.
pub fn build_registry(artifacts: &[Value]) -> Result<Registry, Vec<RegistryError>> {
    let (registry, errors) = build_registry_inner(artifacts);
    if errors.is_empty() {
        Ok(registry)
    } else {
        Err(errors)
    }
}

/// Preview a candidate set, collecting per-artifact errors without requiring a live snapshot.
pub fn preview_registry(artifacts: &[Value]) -> (Registry, Vec<RegistryError>) {
    build_registry_inner(artifacts)
}

fn build_registry_inner(artifacts: &[Value]) -> (Registry, Vec<RegistryError>) {
    let mut errors = Vec::new();
    let mut normalized = Vec::new();
    for artifact in artifacts {
        let item = normalize_legacy(artifact);
        let mut diagnostics = validate_artifact(&item);
        // Stored before versions were checked: it loads, and reads as none.
        diagnostics.retain(|item| item.code != INVALID_VERSION);
        if !diagnostics.is_empty() {
            errors.push(err(
                kind_of(&item),
                name_of(&item),
                diagnostics
                    .iter()
                    .map(|item| format!("{} {}", item.path, item.message))
                    .collect::<Vec<_>>()
                    .join("; "),
            ));
            continue;
        }
        normalized.push(item);
    }

    let mut apps: HashMap<String, AppManifest> = HashMap::new();
    for artifact in &normalized {
        if kind_of(artifact) != "app" {
            continue;
        }
        if let Some(mut manifest) = parse::<AppManifest>(artifact) {
            if let Some(locale) = manifest.default_locale.clone() {
                match normalize_locale(&locale, "defaultLocale") {
                    Ok(canonical) => manifest.default_locale = Some(canonical),
                    Err(message) => errors.push(err("app", &manifest.name, message)),
                }
            }
            if let Some(icon) = &manifest.icon
                && !is_icon_name(icon)
            {
                errors.push(err("app", &manifest.name, format!("unknown icon '{icon}'")));
            }
            apps.insert(manifest.name.clone(), manifest);
        }
    }

    detect_app_graph(&apps, &mut errors);

    let invalid_apps: HashSet<String> = errors
        .iter()
        .filter(|error| error.kind == "app")
        .map(|error| error.name.clone())
        .collect();

    let mut ordered: Vec<Value> = Vec::new();
    for mut artifact in normalized
        .into_iter()
        .filter(|artifact| !invalid_apps.contains(app_of(artifact)))
    {
        if kind_of(&artifact) == "app" {
            ordered.push(artifact);
            continue;
        }
        if resolve_placement(&mut artifact, &apps, &mut errors) {
            ordered.push(artifact);
        }
    }
    let app_rank = app_registration_order(&apps);
    ordered.sort_by(|a, b| {
        let ext = is_extension_kind(kind_of(a)) as i32 - is_extension_kind(kind_of(b)) as i32;
        if ext != 0 {
            return ext.cmp(&0);
        }
        layer_of(a)
            .index()
            .cmp(&layer_of(b).index())
            .then_with(|| {
                app_rank
                    .get(app_of(a))
                    .copied()
                    .unwrap_or(usize::MAX)
                    .cmp(&app_rank.get(app_of(b)).copied().unwrap_or(usize::MAX))
            })
            .then_with(|| {
                format!("{}:{}", kind_of(a), name_of(a)).cmp(&format!(
                    "{}:{}",
                    kind_of(b),
                    name_of(b)
                ))
            })
    });

    let mut sources = Vec::new();
    let mut warnings = Vec::new();
    let mut bases: HashMap<(String, String), Value> = HashMap::new();
    let mut artifact_app = OwnerMap::new();
    let mut identities = HashSet::new();
    let mut extension_targets = HashSet::new();
    let mut extension_names = HashSet::new();
    let mut base_names: HashMap<String, String> = HashMap::new();
    let mut base_apps: HashMap<(String, String), String> = HashMap::new();
    // SQLite compares identifiers case-insensitively, so table owners are keyed
    // by the lowercase name. Each entry keeps the name as written.
    let mut table_owners: HashMap<String, Vec<(String, Layer, String)>> = HashMap::new();

    for artifact in ordered {
        if kind_of(&artifact) == "app" {
            sources.push(artifact);
            continue;
        }
        let app = app_of(&artifact).to_string();
        let prefix = name_prefix(&app);
        if !name_of(&artifact).starts_with(&prefix) {
            errors.push(err(
                kind_of(&artifact),
                name_of(&artifact),
                format!(
                    "{} '{}' must start with '{prefix}'",
                    kind_of(&artifact),
                    name_of(&artifact)
                ),
            ));
            continue;
        }
        let identity = ArtifactId::of(&artifact)
            .map(|id| id.key())
            .unwrap_or_else(|| format!("{}:{}", kind_of(&artifact), name_of(&artifact)));
        if !identities.insert(identity) {
            errors.push(err(
                kind_of(&artifact),
                name_of(&artifact),
                format!(
                    "Duplicate artifact identity '{}:{}' in app '{}' model '{}'",
                    kind_of(&artifact),
                    name_of(&artifact),
                    app,
                    model_of(&artifact)
                ),
            ));
            continue;
        }
        if kind_of(&artifact) == "table" {
            table_owners
                .entry(name_of(&artifact).to_ascii_lowercase())
                .or_default()
                .push((
                    app.clone(),
                    layer_of(&artifact),
                    name_of(&artifact).to_string(),
                ));
        }
        if is_extension_kind(kind_of(&artifact)) {
            if !extension_names.insert(name_of(&artifact).to_string()) {
                errors.push(err(
                    kind_of(&artifact),
                    name_of(&artifact),
                    format!(
                        "Duplicate extension '{}' (app '{}')",
                        name_of(&artifact),
                        app
                    ),
                ));
                continue;
            }
        } else if let Some(existing_kind) = base_names.get(name_of(&artifact)) {
            if existing_kind != kind_of(&artifact) {
                errors.push(err(
                    kind_of(&artifact),
                    name_of(&artifact),
                    format!(
                        "{} '{}' is already used by {}",
                        kind_of(&artifact),
                        name_of(&artifact),
                        existing_kind
                    ),
                ));
                continue;
            }
        } else {
            base_names.insert(
                name_of(&artifact).to_string(),
                kind_of(&artifact).to_string(),
            );
        }

        if !is_extension_kind(kind_of(&artifact)) {
            let key = (
                kind_of(&artifact).to_string(),
                name_of(&artifact).to_string(),
            );
            if let Some(existing_app) = base_apps.get(&key) {
                if existing_app != &app {
                    errors.push(err(
                        kind_of(&artifact),
                        name_of(&artifact),
                        format!(
                            "{} '{}' cannot be shared by different apps",
                            kind_of(&artifact),
                            name_of(&artifact),
                        ),
                    ));
                    continue;
                }
            } else {
                base_apps.insert(key, app.clone());
            }
        }

        if is_extension_kind(kind_of(&artifact)) {
            if !name_of(&artifact).ends_with("_Extension") {
                errors.push(err(
                    kind_of(&artifact),
                    name_of(&artifact),
                    format!(
                        "Extension '{}' must end with '_Extension'",
                        name_of(&artifact)
                    ),
                ));
                continue;
            }
            if let Err(error) = register_extension(
                &artifact,
                &app,
                &bases,
                &artifact_app,
                &apps,
                &mut extension_targets,
                &mut warnings,
            ) {
                errors.push(err(kind_of(&artifact), name_of(&artifact), error));
                continue;
            }
            let target_field = extension_target_field(kind_of(&artifact)).unwrap();
            let target = artifact
                .get(target_field)
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let base_kind = base_kind_for_extension(kind_of(&artifact)).unwrap();
            if let Some(base) = bases.get_mut(&(base_kind.to_string(), target))
                && let Err(error) = apply_extension(base, &artifact)
            {
                errors.push(err(kind_of(&artifact), name_of(&artifact), error));
                continue;
            }
            artifact_app.insert(owner_key(kind_of(&artifact), name_of(&artifact)), app);
            sources.push(artifact);
            continue;
        }

        let key = (
            kind_of(&artifact).to_string(),
            name_of(&artifact).to_string(),
        );
        if let Some(existing) = bases.get(&key) {
            let new_layer = layer_of(&artifact);
            let old_layer = layer_of(existing);
            if new_layer.index() > old_layer.index() {
                bases.insert(key, artifact.clone());
                artifact_app.insert(owner_key(kind_of(&artifact), name_of(&artifact)), app);
            } else if new_layer.index() == old_layer.index() {
                errors.push(err(
                    kind_of(&artifact),
                    name_of(&artifact),
                    format!(
                        "Duplicate {} '{}' in layer '{}'",
                        kind_of(&artifact),
                        name_of(&artifact),
                        new_layer.as_str()
                    ),
                ));
                continue;
            }
        } else {
            bases.insert(key, artifact.clone());
            artifact_app.insert(owner_key(kind_of(&artifact), name_of(&artifact)), app);
        }
        sources.push(artifact);
    }

    reject_unrelated_table_collisions(&table_owners, &apps, &mut errors);
    validate_references(&bases, &artifact_app, &apps, &mut errors);

    let mut tables = HashMap::new();
    let mut enums = HashMap::new();
    let mut forms = HashMap::new();
    let mut menus = HashMap::new();
    let mut privileges = HashMap::new();
    let mut duties = HashMap::new();
    let mut roles = HashMap::new();
    let mut views = HashMap::new();
    let mut charts = HashMap::new();
    let mut reports = HashMap::new();
    let mut data_entities = HashMap::new();
    let mut scripts = HashMap::new();
    let mut functions = HashMap::new();
    let mut translations = HashMap::new();
    for ((kind, name), value) in &bases {
        match kind.as_str() {
            "table" => {
                if let Some(item) = parse(value) {
                    tables.insert(name.clone(), item);
                }
            }
            "enum" => {
                if let Some(item) = parse(value) {
                    enums.insert(name.clone(), item);
                }
            }
            "form" => {
                if let Some(item) = parse(value) {
                    forms.insert(name.clone(), item);
                }
            }
            "menu" => {
                if let Some(item) = parse(value) {
                    menus.insert(name.clone(), item);
                }
            }
            "privilege" => {
                if let Some(item) = parse(value) {
                    privileges.insert(name.clone(), item);
                }
            }
            "duty" => {
                if let Some(item) = parse(value) {
                    duties.insert(name.clone(), item);
                }
            }
            "role" => {
                if let Some(item) = parse(value) {
                    roles.insert(name.clone(), item);
                }
            }
            "view" => {
                if let Some(item) = parse(value) {
                    views.insert(name.clone(), item);
                }
            }
            "chart" => {
                if let Some(item) = parse(value) {
                    charts.insert(name.clone(), item);
                }
            }
            "report" => {
                if let Some(item) = parse(value) {
                    reports.insert(name.clone(), item);
                }
            }
            "dataEntity" => {
                if let Some(item) = parse(value) {
                    data_entities.insert(name.clone(), item);
                }
            }
            "script" => {
                if let Some(item) = parse(value) {
                    scripts.insert(name.clone(), item);
                }
            }
            "function" => {
                if let Some(item) = parse(value) {
                    functions.insert(name.clone(), item);
                }
            }
            "translation" => {
                if let Some(item) = parse(value) {
                    translations.insert(name.clone(), item);
                }
            }
            _ => {}
        }
    }

    (
        Registry::from_inner(
            RegistryParts {
                revision: metadata_revision(&sources),
                apps,
                tables,
                enums,
                forms,
                menus,
                privileges,
                duties,
                roles,
                views,
                charts,
                reports,
                data_entities,
                scripts,
                functions,
                translations,
                artifact_app,
                sources,
                warnings,
            }
            .into(),
        ),
        errors,
    )
}

fn resolve_placement(
    artifact: &mut Value,
    apps: &HashMap<String, AppManifest>,
    errors: &mut Vec<RegistryError>,
) -> bool {
    let app = app_of(artifact).to_string();
    let Some(manifest) = apps.get(&app) else {
        errors.push(err(
            kind_of(artifact),
            name_of(artifact),
            format!(
                "{} '{}': app is required",
                kind_of(artifact),
                name_of(artifact)
            ),
        ));
        return false;
    };
    if model_of(artifact).is_empty()
        && let Some(first) = manifest.models.as_ref().and_then(|models| models.first())
    {
        artifact
            .as_object_mut()
            .unwrap()
            .insert("model".into(), Value::String(first.name.clone()));
    }
    let model_name = model_of(artifact).to_string();
    let Some(model) = manifest
        .models
        .as_ref()
        .and_then(|models| models.iter().find(|item| item.name == model_name))
    else {
        errors.push(err(
            kind_of(artifact),
            name_of(artifact),
            format!(
                "{} '{}': unknown model '{}' for app '{}'",
                kind_of(artifact),
                name_of(artifact),
                model_name,
                app
            ),
        ));
        return false;
    };
    artifact
        .as_object_mut()
        .unwrap()
        .insert("layer".into(), Value::String(model.layer.as_str().into()));
    artifact
        .as_object_mut()
        .unwrap()
        .insert("app".into(), Value::String(app));
    true
}

fn app_registration_order(apps: &HashMap<String, AppManifest>) -> HashMap<String, usize> {
    let mut names: Vec<String> = apps.keys().cloned().collect();
    names.sort_by(|a, b| {
        if a == "system" {
            return std::cmp::Ordering::Less;
        }
        if b == "system" {
            return std::cmp::Ordering::Greater;
        }
        a.cmp(b)
    });
    let mut ordered = Vec::new();
    let mut visiting = HashSet::new();
    fn visit(
        name: &str,
        apps: &HashMap<String, AppManifest>,
        ordered: &mut Vec<String>,
        visiting: &mut HashSet<String>,
    ) {
        if ordered.iter().any(|item| item == name) || !visiting.insert(name.to_string()) {
            return;
        }
        if let Some(manifest) = apps.get(name) {
            for dependency in manifest.depends_on.as_ref().into_iter().flatten() {
                if apps.contains_key(dependency) {
                    visit(dependency, apps, ordered, visiting);
                }
            }
        }
        visiting.remove(name);
        ordered.push(name.to_string());
    }
    for name in &names {
        visit(name, apps, &mut ordered, &mut visiting);
    }
    ordered
        .into_iter()
        .enumerate()
        .map(|(index, name)| (name, index))
        .collect()
}

fn detect_app_graph(apps: &HashMap<String, AppManifest>, errors: &mut Vec<RegistryError>) {
    for (name, manifest) in apps {
        for dependency in manifest.depends_on.as_ref().into_iter().flatten() {
            if !apps.contains_key(dependency) {
                errors.push(err(
                    "app",
                    name,
                    format!("App '{name}' depends on '{dependency}' which is not loaded"),
                ));
            }
        }
    }
    let mut visiting = Vec::new();
    let mut visited = HashSet::new();
    fn visit(
        name: &str,
        apps: &HashMap<String, AppManifest>,
        visiting: &mut Vec<String>,
        visited: &mut HashSet<String>,
        errors: &mut Vec<RegistryError>,
    ) {
        if let Some(at) = visiting.iter().position(|item| item == name) {
            let cycle = visiting[at..]
                .iter()
                .cloned()
                .chain(std::iter::once(name.to_string()))
                .collect::<Vec<_>>();
            let label = cycle.join(" -> ");
            for member in cycle.iter().take(cycle.len().saturating_sub(1)) {
                errors.push(err("app", member, format!("App dependency cycle: {label}")));
            }
            return;
        }
        if !visited.insert(name.to_string()) {
            return;
        }
        visiting.push(name.to_string());
        if let Some(manifest) = apps.get(name) {
            for dependency in manifest.depends_on.as_ref().into_iter().flatten() {
                if apps.contains_key(dependency) {
                    visit(dependency, apps, visiting, visited, errors);
                }
            }
        }
        visiting.pop();
    }
    for name in apps.keys() {
        visit(name, apps, &mut visiting, &mut visited, errors);
    }
    let mut invalid: HashSet<String> = errors
        .iter()
        .filter(|error| error.kind == "app")
        .map(|error| error.name.clone())
        .collect();
    let mut changed = true;
    while changed {
        changed = false;
        for (name, manifest) in apps {
            if invalid.contains(name) {
                continue;
            }
            if manifest
                .depends_on
                .as_ref()
                .into_iter()
                .flatten()
                .any(|dependency| invalid.contains(dependency))
            {
                invalid.insert(name.clone());
                errors.push(err(
                    "app",
                    name,
                    format!("App '{name}' depends on an invalid App"),
                ));
                changed = true;
            }
        }
    }
}

fn register_extension(
    artifact: &Value,
    app: &str,
    bases: &HashMap<(String, String), Value>,
    artifact_app: &OwnerMap,
    apps: &HashMap<String, AppManifest>,
    extension_targets: &mut HashSet<String>,
    warnings: &mut Vec<RegistryWarning>,
) -> Result<(), String> {
    let kind = kind_of(artifact);
    let field = extension_target_field(kind).unwrap();
    let target_name = artifact.get(field).and_then(Value::as_str).unwrap_or("");
    let base_kind = base_kind_for_extension(kind).unwrap();
    let Some(target) = bases.get(&(base_kind.to_string(), target_name.to_string())) else {
        return Err(format!(
            "Extension '{}': unknown {field} '{target_name}'",
            name_of(artifact)
        ));
    };
    if !layer_of(artifact).can_extend(layer_of(target)) {
        return Err(format!(
            "Extension '{}': layer '{}' must be higher than target '{target_name}' layer '{}'",
            name_of(artifact),
            layer_of(artifact).as_str(),
            layer_of(target).as_str()
        ));
    }
    let target_app = owner_app(artifact_app, base_kind, target_name);
    if target_app == "system" || target_name.starts_with("FW_") {
        return Err(format!(
            "Extension '{}': Framework metadata '{target_name}' is read-only",
            name_of(artifact)
        ));
    }
    if !target_app.is_empty() && target_app != app && !app_depends(apps, app, target_app) {
        return Err(format!(
            "Extension '{}': app '{app}' must depend on '{target_app}'",
            name_of(artifact)
        ));
    }
    let tuple = format!("{app}:{}:{kind}:{target_name}", model_of(artifact));
    if !extension_targets.insert(tuple) {
        return Err(format!(
            "Model '{}' already has a {kind} for '{target_name}'",
            model_of(artifact)
        ));
    }
    let canonical = canonical_extension_name(app, model_of(artifact), target_name);
    if name_of(artifact) != canonical {
        warnings.push(RegistryWarning {
            app: app.to_string(),
            message: format!(
                "Extension '{}' uses a legacy name; canonical name is '{canonical}'",
                name_of(artifact)
            ),
        });
    }
    Ok(())
}

fn reject_unrelated_table_collisions(
    table_owners: &HashMap<String, Vec<(String, Layer, String)>>,
    apps: &HashMap<String, AppManifest>,
    errors: &mut Vec<RegistryError>,
) {
    for owners in table_owners.values() {
        for (index, (app, layer, name)) in owners.iter().enumerate() {
            for (other_app, other_layer, _) in owners.iter().skip(index + 1) {
                if app == other_app {
                    if layer == other_layer {
                        errors.push(err(
                            "table",
                            name,
                            format!(
                                "Duplicate table '{name}' in layer '{}' for app '{app}'",
                                layer.as_str()
                            ),
                        ));
                    }
                    continue;
                }
                let related =
                    app_depends(apps, app, other_app) || app_depends(apps, other_app, app);
                if !related {
                    errors.push(err(
                        "table",
                        name,
                        format!(
                            "Physical table '{name}' collides between unrelated apps '{app}' and '{other_app}'"
                        ),
                    ));
                } else if layer == other_layer {
                    errors.push(err(
                        "table",
                        name,
                        format!(
                            "Physical table '{name}' is defined twice in layer '{}'",
                            layer.as_str()
                        ),
                    ));
                }
            }
        }
    }
}

fn app_depends(apps: &HashMap<String, AppManifest>, app: &str, target: &str) -> bool {
    fn walk(
        apps: &HashMap<String, AppManifest>,
        app: &str,
        target: &str,
        seen: &mut HashSet<String>,
    ) -> bool {
        if !seen.insert(app.to_string()) {
            return false;
        }
        apps.get(app)
            .and_then(|manifest| manifest.depends_on.as_ref())
            .into_iter()
            .flatten()
            .any(|dependency| dependency == target || walk(apps, dependency, target, seen))
    }
    walk(apps, app, target, &mut HashSet::new())
}

fn field_encrypted(table: &Value, name: &str) -> bool {
    table
        .get("fields")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .any(|field| {
            field.get("name").and_then(Value::as_str) == Some(name)
                && field.get("encrypted") == Some(&Value::Bool(true))
        })
}

fn table_fields(table: &Value) -> Vec<String> {
    table
        .get("fields")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|field| {
            field
                .get("name")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .collect()
}

fn validate_references(
    bases: &HashMap<(String, String), Value>,
    artifact_app: &OwnerMap,
    apps: &HashMap<String, AppManifest>,
    errors: &mut Vec<RegistryError>,
) {
    let tables: HashMap<&str, &Value> = bases
        .iter()
        .filter(|((kind, _), _)| kind == "table")
        .map(|((_, name), value)| (name.as_str(), value))
        .collect();
    let enums: HashSet<&str> = bases
        .keys()
        .filter(|(kind, _)| kind == "enum")
        .map(|(_, name)| name.as_str())
        .collect();
    let forms: HashSet<&str> = bases
        .keys()
        .filter(|(kind, _)| kind == "form")
        .map(|(_, name)| name.as_str())
        .collect();
    let functions: HashSet<&str> = bases
        .keys()
        .filter(|(kind, _)| kind == "function")
        .map(|(_, name)| name.as_str())
        .collect();
    let reports: HashSet<&str> = bases
        .keys()
        .filter(|(kind, _)| kind == "report")
        .map(|(_, name)| name.as_str())
        .collect();
    let views: HashMap<&str, &Value> = bases
        .iter()
        .filter(|((kind, _), _)| kind == "view")
        .map(|((_, name), value)| (name.as_str(), value))
        .collect();
    let charts: HashMap<&str, &Value> = bases
        .iter()
        .filter(|((kind, _), _)| kind == "chart")
        .map(|((_, name), value)| (name.as_str(), value))
        .collect();

    for ((kind, name), form) in bases.iter().filter(|((kind, _), _)| kind == "form") {
        let table = form.get("table").and_then(Value::as_str).unwrap_or("");
        for action in form
            .get("actions")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if action
                .get("type")
                .and_then(Value::as_str)
                .is_some_and(|kind| kind != "function")
                || action.get("picker").is_some()
            {
                continue;
            }
            let target = action
                .get("target")
                .or_else(|| action.get("action"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if let Some(other) = bases
                .get(&owner_key("function", target))
                .and_then(|function| function.get("recordTable"))
                .and_then(Value::as_str)
                && other != table
            {
                errors.push(err(
                    kind,
                    name,
                    format!(
                        "Form '{name}': function '{target}' works on a record of '{other}', not '{table}'"
                    ),
                ));
            }
        }
    }

    for ((kind, name), table) in bases.iter().filter(|((kind, _), _)| kind == "table") {
        let mut seen = HashSet::new();
        for field in table
            .get("fields")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let field_name = field.get("name").and_then(Value::as_str).unwrap_or("");
            if is_system_field(field_name) {
                errors.push(err(
                    kind,
                    name,
                    format!("{name}.{field_name}: '{field_name}' is a reserved system field"),
                ));
            }
            if !seen.insert(field_name.to_string()) {
                errors.push(err(
                    kind,
                    name,
                    format!("{name}: duplicate field '{field_name}'"),
                ));
            }
            let field_type = field.get("type").and_then(Value::as_str).unwrap_or("");
            if field.get("multiline") == Some(&Value::Bool(true)) && field_type != "string" {
                errors.push(err(
                    kind,
                    name,
                    format!("{name}.{field_name}: multiline is supported only on string fields"),
                ));
            }
            // Also on the merged table: an extension may set it on a field of the base.
            if field.get("decimals").is_some() && field_type != "real" {
                errors.push(err(
                    kind,
                    name,
                    format!("{name}.{field_name}: decimals is supported only on real fields"),
                ));
            }
            if field_type == "enum" {
                let enum_name = field.get("enumName").and_then(Value::as_str).unwrap_or("");
                if !enums.contains(enum_name) {
                    errors.push(err(
                        kind,
                        name,
                        format!("{name}.{field_name}: unknown enum '{enum_name}'"),
                    ));
                } else {
                    require_depends(name, enum_name, artifact_app, apps, errors, kind, "enum");
                }
            }
            if field_type == "reference" {
                let ref_table = field
                    .get("reference")
                    .and_then(|reference| reference.get("table"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if !tables.contains_key(ref_table) {
                    errors.push(err(
                        kind,
                        name,
                        format!("{name}.{field_name}: unknown reference table '{ref_table}'"),
                    ));
                } else {
                    require_depends(name, ref_table, artifact_app, apps, errors, kind, "table");
                }
            }
            if field.get("encrypted") == Some(&Value::Bool(true)) && field_type != "string" {
                errors.push(err(
                    kind,
                    name,
                    format!("{name}.{field_name}: encrypted is supported only on string fields"),
                ));
            }
            if field.get("encrypted") == Some(&Value::Bool(true)) && field.get("default").is_some()
            {
                errors.push(err(
                    kind,
                    name,
                    format!("{name}.{field_name}: encrypted fields cannot define a default"),
                ));
            }
        }
        if let Some(title) = table.get("titleField").and_then(Value::as_str) {
            if !seen.contains(title) {
                errors.push(err(
                    kind,
                    name,
                    format!("{name}: titleField '{title}' does not exist"),
                ));
            }
            if field_encrypted(table, title) {
                errors.push(err(
                    kind,
                    name,
                    format!("{name}: encrypted field '{title}' cannot be the titleField"),
                ));
            }
        }
        for index in table
            .get("indexes")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let index_name = index.get("name").and_then(Value::as_str).unwrap_or("");
            for field_name in index
                .get("fields")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                if !seen.contains(field_name) {
                    errors.push(err(
                        kind,
                        name,
                        format!("{name}: index '{index_name}' uses unknown field '{field_name}'"),
                    ));
                }
                if field_encrypted(table, field_name) {
                    errors.push(err(
                        kind,
                        name,
                        format!(
                            "{name}: index '{index_name}' cannot use encrypted field '{field_name}'"
                        ),
                    ));
                }
            }
        }
        for field in table
            .get("fields")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let field_name = field.get("name").and_then(Value::as_str).unwrap_or("");
            let Some(reference) = field.get("reference") else {
                continue;
            };
            let ref_table_name = reference.get("table").and_then(Value::as_str).unwrap_or("");
            let Some(ref_table) = tables.get(ref_table_name) else {
                continue;
            };
            for display in reference
                .get("displayFields")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .chain(reference.get("displayField").and_then(Value::as_str))
            {
                if display != "id" && !table_fields(ref_table).iter().any(|item| item == display) {
                    errors.push(err(kind, name, format!("{name}.{field_name}: unknown lookup display field '{display}' on '{ref_table_name}'")));
                }
                if field_encrypted(ref_table, display) {
                    errors.push(err(
                        kind,
                        name,
                        format!(
                            "{name}.{field_name}: encrypted field '{display}' cannot be a lookup display field"
                        ),
                    ));
                }
            }
            for filter in reference
                .get("filters")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let filter_field = filter.get("field").and_then(Value::as_str).unwrap_or("");
                if filter_field != "id"
                    && !table_fields(ref_table)
                        .iter()
                        .any(|item| item == filter_field)
                {
                    errors.push(err(kind, name, format!("{name}.{field_name}: lookup filter uses unknown field '{filter_field}' on '{ref_table_name}'")));
                }
                if field_encrypted(ref_table, filter_field) {
                    errors.push(err(
                        kind,
                        name,
                        format!(
                            "{name}.{field_name}: lookup filters cannot use encrypted field '{filter_field}'"
                        ),
                    ));
                }
            }
            for copy in reference
                .get("copyFields")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let from = copy.get("from").and_then(Value::as_str).unwrap_or("");
                let to = copy.get("to").and_then(Value::as_str).unwrap_or("");
                if !table_fields(ref_table).iter().any(|item| item == from)
                    && !is_system_field(from)
                {
                    errors.push(err(kind, name, format!("{name}.{field_name}: copyFields 'from' unknown field '{from}' on '{ref_table_name}'")));
                }
                if field_encrypted(ref_table, from) {
                    errors.push(err(
                        kind,
                        name,
                        format!(
                            "{name}.{field_name}: copyFields cannot read encrypted field '{from}'"
                        ),
                    ));
                }
                if to == field_name || !seen.contains(to) {
                    errors.push(err(
                        kind,
                        name,
                        format!(
                            "{name}.{field_name}: copyFields 'to' unknown/invalid field '{to}'"
                        ),
                    ));
                }
            }
            if field.get("mandatory") == Some(&Value::Bool(true))
                && reference.get("onDelete").and_then(Value::as_str) == Some("setNull")
            {
                errors.push(err(
                    kind,
                    name,
                    format!(
                        "{name}.{field_name}: mandatory references cannot use onDelete 'setNull'"
                    ),
                ));
            }
        }
    }

    for ((kind, name), form) in bases.iter().filter(|((kind, _), _)| kind == "form") {
        let table_name = form.get("table").and_then(Value::as_str).unwrap_or("");
        let Some(table) = tables.get(table_name) else {
            errors.push(err(
                kind,
                name,
                format!("Form '{name}': unknown table '{table_name}'"),
            ));
            continue;
        };
        require_depends(name, table_name, artifact_app, apps, errors, kind, "table");
        let mut field_names: HashSet<String> = table_fields(table).into_iter().collect();
        field_names.extend(SYSTEM_FIELDS.iter().map(|item| item.to_string()));
        let check = |fields: Option<&Vec<Value>>, where_: &str, errors: &mut Vec<RegistryError>| {
            for field in fields.into_iter().flatten().filter_map(Value::as_str) {
                if !field_names.contains(field) {
                    errors.push(err(
                        kind,
                        name,
                        format!("Form '{name}' {where_}: unknown field '{field}'"),
                    ));
                }
            }
        };
        for action in form
            .get("actions")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            validate_form_action(
                action,
                name,
                table,
                None,
                &format!("Form '{name}'"),
                &functions,
                &reports,
                &tables,
                artifact_app,
                apps,
                errors,
                kind,
            );
        }
        check(
            form.get("listFields").and_then(Value::as_array),
            "listFields",
            errors,
        );
        check(
            form.get("filterFields").and_then(Value::as_array),
            "filterFields",
            errors,
        );
        for field in form
            .get("filterFields")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if field_encrypted(table, field) {
                errors.push(err(
                    kind,
                    name,
                    format!("Form '{name}' filterFields cannot use encrypted field '{field}'"),
                ));
            }
        }
        for group in form
            .get("groups")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            check(
                group.get("fields").and_then(Value::as_array),
                "group",
                errors,
            );
        }
        for line in form
            .get("lines")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let line_table = line.get("table").and_then(Value::as_str).unwrap_or("");
            let ref_field = line.get("refField").and_then(Value::as_str).unwrap_or("");
            let Some(line_meta) = tables.get(line_table) else {
                errors.push(err(
                    kind,
                    name,
                    format!("Form '{name}': unknown line table '{line_table}'"),
                ));
                continue;
            };
            if !table_fields(line_meta).iter().any(|item| item == ref_field) {
                errors.push(err(
                    kind,
                    name,
                    format!(
                        "Form '{name}': line table '{line_table}' has no refField '{ref_field}'"
                    ),
                ));
            }
            require_depends(name, line_table, artifact_app, apps, errors, kind, "table");
            for field in line
                .get("fields")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                if !table_fields(line_meta).iter().any(|item| item == field)
                    && !is_system_field(field)
                {
                    errors.push(err(
                        kind,
                        name,
                        format!("Form '{name}' line '{line_table}': unknown field '{field}'"),
                    ));
                }
            }
            if line
                .get("fields")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .any(|field| field.as_str() == Some(ref_field))
            {
                errors.push(err(kind, name, format!("Form '{name}': line '{line_table}' cannot display its own refField '{ref_field}' as an editable column")));
            }
            for action in line
                .get("actions")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                validate_form_action(
                    action,
                    name,
                    table,
                    Some(line_meta),
                    &format!("Form '{name}' line '{line_table}'"),
                    &functions,
                    &reports,
                    &tables,
                    artifact_app,
                    apps,
                    errors,
                    kind,
                );
            }
            for agg in line
                .get("aggregates")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let func = agg.get("fn").and_then(Value::as_str).unwrap_or("");
                if func != "count" {
                    let Some(agg_field) = agg.get("field").and_then(Value::as_str) else {
                        errors.push(err(kind, name, format!("Form '{name}' line '{line_table}': aggregate '{func}' requires 'field'")));
                        continue;
                    };
                    let field = line_meta
                        .get("fields")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .find(|item| item.get("name").and_then(Value::as_str) == Some(agg_field));
                    match field {
                        None => errors.push(err(kind, name, format!("Form '{name}' line '{line_table}': aggregate field '{agg_field}' not found"))),
                        Some(field) if !matches!(field.get("type").and_then(Value::as_str), Some("int" | "real")) => {
                            errors.push(err(kind, name, format!("Form '{name}' line '{line_table}': aggregate field '{agg_field}' must be numeric")));
                        }
                        _ => {}
                    }
                }
            }
        }
        for embedded in form
            .get("charts")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let chart_name = embedded.get("chart").and_then(Value::as_str).unwrap_or("");
            let Some(chart) = charts.get(chart_name) else {
                errors.push(err(
                    kind,
                    name,
                    format!("Form '{name}': unknown chart '{chart_name}'"),
                ));
                continue;
            };
            let form_app = owner_app(artifact_app, "form", name);
            let chart_app = owner_app(artifact_app, "chart", chart_name);
            if !form_app.is_empty()
                && !chart_app.is_empty()
                && form_app != chart_app
                && !app_depends(apps, form_app, chart_app)
            {
                errors.push(err(
                    kind,
                    name,
                    format!(
                        "Form '{name}': app '{form_app}' must depend on '{chart_app}' to embed '{chart_name}'"
                    ),
                ));
            }
            validate_form_chart_bindings(
                name,
                chart,
                embedded,
                table,
                &field_names,
                &views,
                errors,
                kind,
            );
        }
    }

    for ((kind, name), menu) in bases.iter().filter(|((kind, _), _)| kind == "menu") {
        validate_menu_items(
            menu.get("items")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[]),
            name,
            &forms,
            &reports,
            &functions,
            artifact_app,
            apps,
            errors,
            kind,
        );
    }

    for ((kind, name), privilege) in bases.iter().filter(|((kind, _), _)| kind == "privilege") {
        for perm in privilege
            .get("tablePermissions")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let table = perm.get("table").and_then(Value::as_str).unwrap_or("");
            if !tables.contains_key(table) {
                errors.push(err(
                    kind,
                    name,
                    format!("Privilege '{name}': unknown table '{table}'"),
                ));
            } else {
                require_depends(name, table, artifact_app, apps, errors, kind, "table");
            }
        }
        for form in privilege
            .get("forms")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if !forms.contains(form) {
                errors.push(err(
                    kind,
                    name,
                    format!("Privilege '{name}': unknown form '{form}'"),
                ));
            } else {
                require_depends(name, form, artifact_app, apps, errors, kind, "form");
            }
        }
        for function in privilege
            .get("functions")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if !functions.contains(function) {
                errors.push(err(
                    kind,
                    name,
                    format!("Privilege '{name}': unknown function '{function}'"),
                ));
            } else {
                require_depends(name, function, artifact_app, apps, errors, kind, "function");
            }
        }
        for report in privilege
            .get("reports")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if !reports.contains(report) {
                errors.push(err(
                    kind,
                    name,
                    format!("Privilege '{name}': unknown report '{report}'"),
                ));
            } else {
                require_depends(name, report, artifact_app, apps, errors, kind, "report");
            }
        }
        for view in privilege
            .get("views")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if !views.contains_key(view) {
                errors.push(err(
                    kind,
                    name,
                    format!("Privilege '{name}': unknown view '{view}'"),
                ));
            } else {
                require_depends(name, view, artifact_app, apps, errors, kind, "view");
            }
        }
    }

    for ((kind, name), duty) in bases.iter().filter(|((kind, _), _)| kind == "duty") {
        for privilege in duty
            .get("privileges")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if !bases.contains_key(&("privilege".into(), privilege.into())) {
                errors.push(err(
                    kind,
                    name,
                    format!("Duty '{name}': unknown privilege '{privilege}'"),
                ));
            } else {
                require_depends(
                    name,
                    privilege,
                    artifact_app,
                    apps,
                    errors,
                    kind,
                    "privilege",
                );
            }
        }
    }
    for ((kind, name), role) in bases.iter().filter(|((kind, _), _)| kind == "role") {
        for duty in role
            .get("duties")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if !bases.contains_key(&("duty".into(), duty.into())) {
                errors.push(err(
                    kind,
                    name,
                    format!("Role '{name}': unknown duty '{duty}'"),
                ));
            } else {
                require_depends(name, duty, artifact_app, apps, errors, kind, "duty");
            }
        }
        for privilege in role
            .get("privileges")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if !bases.contains_key(&("privilege".into(), privilege.into())) {
                errors.push(err(
                    kind,
                    name,
                    format!("Role '{name}': unknown privilege '{privilege}'"),
                ));
            } else {
                require_depends(
                    name,
                    privilege,
                    artifact_app,
                    apps,
                    errors,
                    kind,
                    "privilege",
                );
            }
        }
    }

    for ((kind, name), report) in bases.iter().filter(|((kind, _), _)| kind == "report") {
        let layout_errors: Vec<_> = validate_report_layout(report)
            .into_iter()
            .filter(|item| item.severity == "error")
            .collect();
        if !layout_errors.is_empty() {
            errors.push(err(
                kind,
                name,
                format!(
                    "Report '{name}': {}",
                    layout_errors
                        .iter()
                        .map(|item| format!("{} {}", item.path, item.message))
                        .collect::<Vec<_>>()
                        .join("; ")
                ),
            ));
        }
        let source = report
            .get("dataSource")
            .and_then(Value::as_str)
            .unwrap_or("");
        let Some(table) = tables.get(source) else {
            errors.push(err(
                kind,
                name,
                format!("Report '{name}': unknown dataSource table '{source}'"),
            ));
            continue;
        };
        require_depends(name, source, artifact_app, apps, errors, kind, "table");
        let mut fields: HashSet<String> = table_fields(table).into_iter().collect();
        fields.extend(SYSTEM_FIELDS.iter().map(|item| item.to_string()));
        for parameter in report
            .get("parameters")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let field = parameter.get("field").and_then(Value::as_str).unwrap_or("");
            if !fields.contains(field) {
                errors.push(err(
                    kind,
                    name,
                    format!("Report '{name}': parameter uses unknown field '{field}'"),
                ));
            }
            if field_encrypted(table, field) {
                errors.push(err(
                    kind,
                    name,
                    format!("Report '{name}': parameter cannot use encrypted field '{field}'"),
                ));
            }
        }
        validate_report_bands(
            report
                .get("bands")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[]),
            &fields,
            table,
            name,
            errors,
            kind,
        );
        for line in report
            .get("lineSources")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let line_table = line.get("table").and_then(Value::as_str).unwrap_or("");
            let ref_field = line.get("refField").and_then(Value::as_str).unwrap_or("");
            let Some(line_meta) = tables.get(line_table) else {
                errors.push(err(
                    kind,
                    name,
                    format!("Report '{name}': unknown lineSource table '{line_table}'"),
                ));
                continue;
            };
            require_depends(name, line_table, artifact_app, apps, errors, kind, "table");
            if !table_fields(line_meta).iter().any(|item| item == ref_field) {
                errors.push(err(kind, name, format!("Report '{name}': lineSource table '{line_table}' has no refField '{ref_field}'")));
            }
            let mut line_fields: HashSet<String> = table_fields(line_meta).into_iter().collect();
            line_fields.extend(SYSTEM_FIELDS.iter().map(|item| item.to_string()));
            validate_report_bands(
                line.get("bands")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]),
                &line_fields,
                line_meta,
                name,
                errors,
                kind,
            );
        }
    }

    for ((kind, name), entity) in bases.iter().filter(|((kind, _), _)| kind == "dataEntity") {
        let root = entity
            .get("rootTable")
            .and_then(Value::as_str)
            .unwrap_or("");
        let Some(table) = tables.get(root) else {
            errors.push(err(
                kind,
                name,
                format!("Data entity '{name}': unknown root table '{root}'"),
            ));
            continue;
        };
        require_depends(name, root, artifact_app, apps, errors, kind, "table");
        let mut fields: HashSet<String> = table_fields(table).into_iter().collect();
        fields.insert("id".into());
        if let Some(date_field) = entity.get("businessDateField").and_then(Value::as_str)
            && !fields.contains(date_field)
            && !is_system_field(date_field)
        {
            errors.push(err(
                kind,
                name,
                format!("Data entity '{name}': unknown business date field '{date_field}'"),
            ));
        }
        if entity.get("archiveEligible") == Some(&Value::Bool(true))
            && entity
                .get("businessDateField")
                .and_then(Value::as_str)
                .is_none()
        {
            errors.push(err(
                kind,
                name,
                format!("Data entity '{name}': archiveEligible requires businessDateField"),
            ));
        }
        for line in entity
            .get("lines")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let line_table = line.get("table").and_then(Value::as_str).unwrap_or("");
            let Some(line_meta) = tables.get(line_table) else {
                errors.push(err(
                    kind,
                    name,
                    format!("Data entity '{name}': unknown line table '{line_table}'"),
                ));
                continue;
            };
            require_depends(name, line_table, artifact_app, apps, errors, kind, "table");
            let parent = line
                .get("parentReference")
                .and_then(Value::as_str)
                .unwrap_or("");
            if parent != "id" && !table_fields(line_meta).iter().any(|item| item == parent) {
                errors.push(err(
                    kind,
                    name,
                    format!(
                        "Data entity '{name}': unknown parent reference '{parent}' on '{line_table}'"
                    ),
                ));
            }
        }
        for field in entity
            .get("businessKey")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .chain(
                entity
                    .get("fields")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten(),
            )
            .filter_map(Value::as_str)
        {
            if !fields.contains(field) && !is_system_field(field) {
                errors.push(err(
                    kind,
                    name,
                    format!("Data entity '{name}': unknown root field '{field}'"),
                ));
            }
        }
        for key in entity
            .get("businessKey")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if !entity
                .get("fields")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .any(|field| field.as_str() == Some(key))
            {
                errors.push(err(
                    kind,
                    name,
                    format!(
                        "Data entity '{name}': business key '{key}' must be included in fields"
                    ),
                ));
            }
        }
    }

    for ((kind, name), view) in bases.iter().filter(|((kind, _), _)| kind == "view") {
        validate_view(view, name, kind, &tables, artifact_app, apps, errors);
    }

    for ((kind, name), chart) in bases.iter().filter(|((kind, _), _)| kind == "chart") {
        let view_name = chart.get("view").and_then(Value::as_str).unwrap_or("");
        let Some(view) = views.get(view_name) else {
            errors.push(err(
                kind,
                name,
                format!("Chart '{name}': unknown view '{view_name}'"),
            ));
            continue;
        };
        require_depends(name, view_name, artifact_app, apps, errors, kind, "view");
        let columns: HashSet<&str> = view
            .get("columns")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|column| column.get("name").and_then(Value::as_str))
            .collect();
        let chart_type = chart.get("type").and_then(Value::as_str).unwrap_or("");
        if chart_type != "kpi" {
            let dimension = chart.get("dimension").and_then(Value::as_str).unwrap_or("");
            if !columns.contains(dimension) {
                errors.push(err(
                    kind,
                    name,
                    format!("Chart '{name}': dimension must reference a View output column"),
                ));
            }
        }
        for measure in chart
            .get("measures")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let field = measure.get("field").and_then(Value::as_str).unwrap_or("");
            if !columns.contains(field) {
                errors.push(err(
                    kind,
                    name,
                    format!("Chart '{name}': unknown measure '{field}'"),
                ));
            }
        }
        if chart_type == "kpi"
            && chart
                .get("measures")
                .and_then(Value::as_array)
                .map(Vec::len)
                .unwrap_or(0)
                != 1
        {
            errors.push(err(
                kind,
                name,
                format!("Chart '{name}': KPI charts require exactly one measure"),
            ));
        }
    }

    for ((kind, name), function) in bases.iter().filter(|((kind, _), _)| kind == "function") {
        validate_function_inputs(function, name, bases, &tables, artifact_app, apps, errors);
        if let Some(image) = function.get("imageInput") {
            let table = image.get("table").and_then(Value::as_str).unwrap_or("");
            if !tables.contains_key(table) || table.starts_with("FW_") {
                errors.push(err(
                    kind,
                    name,
                    format!("{name}: image input requires a business table"),
                ));
            } else {
                require_depends(name, table, artifact_app, apps, errors, kind, "table");
            }
            let argument = image
                .get("recordIdArgument")
                .and_then(Value::as_str)
                .unwrap_or("");
            if ["attachmentIds", "__proto__", "constructor", "prototype"].contains(&argument) {
                errors.push(err(
                    kind,
                    name,
                    format!("{name}: invalid image record ID argument"),
                ));
            }
        }
    }

    for ((kind, name), enum_def) in bases.iter().filter(|((kind, _), _)| kind == "enum") {
        let mut names = HashSet::new();
        let mut values = HashSet::new();
        for value in enum_def
            .get("values")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let value_name = value.get("name").and_then(Value::as_str).unwrap_or("");
            if !names.insert(value_name.to_string()) {
                errors.push(err(
                    kind,
                    name,
                    format!("Enum '{name}': duplicate value name '{value_name}'"),
                ));
            }
            if let Some(number) = value.get("value").and_then(Value::as_i64)
                && !values.insert(number)
            {
                errors.push(err(
                    kind,
                    name,
                    format!("Enum '{name}': colliding numeric value '{number}'"),
                ));
            }
        }
    }
}

fn require_depends(
    artifact: &str,
    target: &str,
    artifact_app: &OwnerMap,
    apps: &HashMap<String, AppManifest>,
    errors: &mut Vec<RegistryError>,
    kind: &str,
    target_kind: &str,
) {
    let source_app = owner_app(artifact_app, kind, artifact);
    let target_app = owner_app(artifact_app, target_kind, target);
    if !source_app.is_empty()
        && !target_app.is_empty()
        && source_app != target_app
        && !app_depends(apps, source_app, target_app)
    {
        errors.push(err(
            kind,
            artifact,
            format!("App '{source_app}' must depend on '{target_app}' to use '{target}'"),
        ));
    }
}

/// The parameters, record table and query a function declares.
fn validate_function_inputs(
    function: &Value,
    name: &str,
    bases: &HashMap<(String, String), Value>,
    tables: &HashMap<&str, &Value>,
    artifact_app: &OwnerMap,
    apps: &HashMap<String, AppManifest>,
    errors: &mut Vec<RegistryError>,
) {
    let kind = "function";
    let Some(definition) = parse::<FunctionMeta>(function) else {
        return;
    };
    let choices = |enum_name: &str| -> Vec<i64> {
        bases
            .get(&owner_key("enum", enum_name))
            .and_then(|item| item.get("values"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|item| item.get("value").and_then(Value::as_i64))
            .collect()
    };
    let known_table = |table: &str, errors: &mut Vec<RegistryError>| {
        if !tables.contains_key(table) || table.starts_with("FW_") {
            errors.push(err(kind, name, format!("{name}: unknown table '{table}'")));
            return false;
        }
        require_depends(name, table, artifact_app, apps, errors, kind, "table");
        true
    };
    let image = definition
        .image_input
        .as_ref()
        .and_then(|image| image.get("recordIdArgument"))
        .and_then(Value::as_str);
    let mut seen = HashSet::new();
    for parameter in definition.parameters.iter().flatten() {
        let label = format!("{name}: parameter '{}'", parameter.name);
        let refuse = |reason: &str, errors: &mut Vec<RegistryError>| {
            errors.push(err(kind, name, format!("{label} {reason}")));
        };
        if ["recordId", "id", "query", "attachmentIds", "__proto__"].contains(&&*parameter.name)
            || image == Some(parameter.name.as_str())
        {
            refuse("uses a reserved name", errors);
        }
        if !seen.insert(parameter.name.as_str()) {
            refuse("is declared twice", errors);
        }
        let mut allowed = Vec::new();
        if parameter.kind == "enum" {
            let enum_name = parameter.enum_name.as_deref().unwrap_or("");
            if bases.contains_key(&owner_key("enum", enum_name)) {
                require_depends(name, enum_name, artifact_app, apps, errors, kind, "enum");
                allowed = choices(enum_name);
            } else {
                refuse("needs a known enumName", errors);
                continue;
            }
        }
        if parameter.kind == "reference" {
            match parameter.table.as_deref() {
                Some(table) => {
                    known_table(table, errors);
                }
                None => refuse("needs a table", errors),
            }
        }
        if let Some(default) = &parameter.default {
            let value_kind = if parameter.kind == "text" {
                "string"
            } else {
                &parameter.kind
            };
            if let Err(reason) = params::check_typed(value_kind, &allowed, default) {
                refuse(
                    &format!("has a default that does not fit: it {reason}"),
                    errors,
                );
            }
        }
    }
    if let Some(table) = definition.record_table.as_deref() {
        known_table(table, errors);
    }
    let Some(query) = &definition.query else {
        return;
    };
    if !known_table(&query.table, errors) {
        return;
    }
    let Some(table) = tables
        .get(query.table.as_str())
        .and_then(|table| parse::<TableMeta>(table))
    else {
        return;
    };
    for filter in query.filters.iter().flatten() {
        if filter.locked == Some(true) && filter.value.is_none() {
            errors.push(err(
                kind,
                name,
                format!("{name}: locked filter '{}' needs a value", filter.field),
            ));
        }
        // Without a value only the field and the operator are checked.
        let checked = match &filter.value {
            Some(value) => {
                params::check_filter(&choices, &table, &filter.field, &filter.op, Some(value))
                    .map(drop)
            }
            None => params::check_filter_field(&table, &filter.field, &filter.op).map(drop),
        };
        if let Err(error) = checked {
            errors.push(err(kind, name, format!("{name}: query: {}", error.message)));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn validate_form_action(
    action: &Value,
    form: &str,
    record_table: &Value,
    line_table: Option<&Value>,
    context: &str,
    functions: &HashSet<&str>,
    reports: &HashSet<&str>,
    tables: &HashMap<&str, &Value>,
    artifact_app: &OwnerMap,
    apps: &HashMap<String, AppManifest>,
    errors: &mut Vec<RegistryError>,
    kind: &str,
) {
    let action_type = action
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("function");
    let target = action
        .get("target")
        .and_then(Value::as_str)
        .or_else(|| action.get("action").and_then(Value::as_str))
        .unwrap_or("");
    let label = action.get("label").and_then(Value::as_str).unwrap_or("");
    if target.is_empty() {
        errors.push(err(
            kind,
            form,
            format!("{context}: action '{label}' requires a target"),
        ));
        return;
    }
    if let Some(display) = action.get("resultDisplay")
        && !matches!(display.as_str(), Some("hidden" | "expandable" | "expanded"))
    {
        errors.push(err(
            kind,
            form,
            format!(
                "{context}: action '{label}' resultDisplay must be 'hidden', 'expandable' or 'expanded'"
            ),
        ));
    }
    let form_app = owner_app(artifact_app, "form", form);
    let check_dep = |target_kind: &str, target_name: &str, errors: &mut Vec<RegistryError>| {
        let target_app = owner_app(artifact_app, target_kind, target_name);
        if !form_app.is_empty()
            && !target_app.is_empty()
            && form_app != target_app
            && !app_depends(apps, form_app, target_app)
        {
            errors.push(err(
                kind,
                form,
                format!("{context}: app '{form_app}' must depend on '{target_app}' to use '{target_name}'"),
            ));
        }
    };
    match action_type {
        "report" => {
            if !reports.contains(target) {
                errors.push(err(
                    kind,
                    form,
                    format!("{context}: action '{label}' uses unknown report '{target}'"),
                ));
            } else {
                check_dep("report", target, errors);
            }
        }
        "picker" => {
            let Some(picker) = action.get("picker") else {
                errors.push(err(
                    kind,
                    form,
                    format!("{context}: picker action '{label}' requires picker settings"),
                ));
                return;
            };
            let table_name = picker.get("table").and_then(Value::as_str).unwrap_or("");
            let Some(source) = tables.get(table_name) else {
                errors.push(err(
                    kind,
                    form,
                    format!("{context}: picker action '{label}' uses unknown table '{table_name}'"),
                ));
                return;
            };
            check_dep("table", table_name, errors);
            let known = |field: &str| {
                field == "id" || table_fields(source).iter().any(|item| item == field)
            };
            for field in picker
                .get("columns")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .chain(
                    picker
                        .get("searchFields")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten(),
                )
                .filter_map(Value::as_str)
            {
                if !known(field) {
                    errors.push(err(
                        kind,
                        form,
                        format!(
                            "{context}: picker action '{label}' uses unknown source field '{field}'"
                        ),
                    ));
                }
            }
            let _ = (record_table, line_table);
        }
        _ => {
            if !functions.contains(target) {
                errors.push(err(
                    kind,
                    form,
                    format!("{context}: action '{label}' uses unknown function '{target}'"),
                ));
            } else {
                check_dep("function", target, errors);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn validate_menu_items(
    items: &[Value],
    menu: &str,
    forms: &HashSet<&str>,
    reports: &HashSet<&str>,
    functions: &HashSet<&str>,
    artifact_app: &OwnerMap,
    apps: &HashMap<String, AppManifest>,
    errors: &mut Vec<RegistryError>,
    kind: &str,
) {
    for item in items {
        if let Some(icon) = item.get("icon").and_then(Value::as_str)
            && !is_icon_name(icon)
        {
            errors.push(err(
                kind,
                menu,
                format!("Menu '{menu}': unknown icon '{icon}'"),
            ));
        }
        if let Some(form) = item.get("form").and_then(Value::as_str) {
            if !forms.contains(form) {
                errors.push(err(
                    kind,
                    menu,
                    format!("Menu '{menu}': unknown form '{form}'"),
                ));
            } else {
                require_depends(menu, form, artifact_app, apps, errors, kind, "form");
            }
        }
        if let Some(target) = item.get("target") {
            match target.get("type").and_then(Value::as_str) {
                Some("form") => {
                    let name = target.get("name").and_then(Value::as_str).unwrap_or("");
                    if !forms.contains(name) {
                        errors.push(err(
                            kind,
                            menu,
                            format!("Menu '{menu}': unknown target form '{name}'"),
                        ));
                    } else {
                        require_depends(menu, name, artifact_app, apps, errors, kind, "form");
                    }
                }
                Some("report") => {
                    let name = target.get("name").and_then(Value::as_str).unwrap_or("");
                    if !reports.contains(name) {
                        errors.push(err(
                            kind,
                            menu,
                            format!("Menu '{menu}': unknown target report '{name}'"),
                        ));
                    } else {
                        require_depends(menu, name, artifact_app, apps, errors, kind, "report");
                    }
                }
                Some("function") => {
                    let name = target.get("name").and_then(Value::as_str).unwrap_or("");
                    if !functions.contains(name) {
                        errors.push(err(
                            kind,
                            menu,
                            format!("Menu '{menu}': unknown target function '{name}'"),
                        ));
                    } else {
                        require_depends(menu, name, artifact_app, apps, errors, kind, "function");
                    }
                }
                _ => {}
            }
        }
        if let Some(nested) = item.get("items").and_then(Value::as_array) {
            validate_menu_items(
                nested,
                menu,
                forms,
                reports,
                functions,
                artifact_app,
                apps,
                errors,
                kind,
            );
        }
    }
}

fn validate_report_bands(
    bands: &[Value],
    fields: &HashSet<String>,
    table: &Value,
    report: &str,
    errors: &mut Vec<RegistryError>,
    kind: &str,
) {
    for band in bands {
        for column in band
            .get("tablix")
            .and_then(|tablix| tablix.get("columns"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let field = column.get("field").and_then(Value::as_str).unwrap_or("");
            if !fields.contains(field) {
                errors.push(err(
                    kind,
                    report,
                    format!("Report '{report}': unknown tablix field '{field}'"),
                ));
            }
            if field_encrypted(table, field) {
                errors.push(err(kind, report, format!("Report '{report}': encrypted field '{field}' cannot be rendered in a report")));
            }
        }
        for element in band
            .get("elements")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if element.get("type").and_then(Value::as_str) == Some("field") {
                let field = element.get("field").and_then(Value::as_str).unwrap_or("");
                if !fields.contains(field) {
                    errors.push(err(
                        kind,
                        report,
                        format!("Report '{report}': unknown field '{field}'"),
                    ));
                }
                if field_encrypted(table, field) {
                    errors.push(err(kind, report, format!("Report '{report}': encrypted field '{field}' cannot be rendered in a report")));
                }
            }
        }
    }
}

fn comparable_type(field_type: &str) -> &str {
    if field_type == "reference" || field_type == "enum" {
        "int"
    } else {
        field_type
    }
}

fn system_field_type(name: &str) -> Option<&'static str> {
    match name {
        "id" => Some("int"),
        "createdAt" | "modifiedAt" | "sys_createdAt" | "sys_modifiedAt" => Some("datetime"),
        "createdBy" | "modifiedBy" | "sys_createdBy" | "sys_modifiedBy" => Some("string"),
        _ => None,
    }
}

fn field_type_of(table: &Value, name: &str) -> Option<String> {
    if name == "id" {
        return Some("int".into());
    }
    table
        .get("fields")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|field| field.get("name").and_then(Value::as_str) == Some(name))
        .and_then(|field| {
            field
                .get("type")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .or_else(|| system_field_type(name).map(str::to_string))
}

fn literal_type(value: &Value) -> Option<&'static str> {
    match value {
        Value::Null => None,
        Value::Bool(_) => Some("boolean"),
        Value::Number(number) if number.is_i64() || number.is_u64() => Some("int"),
        Value::Number(_) => Some("real"),
        Value::String(_) => Some("string"),
        _ => Some("object"),
    }
}

fn types_compatible(literal: &str, field_type: &str) -> bool {
    literal == field_type
        || (literal == "int" && field_type == "real")
        || ((field_type == "date" || field_type == "datetime") && literal == "string")
}

#[allow(clippy::too_many_arguments)]
fn validate_form_chart_bindings(
    form: &str,
    chart: &Value,
    embedded: &Value,
    table: &Value,
    field_names: &HashSet<String>,
    views: &HashMap<&str, &Value>,
    errors: &mut Vec<RegistryError>,
    kind: &str,
) {
    let chart_name = chart.get("name").and_then(Value::as_str).unwrap_or("");
    let view_name = chart.get("view").and_then(Value::as_str).unwrap_or("");
    let Some(view) = views.get(view_name) else {
        return;
    };
    let parameters: HashMap<&str, &Value> = view
        .get("parameters")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|parameter| {
            parameter
                .get("name")
                .and_then(Value::as_str)
                .map(|name| (name, parameter))
        })
        .collect();
    let mut bound = HashSet::new();
    for binding in embedded
        .get("parameterBindings")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let parameter_name = binding
            .get("parameter")
            .and_then(Value::as_str)
            .unwrap_or("");
        let Some(parameter) = parameters.get(parameter_name) else {
            errors.push(err(
                kind,
                form,
                format!(
                    "Form '{form}' chart '{chart_name}': unknown View parameter '{parameter_name}'"
                ),
            ));
            continue;
        };
        if !bound.insert(parameter_name.to_string()) {
            errors.push(err(
                kind,
                form,
                format!("Form '{form}' chart '{chart_name}': duplicate binding '{parameter_name}'"),
            ));
            continue;
        }
        let parameter_type = parameter.get("type").and_then(Value::as_str).unwrap_or("");
        if binding.get("source").and_then(Value::as_str) == Some("record") {
            let field = binding.get("field").and_then(Value::as_str).unwrap_or("");
            if field.is_empty() || !field_names.contains(field) {
                errors.push(err(
                    kind,
                    form,
                    format!("Form '{form}' chart '{chart_name}': unknown record field '{field}'"),
                ));
                continue;
            }
            let record_type = field_type_of(table, field).unwrap_or_default();
            let normalized = comparable_type(&record_type);
            let compatible =
                normalized == parameter_type || (normalized == "int" && parameter_type == "real");
            if !compatible {
                errors.push(err(
                    kind,
                    form,
                    format!(
                        "Form '{form}' chart '{chart_name}': field '{field}' is incompatible with parameter '{parameter_name}' ({parameter_type})"
                    ),
                ));
            }
        } else if binding.get("value").is_none() {
            errors.push(err(
                kind,
                form,
                format!(
                    "Form '{form}' chart '{chart_name}': literal binding '{parameter_name}' requires a value"
                ),
            ));
        } else if !binding.get("value").is_some_and(Value::is_null) {
            let value = binding.get("value").unwrap();
            let literal = literal_type(value).unwrap_or("object");
            if !types_compatible(literal, parameter_type) {
                errors.push(err(
                    kind,
                    form,
                    format!(
                        "Form '{form}' chart '{chart_name}': literal binding '{parameter_name}' is incompatible with parameter type '{parameter_type}'"
                    ),
                ));
            }
        }
    }
    for (parameter_name, parameter) in parameters {
        if parameter.get("required") == Some(&Value::Bool(true)) && !bound.contains(parameter_name)
        {
            errors.push(err(
                kind,
                form,
                format!(
                    "Form '{form}' chart '{chart_name}': required View parameter '{parameter_name}' must be bound"
                ),
            ));
        }
    }
}

fn validate_view(
    view: &Value,
    name: &str,
    kind: &str,
    tables: &HashMap<&str, &Value>,
    artifact_app: &OwnerMap,
    apps: &HashMap<String, AppManifest>,
    errors: &mut Vec<RegistryError>,
) {
    let source = view
        .get("source")
        .and_then(|source| source.get("table"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let source_alias = view
        .get("source")
        .and_then(|source| source.get("alias"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let Some(source_table) = tables.get(source).copied() else {
        errors.push(err(
            kind,
            name,
            format!("View '{name}': unknown source table '{source}'"),
        ));
        return;
    };
    let mut aliases: HashMap<String, &Value> = HashMap::new();
    aliases.insert(source_alias.to_string(), source_table);
    check_view_table_access(view, name, kind, source, artifact_app, apps, errors);

    for join in view
        .get("joins")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let alias = join.get("alias").and_then(Value::as_str).unwrap_or("");
        if aliases.contains_key(alias) {
            errors.push(err(
                kind,
                name,
                format!("View '{name}': duplicate alias '{alias}'"),
            ));
        }
        let table_name = join.get("table").and_then(Value::as_str).unwrap_or("");
        let Some(table) = tables.get(table_name).copied() else {
            errors.push(err(
                kind,
                name,
                format!("View '{name}': unknown join table '{table_name}'"),
            ));
            continue;
        };
        aliases.insert(alias.to_string(), table);
        check_view_table_access(view, name, kind, table_name, artifact_app, apps, errors);
        for condition in join
            .get("on")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let left = condition.get("left").and_then(Value::as_str).unwrap_or("");
            let right = condition.get("right").and_then(Value::as_str).unwrap_or("");
            let left_type = view_field(name, left, &aliases, errors, kind);
            let right_type = view_field(name, right, &aliases, errors, kind);
            if let (Some(left_type), Some(right_type)) = (left_type, right_type) {
                let numeric = ["int", "real", "reference", "enum", "boolean"];
                if left_type != right_type
                    && !(numeric.contains(&left_type.as_str())
                        && numeric.contains(&right_type.as_str()))
                {
                    errors.push(err(
                        kind,
                        name,
                        format!(
                            "View '{name}': join fields '{left}' and '{right}' have incompatible types"
                        ),
                    ));
                }
            }
        }
    }

    let mut parameters = HashMap::new();
    for parameter in view
        .get("parameters")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let parameter_name = parameter.get("name").and_then(Value::as_str).unwrap_or("");
        if parameters
            .insert(parameter_name.to_string(), parameter)
            .is_some()
        {
            errors.push(err(
                kind,
                name,
                format!("View '{name}': duplicate parameter '{parameter_name}'"),
            ));
        }
    }

    for filter in view
        .get("filters")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let reference = filter.get("ref").and_then(Value::as_str).unwrap_or("");
        let Some(field_type) = view_field(name, reference, &aliases, errors, kind) else {
            continue;
        };
        let field_cmp = comparable_type(&field_type);
        let parameter_ref = filter
            .get("value")
            .and_then(|value| value.get("parameter"))
            .and_then(Value::as_str);
        if let Some(parameter_ref) = parameter_ref {
            let Some(parameter) = parameters.get(parameter_ref) else {
                errors.push(err(
                    kind,
                    name,
                    format!("View '{name}': unknown parameter '{parameter_ref}'"),
                ));
                continue;
            };
            let parameter_type = parameter.get("type").and_then(Value::as_str).unwrap_or("");
            if comparable_type(parameter_type) != field_cmp
                && !(parameter_type == "int" && field_cmp == "real")
            {
                errors.push(err(
                    kind,
                    name,
                    format!(
                        "View '{name}': parameter '{parameter_ref}' type '{parameter_type}' is incompatible with '{reference}' ({field_type})"
                    ),
                ));
            }
        } else {
            let literals: Vec<&Value> = match filter.get("value") {
                Some(Value::Array(items)) => items.iter().collect(),
                Some(value) => vec![value],
                None => Vec::new(),
            };
            for literal in literals {
                if literal.is_null() {
                    continue;
                }
                let Some(literal_kind) = literal_type(literal) else {
                    continue;
                };
                if !types_compatible(literal_kind, field_cmp) {
                    errors.push(err(
                        kind,
                        name,
                        format!(
                            "View '{name}': filter value type '{literal_kind}' is incompatible with '{reference}' ({field_type})"
                        ),
                    ));
                }
            }
        }
        if filter.get("operator").and_then(Value::as_str) == Some("contains")
            && field_cmp != "string"
        {
            errors.push(err(
                kind,
                name,
                format!("View '{name}': 'contains' requires a string field"),
            ));
        }
        if filter.get("operator").and_then(Value::as_str) == Some("in") {
            let value = filter.get("value");
            let ok = value.is_some_and(Value::is_array)
                || value.is_some_and(|item| item.get("parameter").is_some());
            if !ok {
                errors.push(err(
                    kind,
                    name,
                    format!("View '{name}': 'in' filter requires an array or parameter"),
                ));
            }
        }
    }

    let grouping: HashSet<&str> = view
        .get("groupBy")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    for reference in &grouping {
        let _ = view_field(name, reference, &aliases, errors, kind);
    }
    let has_aggregate = view
        .get("columns")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .any(|column| {
            column
                .get("expression")
                .and_then(|expression| expression.get("type"))
                .and_then(Value::as_str)
                == Some("aggregate")
        });
    let mut output_names = HashSet::new();
    for column in view
        .get("columns")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let column_name = column.get("name").and_then(Value::as_str).unwrap_or("");
        if !output_names.insert(column_name.to_string()) {
            errors.push(err(
                kind,
                name,
                format!("View '{name}': duplicate output column '{column_name}'"),
            ));
        }
        let expression = column.get("expression").unwrap_or(&Value::Null);
        if expression.get("type").and_then(Value::as_str) == Some("field") {
            let reference = expression.get("ref").and_then(Value::as_str).unwrap_or("");
            let _ = view_field(name, reference, &aliases, errors, kind);
            if has_aggregate && !grouping.contains(reference) {
                errors.push(err(
                    kind,
                    name,
                    format!("View '{name}': non-aggregate field '{reference}' must be in groupBy"),
                ));
            }
        } else {
            let func = expression.get("fn").and_then(Value::as_str).unwrap_or("");
            let reference = expression.get("ref").and_then(Value::as_str);
            if func != "count" && reference.is_none() {
                errors.push(err(
                    kind,
                    name,
                    format!("View '{name}': aggregate '{func}' requires a field"),
                ));
            }
            if let Some(reference) = reference
                && let Some(field_type) = view_field(name, reference, &aliases, errors, kind)
                && matches!(func, "sum" | "avg")
                && field_type != "int"
                && field_type != "real"
            {
                errors.push(err(
                    kind,
                    name,
                    format!("View '{name}': aggregate '{func}' requires a numeric field"),
                ));
            }
        }
    }
    for order in view
        .get("orderBy")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let column = order.get("column").and_then(Value::as_str).unwrap_or("");
        if !output_names.contains(column) {
            errors.push(err(
                kind,
                name,
                format!("View '{name}': unknown sort column '{column}'"),
            ));
        }
    }
}

fn check_view_table_access(
    view: &Value,
    name: &str,
    kind: &str,
    table_name: &str,
    artifact_app: &OwnerMap,
    apps: &HashMap<String, AppManifest>,
    errors: &mut Vec<RegistryError>,
) {
    if table_name.starts_with("FW_") || owner_app(artifact_app, "table", table_name) == "system" {
        errors.push(err(
            kind,
            name,
            format!("View '{name}': protected table '{table_name}' cannot be queried"),
        ));
    }
    let view_app = owner_app(artifact_app, kind, name);
    let table_app = owner_app(artifact_app, "table", table_name);
    if !table_app.is_empty() && table_app != view_app && !app_depends(apps, view_app, table_app) {
        errors.push(err(
            kind,
            name,
            format!(
                "View '{name}': app '{view_app}' must depend on '{table_app}' to query '{table_name}'"
            ),
        ));
    }
    let _ = view;
}

fn view_field(
    view: &str,
    reference: &str,
    aliases: &HashMap<String, &Value>,
    errors: &mut Vec<RegistryError>,
    kind: &str,
) -> Option<String> {
    let parts: Vec<&str> = reference.split('.').collect();
    if parts.len() != 2 || parts[0].is_empty() || parts[1].is_empty() {
        errors.push(err(
            kind,
            view,
            format!("View '{view}': invalid field reference '{reference}'"),
        ));
        return None;
    }
    let Some(table) = aliases.get(parts[0]) else {
        errors.push(err(
            kind,
            view,
            format!("View '{view}': unknown alias '{}'", parts[0]),
        ));
        return None;
    };
    if parts[1] == "id" {
        return Some("int".into());
    }
    if field_encrypted(table, parts[1]) {
        errors.push(err(
            kind,
            view,
            format!("View '{view}': encrypted field '{reference}' cannot be used in a View"),
        ));
        return None;
    }
    match field_type_of(table, parts[1]) {
        Some(field_type) => Some(field_type),
        None => {
            errors.push(err(
                kind,
                view,
                format!("View '{view}': unknown field '{reference}'"),
            ));
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_major_minor_patch_with_an_optional_prerelease() {
        let long = format!("1.0.0-{}", "a".repeat(58));
        for text in [
            "0.0.0",
            "1.4.0",
            "10.20.30",
            "2.0.0-rc.1",
            "1.0.0-alpha",
            "1.0.0-0.3.x-y",
            "1.0.0-01a",
            "99999999999999999999.0.0",
            long.as_str(),
        ] {
            assert!(is_version(text), "{text}");
        }
        let too_long = format!("{long}a");
        for text in [
            "",
            "1",
            "1.0",
            "1.0.0.0",
            "v1.0.0",
            "01.0.0",
            "1.0.00",
            "1.0.0-",
            "1.0.0-rc..1",
            "1.0.0-01",
            "1.0.0+build",
            "1.0.0 ",
            "1.a.0",
            "-1.0.0",
            "\u{e51}.0.0",
            too_long.as_str(),
        ] {
            assert!(!is_version(text), "{text}");
        }
    }

    #[test]
    fn versions_follow_semver_order() {
        let ordered = [
            "0.9.0",
            "1.0.0-alpha",
            "1.0.0-alpha.1",
            "1.0.0-alpha.beta",
            "1.0.0-beta",
            "1.0.0-beta.2",
            "1.0.0-beta.11",
            "1.0.0-rc.1",
            "1.0.0",
            "1.2.0",
            "1.10.0",
            "2.0.0",
            "99999999999999999999.0.0",
        ];
        for (i, a) in ordered.iter().enumerate() {
            for (j, b) in ordered.iter().enumerate() {
                assert_eq!(version_order(a, b), Some(i.cmp(&j)), "{a} {b}");
            }
        }
        assert_eq!(version_order("1.0", "1.0.0"), None);
    }
}
