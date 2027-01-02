//! Runtime metadata filtered by Open and effective privileges.
use super::eval::{can_table, customize_apps, effective, has_any_customize, open_apps, roles_of};
use crate::data::DataOp;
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
    runtime_metadata_in(db, state_dir, account_id, owner, true)
}

pub fn runtime_metadata_in(
    db: &Connection,
    state_dir: &Path,
    account_id: i64,
    owner: bool,
    design_allowed: bool,
) -> Result<Value, String> {
    if !crate::access::eval::account_enabled(db, account_id) {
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
    let registry = crate::data::live_registry(state_dir, db)?;
    Ok(runtime_metadata_for(
        db,
        &registry,
        account_id,
        owner,
        design_allowed,
    ))
}

pub(super) fn runtime_metadata_for(
    db: &Connection,
    registry: &crate::meta::Registry,
    account_id: i64,
    owner: bool,
    design_allowed: bool,
) -> Value {
    let roles = roles_of(db, account_id).unwrap_or_default();
    let eval = effective(registry, &roles);
    let open = open_apps(db, account_id, owner);
    let customize = customize_apps(db, account_id, owner);
    let can_open_app = |app: &str| owner || open.contains(app);
    let can_read = |table: &str| {
        if table.starts_with("FW_") {
            return false;
        }
        let owning = registry
            .table(table)
            .and_then(|meta| meta.app.as_deref())
            .unwrap_or("");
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
            && can_open_app(form.app.as_deref().unwrap_or(""))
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
        (owner || eval.reports.contains(name))
            && can_open_app(report.app.as_deref().unwrap_or(""))
            && can_read(report_source(report))
            // The PDF route reads the line tables under the same rule.
            && report.line_sources.iter().flatten().all(|source| {
                source
                    .get("table")
                    .and_then(Value::as_str)
                    .is_some_and(can_read)
            })
    };
    let can_function = |name: &str| {
        let Some(function) = registry.function(name) else {
            return false;
        };
        (owner || eval.functions.contains(name))
            && can_open_app(function.app.as_deref().unwrap_or(""))
    };
    let can_view = |name: &str| {
        let Some(view) = registry.view(name) else {
            return false;
        };
        if !(owner || eval.views.contains(name)) || !can_open_app(view.app.as_deref().unwrap_or(""))
        {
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

    // One rule for top-level charts and form charts: the chart's own app and view.
    let can_chart = |chart: &crate::meta::ChartMeta| {
        (owner || eval.views.contains(&chart.view))
            && can_view(&chart.view)
            && can_open_app(chart.app.as_deref().unwrap_or(""))
    };
    let can_chart_named = |name: &str| registry.chart(name).is_some_and(&can_chart);

    let forms: Vec<Value> = registry
        .all_forms()
        .into_iter()
        .filter(|form| can_form(&form.name))
        .map(|form| {
            let mut value = serde_json::to_value(form).unwrap_or(Value::Null);
            filter_form_actions(
                &mut value,
                owner,
                &eval,
                &can_function,
                &can_report,
                &can_read,
                &can_chart_named,
            );
            value
        })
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
        .map(|table| {
            let mut value = serde_json::to_value(table).unwrap_or(Value::Null);
            let app_open = can_open_app(table.app.as_deref().unwrap_or(""));
            let may = |op| owner || (app_open && can_table(&eval, &table.name, op));
            // Lets the browser hide buttons the server would refuse. The server still decides.
            if let Some(object) = value.as_object_mut() {
                object.insert(
                    "allowed".into(),
                    json!({
                        "create": may(DataOp::Create),
                        "update": may(DataOp::Update),
                        "delete": may(DataOp::Delete),
                    }),
                );
            }
            value
        })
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
            .filter(|menu| menu.app.as_deref() == Some(app.name.as_str()))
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
        let mut entry = json!({
            "name": app.name,
            "label": app.label.clone().unwrap_or_else(|| app.name.clone()),
            "menus": menus,
        });
        // The menu rail draws the app's mark from it.
        if let Some(icon) = &app.icon {
            entry["icon"] = json!(icon);
        }
        apps.push(entry);
    }

    json!({
        "apps": apps,
        "tables": tables,
        "enums": registry.all_enums().into_iter().filter(|item| visible_enums.contains(&item.name)).collect::<Vec<_>>(),
        "forms": forms,
        "reports": registry.all_reports().into_iter().filter(|report| can_report(&report.name)).collect::<Vec<_>>(),
        "views": registry.all_views().into_iter().filter(|view| can_view(&view.name)).collect::<Vec<_>>(),
        "charts": registry.all_charts().into_iter().filter(|chart| can_chart(chart)).collect::<Vec<_>>(),
        "privileges": if owner { registry.all_privileges() } else { Vec::new() },
        "duties": if owner { registry.all_duties() } else { Vec::new() },
        "roles": if owner { registry.all_roles() } else { Vec::new() },
        "capabilities": {
            "designer": design_allowed && (owner || has_any_customize(db, account_id, owner)),
            "securityAdmin": owner,
            "maintenance": owner,
            "myAccount": true,
        },
        "customizeApps": if owner {
            registry.loaded_apps().into_iter().map(|app| app.name).filter(|name| name != "system").collect::<Vec<_>>()
        } else {
            customize.into_iter().filter(|name| name != "system").collect::<Vec<_>>()
        },
    })
}

fn report_source(report: &crate::meta::ReportMeta) -> &str {
    report.data_source.as_str()
}

fn filter_form_actions(
    form: &mut Value,
    owner: bool,
    eval: &super::eval::Effective,
    can_function: &dyn Fn(&str) -> bool,
    can_report: &dyn Fn(&str) -> bool,
    can_read: &dyn Fn(&str) -> bool,
    can_chart: &dyn Fn(&str) -> bool,
) {
    let keep = |action: &Value| {
        if owner {
            return true;
        }
        if let Some(privilege) = action.get("privilege").and_then(Value::as_str)
            && !eval.privileges.contains(privilege)
        {
            return false;
        }
        let target = action
            .get("target")
            .or_else(|| action.get("action"))
            .and_then(Value::as_str)
            .unwrap_or("");
        match action
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("function")
        {
            "report" => can_report(target),
            "picker" => action
                .get("picker")
                .and_then(|picker| picker.get("table"))
                .and_then(Value::as_str)
                .is_some_and(can_read),
            _ => can_function(target),
        }
    };
    if let Some(actions) = form.get_mut("actions").and_then(Value::as_array_mut) {
        actions.retain(keep);
    }
    if let Some(charts) = form.get_mut("charts").and_then(Value::as_array_mut) {
        charts.retain(|chart| {
            chart
                .get("chart")
                .and_then(Value::as_str)
                .is_some_and(can_chart)
        });
    }
    if let Some(lines) = form.get_mut("lines").and_then(Value::as_array_mut) {
        for line in lines {
            if let Some(actions) = line.get_mut("actions").and_then(Value::as_array_mut) {
                actions.retain(keep);
            }
        }
    }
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
