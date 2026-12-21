//! Runtime metadata filtered by Open and effective privileges.
use super::eval::{can_table, customize_apps, effective, has_any_customize, open_apps, roles_of};
use crate::data::DataOp;
use crate::meta::store_for;
use rusqlite::Connection;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::path::Path;

pub fn runtime_metadata(
    db: &Connection,
    state_dir: &Path,
    account_id: i64,
    owner: bool,
) -> Result<Value, String> {
    crate::data::ensure_installed(state_dir);
    let registry = store_for(state_dir)
        .rebuild(db)
        .map_err(|errors| errors[0].error.clone())?;
    if !owner && !crate::access::eval::account_enabled(db, account_id) {
        return Ok(json!({
            "apps": [],
            "tables": [],
            "enums": [],
            "forms": [],
            "reports": [],
            "views": [],
            "charts": [],
            "privileges": [],
            "duties": [],
            "roles": [],
            "capabilities": {
                "designer": false,
                "securityAdmin": false,
                "maintenance": false,
                "myAccount": false,
            },
            "customizeApps": [],
        }));
    }
    let roles = roles_of(db, account_id).unwrap_or_default();
    let eval = effective(&registry, &roles);
    let open = open_apps(db, account_id, owner);
    let customize = customize_apps(db, account_id, owner);
    let can_open_app = |app: &str| owner || open.contains(app);
    let can_read = |table: &str| {
        if table.starts_with("FW_") {
            return false;
        }
        let owning = registry.app_for_artifact(table).unwrap_or("");
        owner || (can_open_app(owning) && can_table(&eval, table, DataOp::Read))
    };
    let can_form = |name: &str| {
        let Some(form) = registry.form(name) else {
            return false;
        };
        if form.table.starts_with("FW_") {
            return false;
        }
        let listed = owner || eval.forms.contains(name);
        listed
            && can_read(&form.table)
            && form.lines.iter().flatten().all(|line| {
                line.get("table")
                    .and_then(Value::as_str)
                    .is_none_or(can_read)
            })
    };
    let can_report = |name: &str| {
        let Some(report) = registry.report(name) else {
            return false;
        };
        (owner || eval.reports.contains(name)) && can_read(report_source(report))
    };
    let can_function = |name: &str| owner || eval.functions.contains(name);
    let can_view = |name: &str| {
        let Some(view) = registry.view(name) else {
            return false;
        };
        if !(owner || eval.views.contains(name)) {
            return false;
        }
        let source = view
            .source
            .get("table")
            .and_then(Value::as_str)
            .unwrap_or("");
        can_read(source)
            && view.joins.iter().flatten().all(|join| {
                join.get("table")
                    .and_then(Value::as_str)
                    .is_none_or(can_read)
            })
    };

    let forms: Vec<Value> = registry
        .all_forms()
        .into_iter()
        .filter(|form| can_form(&form.name))
        .map(|form| serde_json::to_value(form).unwrap_or(Value::Null))
        .collect();
    let used_tables: HashSet<String> = registry
        .all_forms()
        .into_iter()
        .filter(|form| can_form(&form.name))
        .flat_map(|form| {
            let mut names = vec![form.table.clone()];
            for line in form.lines.iter().flatten() {
                if let Some(table) = line.get("table").and_then(Value::as_str) {
                    names.push(table.to_string());
                }
            }
            names
        })
        .collect();
    let tables: Vec<Value> = registry
        .all_tables()
        .into_iter()
        .filter(|table| !table.name.starts_with("FW_"))
        .filter(|table| can_read(&table.name) || used_tables.contains(&table.name))
        .map(|table| serde_json::to_value(table).unwrap_or(Value::Null))
        .collect();
    let visible_enums: HashSet<String> = tables
        .iter()
        .flat_map(|table| {
            table
                .get("fields")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter(|field| field.get("type").and_then(Value::as_str) == Some("enum"))
                .filter_map(|field| {
                    field
                        .get("enumName")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
        })
        .collect();

    let mut apps = Vec::new();
    for app in registry.loaded_apps() {
        if app.name == "system" || !can_open_app(&app.name) {
            continue;
        }
        let menus: Vec<Value> = registry
            .all_menus()
            .into_iter()
            .filter(|menu| registry.app_for_artifact(&menu.name) == Some(app.name.as_str()))
            .filter_map(|menu| {
                let items = filter_items(&menu.items, &can_form, &can_report, &can_function);
                if items.is_empty() && !owner {
                    None
                } else {
                    Some(json!({
                        "name": menu.name,
                        "label": menu.label,
                        "items": items,
                    }))
                }
            })
            .collect();
        if menus.is_empty() && !owner {
            continue;
        }
        apps.push(json!({
            "name": app.name,
            "label": app.label.clone().unwrap_or_else(|| app.name.clone()),
            "menus": menus,
        }));
    }

    Ok(json!({
        "apps": apps,
        "tables": tables,
        "enums": registry.all_enums().into_iter().filter(|item| visible_enums.contains(&item.name)).collect::<Vec<_>>(),
        "forms": forms,
        "reports": registry.all_reports().into_iter().filter(|report| can_report(&report.name)).collect::<Vec<_>>(),
        "views": registry.all_views().into_iter().filter(|view| can_view(&view.name)).collect::<Vec<_>>(),
        "charts": registry.all_charts().into_iter().filter(|chart| (owner || eval.views.contains(&chart.view)) && can_view(&chart.view)).collect::<Vec<_>>(),
        "privileges": if owner { registry.all_privileges() } else { Vec::new() },
        "duties": if owner { registry.all_duties() } else { Vec::new() },
        "roles": if owner { registry.all_roles() } else { Vec::new() },
        "capabilities": {
            "designer": owner || has_any_customize(db, account_id, owner),
            "securityAdmin": owner,
            "maintenance": owner,
            "myAccount": true,
        },
        "customizeApps": if owner {
            registry.loaded_apps().into_iter().map(|app| app.name).collect::<Vec<_>>()
        } else {
            customize.into_iter().collect::<Vec<_>>()
        },
    }))
}

fn report_source(report: &crate::meta::ReportMeta) -> &str {
    report.data_source.as_str()
}

fn filter_items(
    items: &[Value],
    can_form: &dyn Fn(&str) -> bool,
    can_report: &dyn Fn(&str) -> bool,
    can_function: &dyn Fn(&str) -> bool,
) -> Vec<Value> {
    items
        .iter()
        .filter_map(|item| {
            if !menu_visible(item) {
                return None;
            }
            if let Some(children) = item.get("items").and_then(Value::as_array) {
                let filtered = filter_items(children, can_form, can_report, can_function);
                let target_ok = target_allowed(item, can_form, can_report, can_function);
                if filtered.is_empty() && !target_ok {
                    return None;
                }
                let mut next = item.clone();
                if let Some(object) = next.as_object_mut() {
                    object.insert("items".into(), json!(filtered));
                }
                return Some(next);
            }
            if target_allowed(item, can_form, can_report, can_function) {
                Some(item.clone())
            } else {
                None
            }
        })
        .collect()
}

fn menu_visible(item: &Value) -> bool {
    if let Some(visible) = item.get("visible").and_then(Value::as_bool) {
        return visible;
    }
    item.get("hidden").and_then(Value::as_bool) != Some(true)
}

fn target_allowed(
    item: &Value,
    can_form: &dyn Fn(&str) -> bool,
    can_report: &dyn Fn(&str) -> bool,
    can_function: &dyn Fn(&str) -> bool,
) -> bool {
    if let Some(form) = item.get("form").and_then(Value::as_str) {
        return can_form(form);
    }
    let Some(target) = item.get("target") else {
        return false;
    };
    let kind = target.get("type").and_then(Value::as_str).unwrap_or("");
    let name = target.get("name").and_then(Value::as_str).unwrap_or("");
    match kind {
        "form" => can_form(name),
        "report" => can_report(name),
        "function" => can_function(name),
        _ => false,
    }
}
