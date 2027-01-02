//! The runtime metadata answer in the reader's language.
//!
//! This runs on the finished answer, after access filtering, so it only changes
//! labels the reader was already given. Stored metadata stays as it is.
use crate::meta::{LocaleResolver, Registry};
use serde_json::Value;

struct Translator<'a> {
    registry: &'a Registry,
    resolver: LocaleResolver<'a>,
    locale: &'a str,
}

fn str_of<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}

fn items<'a>(value: &'a mut Value, key: &str) -> impl Iterator<Item = &'a mut Value> {
    value
        .get_mut(key)
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
}

impl Translator<'_> {
    fn find(&self, key: &str, app: Option<&str>) -> Option<String> {
        self.resolver.resolve(key, app, self.locale)
    }

    fn label(&self, value: &mut Value, key: &str, app: Option<&str>) {
        if let Some(text) = self.find(key, app) {
            value["label"] = text.into();
        }
    }

    /// Labels of the entries of a list, each found by the id in `id`.
    fn entries(
        &self,
        value: &mut Value,
        list: &str,
        id: &str,
        app: Option<&str>,
        key: impl Fn(&str) -> String,
    ) {
        for entry in items(value, list) {
            let name = str_of(entry, id).to_string();
            if !name.is_empty() {
                self.label(entry, &key(&name), app);
            }
        }
    }

    /// The translated label of a table field.
    fn field(&self, table: &str, field: &str) -> Option<String> {
        let app = self.registry.table(table)?.app.as_deref();
        self.find(&format!("table.{table}.field.{field}.label"), app)
    }

    fn menu_items(&self, value: &mut Value, menu: &str, app: Option<&str>) {
        for item in items(value, "items") {
            let id = str_of(item, "id").to_string();
            if !id.is_empty() {
                self.label(item, &format!("menu.{menu}.item.{id}.label"), app);
            }
            self.menu_items(item, menu, app);
        }
    }

    fn app(&self, entry: &mut Value) {
        let name = str_of(entry, "name").to_string();
        let app = Some(name.as_str());
        self.label(entry, &format!("app.{name}.label"), app);
        for menu in items(entry, "menus") {
            let menu_name = str_of(menu, "name").to_string();
            self.label(menu, &format!("menu.{menu_name}.label"), app);
            self.menu_items(menu, &menu_name, app);
        }
    }

    fn form(&self, form: &mut Value, name: &str, app: Option<&str>) {
        let prefix = format!("form.{name}");
        self.entries(form, "groups", "id", app, |id| {
            format!("{prefix}.group.{id}.label")
        });
        self.entries(form, "actions", "id", app, |id| {
            format!("{prefix}.action.{id}.label")
        });
        self.entries(form, "lines", "id", app, |id| {
            format!("{prefix}.line.{id}.label")
        });
        for line in items(form, "lines") {
            let line_id = str_of(line, "id").to_string();
            self.entries(line, "actions", "id", app, |id| {
                format!("{prefix}.line.{line_id}.action.{id}.label")
            });
        }
    }

    /// Text elements and tablix columns of a report's bands. `line` is the
    /// table of a line source.
    fn bands(&self, owner: &mut Value, report: &str, app: Option<&str>, table: &str, line: bool) {
        for band in items(owner, "bands") {
            for element in items(band, "elements") {
                if str_of(element, "type") != "text" {
                    continue;
                }
                let key = format!("report.{report}.element.{}.text", str_of(element, "id"));
                if let Some(text) = self.find(&key, app) {
                    element["text"] = text.into();
                }
            }
            let columns = band
                .pointer_mut("/tablix/columns")
                .and_then(Value::as_array_mut);
            for column in columns.into_iter().flatten() {
                let field = str_of(column, "field").to_string();
                let key = match line {
                    true => format!("report.{report}.line.{table}.column.{field}.label"),
                    false => format!("report.{report}.column.{field}.label"),
                };
                let found = self.find(&key, app).or_else(|| {
                    column
                        .get("label")
                        .is_none()
                        .then(|| self.field(table, &field))
                        .flatten()
                });
                if let Some(text) = found {
                    column["label"] = text.into();
                }
            }
        }
    }

    fn report(&self, report: &mut Value, name: &str, app: Option<&str>) {
        for parameter in items(report, "parameters") {
            let found = self
                .resolver
                .report_parameter(name, app, parameter, self.locale);
            if let Some(text) = found {
                parameter["label"] = text.into();
            }
        }
        let table = str_of(report, "dataSource").to_string();
        self.bands(report, name, app, &table, false);
        for source in items(report, "lineSources") {
            let table = str_of(source, "table").to_string();
            self.bands(source, name, app, &table, true);
        }
    }

    fn view(&self, view: &mut Value, name: &str, app: Option<&str>) {
        // Alias to table, for columns that take the label of their field.
        let tables: Vec<(String, String)> = std::iter::once(&view["source"])
            .chain(view["joins"].as_array().into_iter().flatten())
            .map(|source| {
                (
                    str_of(source, "alias").to_string(),
                    str_of(source, "table").to_string(),
                )
            })
            .collect();
        for column in items(view, "columns") {
            let key = format!("view.{name}.column.{}.label", str_of(column, "name"));
            let found = self.find(&key, app).or_else(|| {
                let expression = column.get("expression")?;
                if column.get("label").is_some() || str_of(expression, "type") != "field" {
                    return None;
                }
                let (alias, field) = str_of(expression, "ref").split_once('.')?;
                let table = &tables.iter().find(|(name, _)| name == alias)?.1;
                self.field(table, field)
            });
            if let Some(text) = found {
                column["label"] = text.into();
            }
        }
    }

    fn artifacts(&self, body: &mut Value) {
        for entry in items(body, "apps") {
            self.app(entry);
        }
        for (list, kind) in [
            ("tables", "table"),
            ("enums", "enum"),
            ("forms", "form"),
            ("reports", "report"),
            ("views", "view"),
            ("charts", "chart"),
            ("privileges", "privilege"),
            ("duties", "duty"),
            ("roles", "role"),
        ] {
            for artifact in items(body, list) {
                let name = str_of(artifact, "name").to_string();
                let app = artifact["app"].as_str().map(str::to_string);
                let app = app.as_deref();
                self.label(artifact, &format!("{kind}.{name}.label"), app);
                match kind {
                    "table" => self.entries(artifact, "fields", "name", app, |field| {
                        format!("table.{name}.field.{field}.label")
                    }),
                    "enum" => self.entries(artifact, "values", "name", app, |value| {
                        format!("enum.{name}.value.{value}.label")
                    }),
                    "form" => self.form(artifact, &name, app),
                    "report" => self.report(artifact, &name, app),
                    "view" => self.view(artifact, &name, app),
                    "chart" => self.entries(artifact, "measures", "field", app, |field| {
                        format!("chart.{name}.measure.{field}.label")
                    }),
                    _ => {}
                }
            }
        }
    }
}

/// Replaces the labels of a runtime metadata answer with the translations for
/// `locale`. A label without a translation stays as stored.
pub fn translate_metadata(body: &mut Value, registry: &Registry, locale: &str) {
    let resolver = LocaleResolver::new(registry);
    if resolver.is_empty() {
        return;
    }
    Translator {
        registry,
        resolver,
        locale,
    }
    .artifacts(body);
}
