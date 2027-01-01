//! Immutable metadata registry snapshots.
//!
//! A snapshot is built from stored artifacts and swapped only after a successful
//! commit. Every request reads one snapshot. Lookup identity is kind + name +
//! app + model; a higher layer replaces a lower layer of the same name.
use super::types::*;
use rusqlite::Transaction;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;

/// Hook invoked inside the apply transaction so P4 can sync physical tables
/// with the same commit that writes metadata, revision and audit.
/// Why an apply hook stopped the change. A conflict needs the caller to change
/// something (answered 409 with the message); anything else is internal (500).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookRefusal {
    pub conflict: bool,
    pub message: String,
}

impl HookRefusal {
    pub fn conflict(message: impl Into<String>) -> Self {
        Self {
            conflict: true,
            message: message.into(),
        }
    }
}

impl From<String> for HookRefusal {
    fn from(message: String) -> Self {
        Self {
            conflict: false,
            message,
        }
    }
}

pub trait ApplyHook: Send + Sync {
    fn apply(
        &self,
        tx: &Transaction<'_>,
        before: &Registry,
        after: &Registry,
    ) -> Result<(), HookRefusal>;
}

/// Immutable registry snapshot. Clone is cheap (`Arc` internals).
#[derive(Debug, Clone, Default)]
pub struct Registry {
    inner: Arc<RegistryInner>,
}

#[derive(Debug, Default)]
pub(crate) struct RegistryInner {
    revision: String,
    apps: HashMap<String, AppManifest>,
    tables: HashMap<String, TableMeta>,
    enums: HashMap<String, EnumMeta>,
    forms: HashMap<String, FormMeta>,
    menus: HashMap<String, MenuMeta>,
    privileges: HashMap<String, PrivilegeMeta>,
    duties: HashMap<String, DutyMeta>,
    roles: HashMap<String, RoleMeta>,
    views: HashMap<String, ViewMeta>,
    charts: HashMap<String, ChartMeta>,
    reports: HashMap<String, ReportMeta>,
    data_entities: HashMap<String, DataEntityMeta>,
    scripts: HashMap<String, ScriptMeta>,
    functions: HashMap<String, FunctionMeta>,
    translations: HashMap<String, TranslationMeta>,
    artifact_app: HashMap<(String, String), String>,
    sources: Vec<Value>,
    warnings: Vec<RegistryWarning>,
    /// What script workers of this revision share; dropped with the registry.
    scripts_cache: Arc<crate::js::worker::ScriptCache>,
}

impl Registry {
    /// Empty snapshot used before any metadata is stored.
    pub fn empty() -> Self {
        Self::default()
    }

    pub fn revision(&self) -> &str {
        &self.inner.revision
    }

    pub fn warnings(&self) -> &[RegistryWarning] {
        &self.inner.warnings
    }

    /// Stored (unmerged) artifacts that produced this snapshot.
    pub fn sources(&self) -> &[Value] {
        &self.inner.sources
    }

    /// A rebuild of the same artifacts keeps what was loaded for them. Other
    /// artifacts that give the worker the same program keep what its scripts
    /// listen to.
    pub(crate) fn keep_scripts_of(&mut self, earlier: &Registry) {
        if self.revision() == earlier.revision() {
            if let Some(inner) = Arc::get_mut(&mut self.inner) {
                inner.scripts_cache = earlier.inner.scripts_cache.clone();
            }
        } else if let Some(listens) = earlier.script_cache().listens()
            && self.program_inputs() == earlier.program_inputs()
        {
            self.script_cache().keep_listens(listens.clone());
        }
    }

    /// What goes into a worker's program: the code, the apps that order it and
    /// the tables.
    fn program_inputs(&self) -> (Vec<&Value>, Vec<Value>) {
        let code = self.sources().iter().filter(|artifact| {
            matches!(
                artifact.get("kind").and_then(Value::as_str),
                Some("app" | "script" | "scriptExtension" | "function" | "functionExtension")
            )
        });
        let tables = self.all_tables().into_iter().map(serde_json::to_value);
        (code.collect(), tables.filter_map(Result::ok).collect())
    }

    pub(crate) fn script_cache(&self) -> &Arc<crate::js::worker::ScriptCache> {
        &self.inner.scripts_cache
    }

    /// Stored artifacts matching kind/name, optionally narrowed by app/model.
    pub fn lookup_matches(
        &self,
        kind: &str,
        name: &str,
        app: Option<&str>,
        model: Option<&str>,
    ) -> Vec<&Value> {
        self.inner
            .sources
            .iter()
            .filter(|artifact| {
                ArtifactId::of(artifact).is_some_and(|id| id.matches_filter(kind, name, app, model))
            })
            .collect()
    }

    /// Lookup a stored artifact by identity. `app` and `model` narrow the match.
    /// When more than one stored artifact matches and the caller did not name
    /// app/model, this returns `None` rather than picking one silently.
    pub fn lookup(
        &self,
        kind: &str,
        name: &str,
        app: Option<&str>,
        model: Option<&str>,
    ) -> Option<&Value> {
        self.resolve_lookup(kind, name, app, model)
            .unwrap_or_default()
    }

    /// Resolve a lookup. Ambiguous kind/name matches without app/model are errors.
    pub fn resolve_lookup(
        &self,
        kind: &str,
        name: &str,
        app: Option<&str>,
        model: Option<&str>,
    ) -> Result<Option<&Value>, String> {
        let matches = self.lookup_matches(kind, name, app, model);
        match matches.len() {
            0 => Ok(None),
            1 => Ok(Some(matches[0])),
            _ if app.is_some() && (kind == "app" || model.is_some()) => Ok(Some(matches[0])),
            _ => Err(format!(
                "Lookup of {kind} '{name}' is ambiguous; name the app and model"
            )),
        }
    }

    pub fn loaded_apps(&self) -> Vec<AppManifest> {
        let mut apps: Vec<_> = self.inner.apps.values().cloned().collect();
        apps.sort_by(|a, b| a.name.cmp(&b.name));
        apps
    }

    pub fn app(&self, name: &str) -> Option<&AppManifest> {
        self.inner.apps.get(name)
    }

    pub fn table(&self, name: &str) -> Option<&TableMeta> {
        self.inner.tables.get(name)
    }
    pub fn enum_def(&self, name: &str) -> Option<&EnumMeta> {
        self.inner.enums.get(name)
    }
    pub fn form(&self, name: &str) -> Option<&FormMeta> {
        self.inner.forms.get(name)
    }
    pub fn menu(&self, name: &str) -> Option<&MenuMeta> {
        self.inner.menus.get(name)
    }
    pub fn privilege(&self, name: &str) -> Option<&PrivilegeMeta> {
        self.inner.privileges.get(name)
    }
    pub fn duty(&self, name: &str) -> Option<&DutyMeta> {
        self.inner.duties.get(name)
    }
    pub fn role(&self, name: &str) -> Option<&RoleMeta> {
        self.inner.roles.get(name)
    }
    pub fn view(&self, name: &str) -> Option<&ViewMeta> {
        self.inner.views.get(name)
    }
    pub fn chart(&self, name: &str) -> Option<&ChartMeta> {
        self.inner.charts.get(name)
    }
    pub fn report(&self, name: &str) -> Option<&ReportMeta> {
        self.inner.reports.get(name)
    }
    pub fn data_entity(&self, name: &str) -> Option<&DataEntityMeta> {
        self.inner.data_entities.get(name)
    }
    pub fn script(&self, name: &str) -> Option<&ScriptMeta> {
        self.inner.scripts.get(name)
    }
    pub fn function(&self, name: &str) -> Option<&FunctionMeta> {
        self.inner.functions.get(name)
    }
    pub fn translation(&self, name: &str) -> Option<&TranslationMeta> {
        self.inner.translations.get(name)
    }

    pub fn all_tables(&self) -> Vec<&TableMeta> {
        sorted_values(&self.inner.tables)
    }
    pub fn all_enums(&self) -> Vec<&EnumMeta> {
        sorted_values(&self.inner.enums)
    }
    pub fn all_forms(&self) -> Vec<&FormMeta> {
        sorted_values(&self.inner.forms)
    }
    pub fn all_menus(&self) -> Vec<&MenuMeta> {
        sorted_values(&self.inner.menus)
    }
    pub fn all_privileges(&self) -> Vec<&PrivilegeMeta> {
        sorted_values(&self.inner.privileges)
    }
    pub fn all_duties(&self) -> Vec<&DutyMeta> {
        sorted_values(&self.inner.duties)
    }
    pub fn all_roles(&self) -> Vec<&RoleMeta> {
        sorted_values(&self.inner.roles)
    }
    pub fn all_views(&self) -> Vec<&ViewMeta> {
        sorted_values(&self.inner.views)
    }
    pub fn all_charts(&self) -> Vec<&ChartMeta> {
        sorted_values(&self.inner.charts)
    }
    pub fn all_reports(&self) -> Vec<&ReportMeta> {
        sorted_values(&self.inner.reports)
    }
    pub fn all_data_entities(&self) -> Vec<&DataEntityMeta> {
        sorted_values(&self.inner.data_entities)
    }
    pub fn all_scripts(&self) -> Vec<&ScriptMeta> {
        sorted_values(&self.inner.scripts)
    }
    pub fn all_functions(&self) -> Vec<&FunctionMeta> {
        sorted_values(&self.inner.functions)
    }
    pub fn all_translations(&self) -> Vec<&TranslationMeta> {
        sorted_values(&self.inner.translations)
    }

    pub fn security(&self) -> SecurityMeta {
        SecurityMeta {
            privileges: self.all_privileges().into_iter().cloned().collect(),
            duties: self.all_duties().into_iter().cloned().collect(),
            roles: self.all_roles().into_iter().cloned().collect(),
        }
    }

    pub fn app_for(&self, kind: &str, name: &str) -> Option<&str> {
        self.inner
            .artifact_app
            .get(&(kind.to_string(), name.to_string()))
            .map(String::as_str)
    }

    pub fn app_for_artifact(&self, name: &str) -> Option<&str> {
        self.inner
            .artifact_app
            .iter()
            .find(|((_, artifact_name), _)| artifact_name == name)
            .map(|(_, app)| app.as_str())
    }

    pub fn default_locale_of(&self, app: &str) -> String {
        self.inner
            .apps
            .get(app)
            .and_then(|manifest| manifest.default_locale.clone())
            .unwrap_or_else(|| DEFAULT_LOCALE.to_string())
    }

    pub fn app_depends_on(&self, app: &str, target: &str) -> bool {
        app == target || depends_on_transitively(&self.inner.apps, app, target, &mut Vec::new())
    }

    /// Unmerged layers for the designer: the base plus every extension of `name`.
    pub fn customization_layers(&self, kind: &str, name: &str) -> Vec<Value> {
        let extension_kind = format!("{kind}Extension");
        let target_field = extension_target_field(&extension_kind);
        let mut layers: Vec<Value> = self
            .inner
            .sources
            .iter()
            .filter(|artifact| {
                let artifact_kind = artifact.get("kind").and_then(Value::as_str).unwrap_or("");
                let artifact_name = artifact.get("name").and_then(Value::as_str).unwrap_or("");
                (artifact_kind == kind && artifact_name == name)
                    || (artifact_kind == extension_kind
                        && target_field.is_some_and(|field| {
                            artifact.get(field).and_then(Value::as_str) == Some(name)
                        }))
            })
            .cloned()
            .collect();
        layers.sort_by(|a, b| {
            let layer = |value: &Value| {
                Layer::parse(value.get("layer").and_then(Value::as_str).unwrap_or("SYS"))
                    .unwrap_or(Layer::SYS)
                    .index()
            };
            layer(a).cmp(&layer(b)).then_with(|| {
                a.get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .cmp(b.get("name").and_then(Value::as_str).unwrap_or(""))
            })
        });
        layers
    }

    pub(crate) fn from_inner(inner: RegistryInner) -> Self {
        Self {
            inner: Arc::new(inner),
        }
    }
}

fn sorted_values<T: Clone>(map: &HashMap<String, T>) -> Vec<&T> {
    let mut items: Vec<_> = map.iter().collect();
    items.sort_by(|a, b| a.0.cmp(b.0));
    items.into_iter().map(|(_, value)| value).collect()
}

fn depends_on_transitively(
    apps: &HashMap<String, AppManifest>,
    app: &str,
    target: &str,
    seen: &mut Vec<String>,
) -> bool {
    if seen.iter().any(|name| name == app) {
        return false;
    }
    seen.push(app.to_string());
    for dependency in apps
        .get(app)
        .and_then(|manifest| manifest.depends_on.as_ref())
        .into_iter()
        .flatten()
    {
        if dependency == target || depends_on_transitively(apps, dependency, target, seen) {
            return true;
        }
    }
    false
}

// Fields filled by the builder in this module's sibling.
pub(crate) struct RegistryParts {
    pub revision: String,
    pub apps: HashMap<String, AppManifest>,
    pub tables: HashMap<String, TableMeta>,
    pub enums: HashMap<String, EnumMeta>,
    pub forms: HashMap<String, FormMeta>,
    pub menus: HashMap<String, MenuMeta>,
    pub privileges: HashMap<String, PrivilegeMeta>,
    pub duties: HashMap<String, DutyMeta>,
    pub roles: HashMap<String, RoleMeta>,
    pub views: HashMap<String, ViewMeta>,
    pub charts: HashMap<String, ChartMeta>,
    pub reports: HashMap<String, ReportMeta>,
    pub data_entities: HashMap<String, DataEntityMeta>,
    pub scripts: HashMap<String, ScriptMeta>,
    pub functions: HashMap<String, FunctionMeta>,
    pub translations: HashMap<String, TranslationMeta>,
    pub artifact_app: HashMap<(String, String), String>,
    pub sources: Vec<Value>,
    pub warnings: Vec<RegistryWarning>,
}

impl From<RegistryParts> for RegistryInner {
    fn from(parts: RegistryParts) -> Self {
        Self {
            revision: parts.revision,
            apps: parts.apps,
            tables: parts.tables,
            enums: parts.enums,
            forms: parts.forms,
            menus: parts.menus,
            privileges: parts.privileges,
            duties: parts.duties,
            roles: parts.roles,
            views: parts.views,
            charts: parts.charts,
            reports: parts.reports,
            data_entities: parts.data_entities,
            scripts: parts.scripts,
            functions: parts.functions,
            translations: parts.translations,
            artifact_app: parts.artifact_app,
            sources: parts.sources,
            warnings: parts.warnings,
            scripts_cache: Default::default(),
        }
    }
}

#[cfg(test)]
mod kept_listens {
    use serde_json::{Value, json};

    fn registry(field: &str, value: i64) -> super::Registry {
        let artifacts: [Value; 4] = [
            json!({"kind":"app","name":"sales","models":[{"name":"Base","layer":"DEV"}]}),
            json!({"kind":"table","name":"SALES_Note","app":"sales","model":"Base","layer":"DEV",
                "fields":[{"name":field,"type":"string"}]}),
            json!({"kind":"script","name":"SALES_Rules","app":"sales","model":"Base","layer":"DEV",
                "code":"const ok = 1;"}),
            json!({"kind":"enum","name":"SALES_Kind","app":"sales","model":"Base","layer":"DEV",
                "values":[{"name":"First","value":value}]}),
        ];
        crate::meta::build_registry(&artifacts).unwrap()
    }

    #[test]
    fn a_change_of_what_the_worker_loads_forgets_what_scripts_listen_to() {
        let earlier = registry("text", 1);
        earlier.script_cache().keep_listens(Default::default());
        let mut enum_changed = registry("text", 2);
        enum_changed.keep_scripts_of(&earlier);
        assert!(enum_changed.script_cache().listens().is_some());
        let mut table_changed = registry("title", 1);
        table_changed.keep_scripts_of(&earlier);
        assert!(table_changed.script_cache().listens().is_none());
    }
}
