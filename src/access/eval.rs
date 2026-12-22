//! Effective Role → Duty → Privilege evaluation, read in the same transaction.
use super::AppGrant;
use crate::data::DataOp;
use crate::meta::Registry;
use rusqlite::{Connection, OptionalExtension};
use std::collections::{HashMap, HashSet};

pub fn assigned_roles(db: &Connection, account_id: i64) -> rusqlite::Result<Vec<String>> {
    let mut stmt = db.prepare("SELECT role FROM FW_UserRole WHERE account_id=?1 ORDER BY role")?;
    let rows = stmt.query_map([account_id], |row| row.get(0))?;
    rows.collect()
}

pub fn roles_of(db: &Connection, account_id: i64) -> rusqlite::Result<Vec<String>> {
    if !account_enabled(db, account_id) {
        return Ok(Vec::new());
    }
    assigned_roles(db, account_id)
}

pub fn account_enabled(db: &Connection, account_id: i64) -> bool {
    db.query_row(
        "SELECT enabled FROM FW_Account WHERE id=?1",
        [account_id],
        |row| row.get::<_, i64>(0),
    )
    .optional()
    .ok()
    .flatten()
        == Some(1)
}

/// The built-in App Admin role of an app. It is computed, never an artifact:
/// artifact names cannot contain ":".
pub fn admin_role(app: &str) -> String {
    format!("{app}:admin")
}

/// The app a role name is the built-in App Admin of. `system` has none.
pub fn admin_role_app(role: &str) -> Option<&str> {
    role.strip_suffix(":admin")
        .filter(|app| !app.is_empty() && *app != "system")
}

/// Open and Customize of one account, per app, read now. This is the only place
/// that decides them: App Admin implies Open and never Customize. A disabled
/// account has none, and a failed read grants nothing.
fn app_grants(db: &Connection, account_id: i64) -> HashMap<String, AppGrant> {
    if !account_enabled(db, account_id) {
        return HashMap::new();
    }
    read_app_grants(db, account_id).unwrap_or_default()
}

fn read_app_grants(
    db: &Connection,
    account_id: i64,
) -> rusqlite::Result<HashMap<String, AppGrant>> {
    let known_apps: HashSet<String> = db
        .prepare("SELECT name FROM FW_Artifact WHERE kind='app' AND name<>'system'")?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut stmt =
        db.prepare("SELECT app, can_open, can_customize FROM FW_AppAccess WHERE account_id=?1")?;
    let mut grants = stmt
        .query_map([account_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                AppGrant {
                    open: row.get::<_, i64>(1)? == 1,
                    customize: row.get::<_, i64>(2)? == 1,
                },
            ))
        })?
        .collect::<rusqlite::Result<HashMap<_, _>>>()?;
    grants.retain(|app, _| known_apps.contains(app));
    for role in assigned_roles(db, account_id)? {
        if let Some(app) = admin_role_app(&role)
            && known_apps.contains(app)
        {
            grants.entry(app.to_string()).or_default().open = true;
        }
    }
    Ok(grants)
}

pub fn app_grant(db: &Connection, account_id: i64, app: &str, owner: bool) -> AppGrant {
    if owner {
        return AppGrant {
            open: true,
            customize: true,
        };
    }
    app_grants(db, account_id).remove(app).unwrap_or_default()
}

pub fn has_any_customize(db: &Connection, account_id: i64, owner: bool) -> bool {
    owner
        || app_grants(db, account_id)
            .values()
            .any(|grant| grant.customize)
}

pub fn open_apps(db: &Connection, account_id: i64, owner: bool) -> HashSet<String> {
    apps_where(db, account_id, owner, |grant| grant.open)
}

pub fn customize_apps(db: &Connection, account_id: i64, owner: bool) -> HashSet<String> {
    apps_where(db, account_id, owner, |grant| grant.customize)
}

/// Empty for the Master Admin, who needs no list.
fn apps_where(
    db: &Connection,
    account_id: i64,
    owner: bool,
    holds: fn(&AppGrant) -> bool,
) -> HashSet<String> {
    if owner {
        return HashSet::new();
    }
    app_grants(db, account_id)
        .into_iter()
        .filter(|(_, grant)| holds(grant))
        .map(|(app, _)| app)
        .collect()
}

#[derive(Debug, Default, Clone)]
pub struct Effective {
    pub tables: std::collections::HashMap<String, HashSet<&'static str>>,
    pub forms: HashSet<String>,
    pub functions: HashSet<String>,
    pub reports: HashSet<String>,
    pub views: HashSet<String>,
    pub privileges: HashSet<String>,
}

pub fn effective(registry: &Registry, role_names: &[String]) -> Effective {
    effective_with_read_grants(registry, role_names, |_, _, _, _| {})
}

pub(super) fn effective_with_read_grants(
    registry: &Registry,
    role_names: &[String],
    mut on_read: impl FnMut(&str, &str, Option<&str>, Option<&str>),
) -> Effective {
    let mut out = Effective::default();
    for role_name in role_names {
        if let Some(app) = admin_role_app(role_name) {
            apply_app_admin(registry, app, &mut out, |table| {
                on_read(table, role_name, None, None);
            });
            continue;
        }
        let Some(role) = registry.role(role_name) else {
            continue;
        };
        let role_app = role.app.as_deref().unwrap_or("");
        for duty_name in role.duties.iter().flatten() {
            if let Some(duty) = registry.duty(duty_name) {
                if !covers(registry, role_app, duty.app.as_deref().unwrap_or("")) {
                    continue;
                }
                for priv_name in &duty.privileges {
                    apply_privilege(registry, role_app, priv_name, &mut out, |table| {
                        on_read(table, role_name, Some(duty_name), Some(priv_name));
                    });
                }
            }
        }
        for priv_name in role.privileges.iter().flatten() {
            apply_privilege(registry, role_app, priv_name, &mut out, |table| {
                on_read(table, role_name, None, Some(priv_name));
            });
        }
    }
    out
}

/// Everything the app itself owns, computed from the registry, so new screens
/// are covered without an edit. Nothing of an app it depends on.
fn apply_app_admin(
    registry: &Registry,
    app: &str,
    out: &mut Effective,
    mut on_read: impl FnMut(&str),
) {
    let own = |object_app: &Option<String>| object_app.as_deref() == Some(app);
    for table in registry.all_tables() {
        if own(&table.app) && !table.name.starts_with("FW_") {
            out.tables
                .entry(table.name.clone())
                .or_default()
                .extend(["read", "create", "update", "delete"]);
            on_read(&table.name);
        }
    }
    let forms = registry
        .all_forms()
        .into_iter()
        .filter(|item| own(&item.app));
    out.forms.extend(forms.map(|item| item.name.clone()));
    let functions = registry
        .all_functions()
        .into_iter()
        .filter(|item| own(&item.app));
    out.functions
        .extend(functions.map(|item| item.name.clone()));
    let reports = registry
        .all_reports()
        .into_iter()
        .filter(|item| own(&item.app));
    out.reports.extend(reports.map(|item| item.name.clone()));
    let views = registry
        .all_views()
        .into_iter()
        .filter(|item| own(&item.app));
    out.views.extend(views.map(|item| item.name.clone()));
    let privileges = registry
        .all_privileges()
        .into_iter()
        .filter(|item| own(&item.app));
    out.privileges
        .extend(privileges.map(|item| item.name.clone()));
}

fn covers(registry: &Registry, grant_app: &str, object_app: &str) -> bool {
    !grant_app.is_empty()
        && !object_app.is_empty()
        && registry.app_depends_on(grant_app, object_app)
}

fn apply_privilege(
    registry: &Registry,
    role_app: &str,
    name: &str,
    out: &mut Effective,
    mut on_read: impl FnMut(&str),
) {
    let Some(priv_) = registry.privilege(name) else {
        return;
    };
    let priv_app = priv_.app.as_deref().unwrap_or("");
    if !covers(registry, role_app, priv_app) {
        return;
    }
    out.privileges.insert(name.to_string());
    for perm in priv_.table_permissions.iter().flatten() {
        let object_app = registry
            .table(&perm.table)
            .and_then(|table| table.app.as_deref())
            .unwrap_or("");
        if !covers(registry, priv_app, object_app) || !covers(registry, role_app, object_app) {
            continue;
        }
        let ops = out.tables.entry(perm.table.clone()).or_default();
        if perm.read == Some(true) {
            ops.insert("read");
            on_read(&perm.table);
        }
        if perm.create == Some(true) {
            ops.insert("create");
        }
        if perm.update == Some(true) {
            ops.insert("update");
        }
        if perm.delete == Some(true) {
            ops.insert("delete");
        }
    }
    for form in priv_.forms.iter().flatten() {
        let object_app = registry
            .form(form)
            .and_then(|item| item.app.as_deref())
            .unwrap_or("");
        if covers(registry, priv_app, object_app) && covers(registry, role_app, object_app) {
            out.forms.insert(form.clone());
        }
    }
    for name in priv_.functions.iter().flatten() {
        let object_app = registry
            .function(name)
            .and_then(|item| item.app.as_deref())
            .unwrap_or("");
        if covers(registry, priv_app, object_app) && covers(registry, role_app, object_app) {
            out.functions.insert(name.clone());
        }
    }
    for name in priv_.reports.iter().flatten() {
        let object_app = registry
            .report(name)
            .and_then(|item| item.app.as_deref())
            .unwrap_or("");
        if covers(registry, priv_app, object_app) && covers(registry, role_app, object_app) {
            out.reports.insert(name.clone());
        }
    }
    for name in priv_.views.iter().flatten() {
        let object_app = registry
            .view(name)
            .and_then(|item| item.app.as_deref())
            .unwrap_or("");
        if covers(registry, priv_app, object_app) && covers(registry, role_app, object_app) {
            out.views.insert(name.clone());
        }
    }
}

pub fn can_table(effective: &Effective, table: &str, op: DataOp) -> bool {
    let needed = match op {
        DataOp::Read => "read",
        DataOp::Create => "create",
        DataOp::Update => "update",
        DataOp::Delete => "delete",
    };
    effective
        .tables
        .get(table)
        .is_some_and(|ops| ops.contains(needed))
}

pub fn sso_linked(db: &Connection, account_id: i64) -> bool {
    db.query_row(
        "SELECT 1 FROM FW_Identity WHERE account_id=?1 LIMIT 1",
        [account_id],
        |_| Ok(true),
    )
    .optional()
    .ok()
    .flatten()
    .unwrap_or(false)
}
