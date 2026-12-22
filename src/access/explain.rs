//! Plain-language access explanation for the Master Admin.
use super::eval::{account_enabled, app_grant, assigned_roles, can_table, effective};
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
    let owner = crate::auth::store::is_owner(db, account_id).unwrap_or(false);
    let enabled = account_enabled(db, account_id);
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
    let eval = effective(registry, &roles);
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
        let allowed = owner || (grant.open && can_table(&eval, &table.name, DataOp::Read));
        if allowed {
            let via = privilege_reason(registry, &roles, &table.name);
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
                && can_table(&eval, &form.table, DataOp::Read));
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
            if !object_app.is_empty() && !registry.app_depends_on(app, object_app) {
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

fn privilege_reason(registry: &Registry, roles: &[String], table: &str) -> String {
    for role_name in roles {
        let Some(role) = registry.role(role_name) else {
            continue;
        };
        for duty_name in role.duties.iter().flatten() {
            if let Some(duty) = registry.duty(duty_name) {
                for priv_name in &duty.privileges {
                    if privilege_reads(registry, priv_name, table) {
                        return format!(
                            "role {role_name} includes duty {duty_name} and privilege {priv_name}"
                        );
                    }
                }
            }
        }
        for priv_name in role.privileges.iter().flatten() {
            if privilege_reads(registry, priv_name, table) {
                return format!("role {role_name} includes privilege {priv_name}");
            }
        }
    }
    "the Master Admin grant applies".into()
}

fn privilege_reads(registry: &Registry, name: &str, table: &str) -> bool {
    registry.privilege(name).is_some_and(|privilege| {
        privilege
            .table_permissions
            .iter()
            .flatten()
            .any(|perm| perm.table == table && perm.read == Some(true))
    })
}
