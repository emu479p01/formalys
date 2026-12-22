//! Plain-language access explanation for the Master Admin.
use super::eval::{
    account_enabled, app_grant, assigned_roles, can_table, effective_with_read_grants,
};
use crate::data::DataOp;
use crate::meta::Registry;
use rusqlite::Connection;
use serde_json::{Value, json};

pub fn explain_access(
    db: &Connection,
    registry: &Registry,
    account_id: i64,
    app: &str,
) -> Result<Value, String> {
    if app.is_empty() {
        return Err("app is required".into());
    }
    if app == "system" || registry.app(app).is_none() {
        return Err("Unknown app".into());
    }
    let enabled = account_enabled(db, account_id);
    let owner = enabled && crate::auth::store::is_owner(db, account_id).unwrap_or(false);
    let email: String = db
        .query_row(
            "SELECT email FROM FW_Account WHERE id=?1",
            [account_id],
            |row| row.get(0),
        )
        .map_err(|_| "Unknown account".to_string())?;
    let mut reasons = Vec::new();
    let mut warnings = Vec::new();
    if owner {
        reasons.push(json!({
            "kind": "owner",
            "text": format!("{email} is the Master Admin and can open every app and every table."),
        }));
    } else if !enabled {
        reasons.push(json!({
            "kind": "disabled",
            "text": format!("{email} is disabled, so no grant applies on the next request."),
        }));
    }
    let grant = app_grant(db, account_id, app, owner);
    if grant.open {
        reasons.push(json!({
            "kind": "open",
            "text": format!("{email} can open {app} because Open is granted."),
        }));
    } else {
        reasons.push(json!({
            "kind": "open",
            "text": format!("{email} cannot open {app} because Open is not granted."),
        }));
    }
    if grant.customize {
        reasons.push(json!({
            "kind": "customize",
            "text": format!("{email} can customize {app}. Customize never grants data access."),
        }));
    }
    let roles = if enabled || owner {
        assigned_roles(db, account_id).unwrap_or_default()
    } else {
        Vec::new()
    };
    if roles.is_empty() && !owner {
        reasons.push(json!({
            "kind": "roles",
            "text": format!("{email} has no roles, so no table privilege is granted."),
        }));
    }
    let mut read_grants = std::collections::HashMap::new();
    let eval = effective_with_read_grants(registry, &roles, |table, role, duty, privilege| {
        read_grants
            .entry(table.to_string())
            .or_insert_with(|| match duty {
                Some(duty) => format!("role {role} includes duty {duty} and privilege {privilege}"),
                None => format!("role {role} includes privilege {privilege}"),
            });
    });
    let can_read = |name: &str| {
        !name.starts_with("FW_")
            && registry
                .table(name)
                .and_then(|table| table.app.as_deref())
                .is_some_and(|app| {
                    owner
                        || (app_grant(db, account_id, app, false).open
                            && can_table(&eval, name, DataOp::Read))
                })
    };
    for role_name in &roles {
        reasons.push(json!({
            "kind": "role",
            "text": format!("{email} holds role {role_name}."),
        }));
    }
    for table in registry.all_tables() {
        if table.app.as_deref() != Some(app) || table.name.starts_with("FW_") {
            continue;
        }
        if can_read(&table.name) {
            let via = read_grants
                .get(&table.name)
                .map(String::as_str)
                .filter(|_| !owner)
                .unwrap_or("the Master Admin grant applies");
            reasons.push(json!({
                "kind": "table",
                "text": format!("{email} can read {} because {via}.", table.name),
            }));
        } else {
            reasons.push(json!({
                "kind": "table",
                "text": format!("{email} cannot read {}.", table.name),
            }));
            warnings.push(json!({
                "kind": "unreachable",
                "text": format!("Table {} in {app} is unreachable for {email}.", table.name),
            }));
        }
    }
    for form in registry.all_forms() {
        if form.app.as_deref() != Some(app) {
            continue;
        }
        let reachable = owner
            || (grant.open
                && eval.forms.contains(&form.name)
                && can_read(&form.table)
                && form.lines.iter().flatten().all(|line| {
                    line.get("table")
                        .and_then(Value::as_str)
                        .is_none_or(can_read)
                }));
        if !reachable {
            warnings.push(json!({
                "kind": "unreachable",
                "text": format!("Form {} in {app} is unreachable for {email}.", form.name),
            }));
        }
    }
    for privilege in registry.all_privileges() {
        if privilege.app.as_deref() != Some(app) {
            continue;
        }
        for perm in privilege.table_permissions.iter().flatten() {
            let object_app = registry
                .table(&perm.table)
                .and_then(|table| table.app.as_deref())
                .unwrap_or("");
            if !object_app.is_empty() && object_app != app {
                warnings.push(json!({
                    "kind": "wide",
                    "text": format!(
                        "Privilege {} in {app} grants {} in {object_app}, which is wider than {app}.",
                        privilege.name, perm.table
                    ),
                }));
            }
        }
    }
    Ok(json!({
        "account": account_id,
        "email": email,
        "app": app,
        "reasons": reasons,
        "warnings": warnings,
    }))
}
