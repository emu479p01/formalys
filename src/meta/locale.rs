//! Locale tags, translation fallback and designer diagnostics.
//!
//! Formalys difference from Emu: Emu canonicalizes with `Intl.getCanonicalLocales`,
//! which applies ICU alias mapping (for example `iw` → `he`) and richer BCP-47
//! rewriting. Formalys checks a structural BCP-47-style tag and canonicalizes
//! case only (`th-th` → `th-TH`). Underscores and malformed tags are still
//! rejected. Fallback order is otherwise the same: exact locale, base language,
//! app default, app default base.
use super::registry::Registry;
use super::types::{DEFAULT_LOCALE, Layer, ReportMeta, TranslationMeta, is_system_field};
use serde::Serialize;
use serde_json::Value;

fn locale_tag_ok(value: &str) -> bool {
    let mut parts = value.split('-');
    let Some(language) = parts.next() else {
        return false;
    };
    if !(2..=3).contains(&language.len()) || !language.chars().all(|c| c.is_ascii_alphabetic()) {
        return false;
    }
    parts.all(|part| {
        (2..=8).contains(&part.len()) && part.chars().all(|c| c.is_ascii_alphanumeric())
    })
}

/// Canonicalize a BCP-47-style tag (`th-th` → `th-TH`).
pub fn normalize_locale(value: &str, field: &str) -> Result<String, String> {
    let candidate = value.trim();
    if candidate.is_empty() {
        return Err(format!("{field}: locale tag is required"));
    }
    if candidate.contains('_') || !locale_tag_ok(candidate) {
        return Err(format!(
            "{field}: '{value}' is not a valid BCP-47 locale tag"
        ));
    }
    let mut parts = candidate.split('-');
    let language = parts.next().unwrap().to_ascii_lowercase();
    let mut canonical = language;
    for part in parts {
        canonical.push('-');
        if part.len() == 4 && part.chars().all(|c| c.is_ascii_alphabetic()) {
            let mut chars = part.chars();
            canonical.push(chars.next().unwrap().to_ascii_uppercase());
            canonical.extend(chars.map(|c| c.to_ascii_lowercase()));
        } else if part.len() == 2 && part.chars().all(|c| c.is_ascii_alphabetic()) {
            canonical.push_str(&part.to_ascii_uppercase());
        } else {
            canonical.push_str(part);
        }
    }
    if !locale_tag_ok(&canonical) {
        return Err(format!(
            "{field}: '{value}' is not a valid BCP-47 locale tag"
        ));
    }
    Ok(canonical)
}

pub fn locale_base(locale: &str) -> String {
    locale
        .trim()
        .to_ascii_lowercase()
        .split('-')
        .next()
        .unwrap_or(locale)
        .to_string()
}

/// Exact user locale → base language → app default → app default base.
pub fn locale_chain(user_locale: &str, owner_default: &str) -> Vec<String> {
    let mut chain = Vec::new();
    let push = |locale: &str, chain: &mut Vec<String>| {
        let trimmed = locale.trim();
        if trimmed.is_empty() {
            return;
        }
        let canonical = normalize_locale(trimmed, "locale").unwrap_or_else(|_| trimmed.to_string());
        if !chain
            .iter()
            .any(|entry| entry.eq_ignore_ascii_case(&canonical))
        {
            chain.push(canonical);
        }
    };
    push(user_locale, &mut chain);
    push(&locale_base(user_locale), &mut chain);
    let owner = if owner_default.is_empty() {
        DEFAULT_LOCALE
    } else {
        owner_default
    };
    push(owner, &mut chain);
    push(&locale_base(owner), &mut chain);
    chain
}

pub fn is_framework_resource_key(key: &str) -> bool {
    key.starts_with("ui.")
}

/// Per-key translation resolution with layer precedence.
///
/// It borrows the translations, so building one costs little.
pub struct LocaleResolver<'a> {
    registry: &'a Registry,
    /// By layer, then name: the last match wins.
    candidates: Vec<&'a TranslationMeta>,
}

fn app_of(translation: &TranslationMeta) -> &str {
    translation.app.as_deref().unwrap_or("system")
}

impl<'a> LocaleResolver<'a> {
    pub fn new(registry: &'a Registry) -> Self {
        let mut candidates = registry.all_translations();
        candidates.sort_by_key(|translation| translation.layer.unwrap_or(Layer::SYS));
        Self {
            registry,
            candidates,
        }
    }

    /// True when no translation is installed.
    pub fn is_empty(&self) -> bool {
        self.candidates.is_empty()
    }

    fn may_override(&self, translation_app: &str, key: &str, owner_app: Option<&str>) -> bool {
        if is_framework_resource_key(key) {
            return translation_app == "system";
        }
        match owner_app {
            None => true,
            Some(owner) => {
                translation_app == owner || self.registry.app_depends_on(translation_app, owner)
            }
        }
    }

    fn lookup(&self, key: &str, locale: &str, owner_app: Option<&str>) -> Option<&'a str> {
        self.candidates
            .iter()
            .rev()
            .filter(|translation| translation.locale.eq_ignore_ascii_case(locale))
            .find_map(|translation| {
                let value = translation.resources.get(key)?;
                self.may_override(app_of(translation), key, owner_app)
                    .then_some(value)
            })
            .and_then(Value::as_str)
    }

    /// Resolve one resource key; `None` keeps the stored label.
    pub fn resolve(&self, key: &str, owner_app: Option<&str>, user_locale: &str) -> Option<String> {
        self.resolve_first(&[key], owner_app, user_locale)
    }

    /// Like `resolve` for keys in order of preference. The language counts
    /// first: every key is tried in one locale before the next locale.
    pub fn resolve_first(
        &self,
        keys: &[&str],
        owner_app: Option<&str>,
        user_locale: &str,
    ) -> Option<String> {
        if self.is_empty() {
            return None;
        }
        let owner_default = owner_app
            .map(|app| self.registry.default_locale_of(app))
            .unwrap_or_else(|| DEFAULT_LOCALE.to_string());
        for locale in locale_chain(user_locale, &owner_default) {
            for key in keys {
                if let Some(value) = self.lookup(key, &locale, owner_app) {
                    return Some(value.to_string());
                }
            }
        }
        None
    }

    /// The translation of a report parameter's label. A `from` or `to`
    /// parameter has its own key in front of the key of its field.
    pub fn report_parameter(
        &self,
        report: &str,
        owner_app: Option<&str>,
        parameter: &Value,
        user_locale: &str,
    ) -> Option<String> {
        let text = |name: &str| parameter.get(name).and_then(Value::as_str);
        let prefix = format!("report.{report}.parameter.{}", text("field")?);
        let plain = format!("{prefix}.label");
        match text("operator") {
            Some(operator @ ("from" | "to")) => self.resolve_first(
                &[&format!("{prefix}.{operator}.label"), &plain],
                owner_app,
                user_locale,
            ),
            _ => self.resolve(&plain, owner_app, user_locale),
        }
    }

    pub fn locales_for_app(&self, app_name: &str) -> Vec<String> {
        let mut locales = vec![self.registry.default_locale_of(app_name)];
        for candidate in &self.candidates {
            if (app_of(candidate) == app_name
                || self.registry.app_depends_on(app_of(candidate), app_name))
                && !locales.iter().any(|item| item == &candidate.locale)
            {
                locales.push(candidate.locale.clone());
            }
        }
        locales.sort();
        locales
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct TranslationDiagnostic {
    pub kind: String,
    pub locale: String,
    pub key: String,
    pub message: String,
}

fn menu_contains(items: &[Value], item_id: &str) -> bool {
    items.iter().any(|item| {
        item.get("id").and_then(Value::as_str) == Some(item_id)
            || item
                .get("items")
                .and_then(Value::as_array)
                .is_some_and(|nested| menu_contains(nested, item_id))
    })
}

fn has_named(items: &[Value], key: &str, name: &str) -> bool {
    items
        .iter()
        .any(|item| item.get(key).and_then(Value::as_str) == Some(name))
}

/// True when a tablix of these bands has a column for `field`.
fn has_column(bands: &[Value], field: &str) -> bool {
    bands.iter().any(|band| {
        band.pointer("/tablix/columns")
            .and_then(Value::as_array)
            .is_some_and(|columns| has_named(columns, "field", field))
    })
}

fn has_line_column(report: &ReportMeta, table: &str, field: &str) -> bool {
    report.line_sources.iter().flatten().any(|source| {
        source.get("table").and_then(Value::as_str) == Some(table)
            && source
                .get("bands")
                .and_then(Value::as_array)
                .is_some_and(|bands| has_column(bands, field))
    })
}

pub fn resource_target_exists(registry: &Registry, key: &str) -> bool {
    if is_framework_resource_key(key) {
        return true;
    }
    let parts: Vec<&str> = key.split('.').collect();
    match parts.first().copied() {
        Some("app") => registry
            .loaded_apps()
            .iter()
            .any(|app| app.name == parts.get(1).copied().unwrap_or("")),
        Some("model") => registry.loaded_apps().iter().any(|app| {
            app.name == parts.get(1).copied().unwrap_or("")
                && app.models.as_ref().is_some_and(|models| {
                    models
                        .iter()
                        .any(|model| model.name == parts.get(2).copied().unwrap_or(""))
                })
        }),
        Some("table") => {
            let name = parts.get(1).copied().unwrap_or("");
            let Some(table) = registry.table(name) else {
                return false;
            };
            if parts.get(2) == Some(&"field") {
                let field = parts.get(3).copied().unwrap_or("");
                table.fields.iter().any(|item| item.name == field) || is_system_field(field)
            } else {
                true
            }
        }
        Some("enum") => {
            let name = parts.get(1).copied().unwrap_or("");
            let Some(entry) = registry.enum_def(name) else {
                return false;
            };
            if parts.get(2) == Some(&"value") {
                entry
                    .values
                    .iter()
                    .any(|value| value.name == parts.get(3).copied().unwrap_or(""))
            } else {
                true
            }
        }
        Some("form") => {
            let name = parts.get(1).copied().unwrap_or("");
            let Some(form) = registry.form(name) else {
                return false;
            };
            match parts.get(2).copied() {
                Some("group") => form.groups.as_ref().is_some_and(|groups| {
                    groups.iter().any(|group| {
                        group.get("id").and_then(Value::as_str) == parts.get(3).copied()
                    })
                }),
                Some("action") => form.actions.as_ref().is_some_and(|actions| {
                    actions.iter().any(|action| {
                        action.get("id").and_then(Value::as_str) == parts.get(3).copied()
                    })
                }),
                Some("line") => form.lines.as_ref().is_some_and(|lines| {
                    lines.iter().any(|line| {
                        if line.get("id").and_then(Value::as_str) != parts.get(3).copied() {
                            return false;
                        }
                        parts.get(5).is_none_or(|leaf| {
                            line.get("actions")
                                .and_then(Value::as_array)
                                .is_some_and(|actions| {
                                    actions.iter().any(|action| {
                                        action.get("id").and_then(Value::as_str) == Some(*leaf)
                                    })
                                })
                        })
                    })
                }),
                _ => true,
            }
        }
        Some("menu") => {
            let name = parts.get(1).copied().unwrap_or("");
            let Some(menu) = registry.menu(name) else {
                return false;
            };
            if parts.get(2) == Some(&"item") {
                menu_contains(&menu.items, parts.get(3).copied().unwrap_or(""))
            } else {
                true
            }
        }
        Some("report") => {
            let name = parts.get(1).copied().unwrap_or("");
            let Some(report) = registry.report(name) else {
                return false;
            };
            match parts.get(2).copied() {
                Some("parameter") => report.parameters.as_ref().is_some_and(|parameters| {
                    parameters.iter().any(|parameter| {
                        let is = |name: &str, part: Option<&&str>| {
                            parameter.get(name).and_then(Value::as_str) == part.copied()
                        };
                        is("field", parts.get(3))
                            && match parts.get(4..) {
                                Some([_, "label"]) => is("operator", parts.get(4)),
                                _ => true,
                            }
                    })
                }),
                Some("column") => match parts.get(3..) {
                    Some([field, "label"]) => has_column(&report.bands, field),
                    _ => false,
                },
                Some("line") => match parts.get(3..) {
                    Some([table, "column", field, "label"]) => {
                        has_line_column(report, table, field)
                    }
                    _ => false,
                },
                Some("element") => {
                    let wanted = parts.get(3).copied().unwrap_or("");
                    let band_has = |bands: &[Value]| {
                        bands.iter().any(|band| {
                            band.get("elements")
                                .and_then(Value::as_array)
                                .into_iter()
                                .flatten()
                                .any(|element| {
                                    element.get("id").and_then(Value::as_str) == Some(wanted)
                                })
                        })
                    };
                    band_has(&report.bands)
                        || report.line_sources.as_ref().is_some_and(|sources| {
                            sources.iter().any(|source| {
                                source
                                    .get("bands")
                                    .and_then(Value::as_array)
                                    .is_some_and(|bands| band_has(bands))
                            })
                        })
                }
                _ => true,
            }
        }
        Some("function") => {
            let Some(function) = registry.function(parts.get(1).copied().unwrap_or("")) else {
                return false;
            };
            match parts.get(2).copied() {
                Some("parameter") => function
                    .parameters
                    .iter()
                    .flatten()
                    .any(|parameter| Some(parameter.name.as_str()) == parts.get(3).copied()),
                _ => true,
            }
        }
        Some("view") => {
            let Some(view) = registry.view(parts.get(1).copied().unwrap_or("")) else {
                return false;
            };
            match parts.get(2..) {
                Some(["column", name, "label"]) => has_named(&view.columns, "name", name),
                Some(["column", ..]) => false,
                _ => true,
            }
        }
        Some("chart") => {
            let Some(chart) = registry.chart(parts.get(1).copied().unwrap_or("")) else {
                return false;
            };
            match parts.get(2..) {
                Some(["measure", field, "label"]) => has_named(&chart.measures, "field", field),
                Some(["measure", ..]) => false,
                _ => true,
            }
        }
        Some("privilege") => registry
            .privilege(parts.get(1).copied().unwrap_or(""))
            .is_some(),
        Some("duty") => registry.duty(parts.get(1).copied().unwrap_or("")).is_some(),
        Some("role") => registry.role(parts.get(1).copied().unwrap_or("")).is_some(),
        Some("dataEntity") => registry
            .data_entity(parts.get(1).copied().unwrap_or(""))
            .is_some(),
        _ => false,
    }
}

pub fn translation_diagnostics(registry: &Registry) -> Vec<TranslationDiagnostic> {
    let mut diagnostics = Vec::new();
    let mut seen_keys: Vec<(String, String, Vec<String>)> = Vec::new();
    for translation in registry.all_translations() {
        for key in translation.resources.keys() {
            if let Some(entry) = seen_keys
                .iter_mut()
                .find(|item| item.0.eq_ignore_ascii_case(&translation.locale) && item.1 == *key)
            {
                if !entry.2.contains(&translation.name) {
                    entry.2.push(translation.name.clone());
                }
            } else {
                seen_keys.push((
                    translation.locale.clone(),
                    key.clone(),
                    vec![translation.name.clone()],
                ));
            }
        }
    }
    for (locale, key, artifacts) in seen_keys {
        if artifacts.len() > 1 {
            diagnostics.push(TranslationDiagnostic {
                kind: "duplicate".into(),
                locale: locale.clone(),
                key: key.clone(),
                message: format!(
                    "Key '{key}' ({locale}) is defined by {} translations: {} — the highest layer wins",
                    artifacts.len(),
                    artifacts.join(", ")
                ),
            });
        }
        if !resource_target_exists(registry, &key) {
            diagnostics.push(TranslationDiagnostic {
                kind: "missing-target".into(),
                locale,
                key: key.clone(),
                message: format!("Key '{key}' does not match a current metadata target"),
            });
        }
    }
    diagnostics
}
