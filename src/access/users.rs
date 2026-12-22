//! Account administration. Email is the identity; `username` is an adapter.
use super::eval::{assigned_roles, sso_linked};
use crate::auth::crypto::{self, normalize_email};
use crate::auth::store;
use crate::meta::Registry;
use rusqlite::{Connection, Transaction, params};
use serde_json::{Value, json};

pub struct UserError {
    pub status: u16,
    pub code: &'static str,
    pub message: String,
}

impl UserError {
    fn invalid(message: impl Into<String>) -> Self {
        Self {
            status: 400,
            code: "invalid",
            message: message.into(),
        }
    }
    fn not_found() -> Self {
        Self {
            status: 404,
            code: "not_found",
            message: "User not found".into(),
        }
    }
    fn conflict(message: impl Into<String>) -> Self {
        Self {
            status: 409,
            code: "conflict",
            message: message.into(),
        }
    }
}

pub fn identity_email(body: &Value) -> Result<String, UserError> {
    let email = body.get("email").and_then(Value::as_str);
    let username = body.get("username").and_then(Value::as_str);
    if let (Some(email), Some(username)) = (email, username)
        && normalize_email(email) != normalize_email(username)
        && email != username
    {
        return Err(UserError::invalid(
            "email and username must name the same account",
        ));
    }
    let raw = email.or(username).unwrap_or("");
    normalize_email(raw).ok_or_else(|| UserError::invalid("Enter a valid email"))
}

pub fn list_users(db: &Connection) -> rusqlite::Result<Vec<Value>> {
    let mut stmt = db.prepare(
        "SELECT id, email, display_name, enabled, created_at FROM FW_Account ORDER BY email",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, i64>(3)? == 1,
            row.get::<_, i64>(4)?,
        ))
    })?;
    let mut users = Vec::new();
    for row in rows {
        let (id, email, display, enabled, created) = row?;
        users.push(user_payload(db, id, &email, &display, enabled, created)?);
    }
    Ok(users)
}

pub fn user_payload(
    db: &Connection,
    id: i64,
    email: &str,
    display: &str,
    enabled: bool,
    created: i64,
) -> rusqlite::Result<Value> {
    Ok(json!({
        "id": id,
        "email": email,
        "username": email,
        "displayName": display,
        "enabled": enabled,
        "createdAt": created,
        "roles": assigned_roles(db, id)?,
        "appAccess": app_access_of(db, id)?,
        "ssoLinked": sso_linked(db, id),
        "isMasterAdmin": store::is_owner(db, id)?,
    }))
}

fn app_access_of(db: &Connection, id: i64) -> rusqlite::Result<Vec<Value>> {
    let mut stmt = db.prepare(
        "SELECT app, can_open, can_customize FROM FW_AppAccess WHERE account_id=?1 ORDER BY app",
    )?;
    let rows = stmt.query_map([id], |row| {
        Ok(json!({
            "appName": row.get::<_, String>(0)?,
            "canOpen": row.get::<_, i64>(1)? == 1,
            "canCustomize": row.get::<_, i64>(2)? == 1,
        }))
    })?;
    rows.collect()
}

pub fn create_user(
    db: &mut Connection,
    registry: &Registry,
    actor: &str,
    body: &Value,
) -> Result<Value, UserError> {
    let email = identity_email(body)?;
    let password = body.get("password").and_then(Value::as_str).unwrap_or("");
    if !crypto::password_ok(password) {
        return Err(UserError::invalid(
            "Password must be at least 12 characters",
        ));
    }
    if store::account_by_email(db, &email)
        .map_err(|_| UserError::invalid("The account could not be created"))?
        .is_some()
    {
        return Err(UserError::conflict("That email already has an account"));
    }
    let display = body
        .get("displayName")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(email.split('@').next().unwrap_or(&email))
        .to_string();
    let enabled = body.get("enabled").and_then(Value::as_bool).unwrap_or(true);
    let assignments = validate_assignments(registry, body)?;
    let hash = crypto::hash_password(password)
        .map_err(|_| UserError::invalid("The account could not be created"))?;
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|_| UserError::invalid("The account could not be created"))?;
    tx.execute(
        "INSERT INTO FW_Account(email, display_name, enabled) VALUES(?1, ?2, ?3)",
        params![email, display, if enabled { 1 } else { 0 }],
    )
    .map_err(|_| UserError::invalid("The account could not be created"))?;
    let id = tx.last_insert_rowid();
    tx.execute(
        "INSERT INTO FW_Credential(account_id, password_hash) VALUES(?1, ?2)",
        params![id, hash],
    )
    .map_err(|_| UserError::invalid("The account could not be created"))?;
    replace_assignments(&tx, id, &assignments, actor)
        .map_err(|_| UserError::invalid("The account could not be created"))?;
    tx.commit()
        .map_err(|_| UserError::invalid("The account could not be created"))?;
    let created: i64 = db
        .query_row(
            "SELECT created_at FROM FW_Account WHERE id=?1",
            [id],
            |row| row.get(0),
        )
        .unwrap_or(0);
    user_payload(db, id, &email, &display, enabled, created)
        .map_err(|_| UserError::invalid("The account could not be created"))
}

pub fn update_user(
    db: &mut Connection,
    registry: &Registry,
    actor: &str,
    id: i64,
    body: &Value,
) -> Result<Value, UserError> {
    let Some(account) = store::account_by_id(db, id).map_err(|_| UserError::not_found())? else {
        return Err(UserError::not_found());
    };
    if let Some(username) = body.get("username").and_then(Value::as_str)
        && normalize_email(username).as_deref() != Some(account.email.as_str())
        && username != account.email
    {
        return Err(UserError::invalid("Email cannot be changed after creation"));
    }
    if let Some(email) = body.get("email").and_then(Value::as_str)
        && normalize_email(email).as_deref() != Some(account.email.as_str())
    {
        return Err(UserError::invalid("Email cannot be changed after creation"));
    }
    if body.get("password").is_some() {
        return Err(UserError::invalid(
            "Use the reset-password endpoint to set a password",
        ));
    }
    let owner = store::is_owner(db, id).unwrap_or(false);
    let enabled = body
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(account.enabled);
    if owner && !enabled {
        return Err(UserError::conflict(
            "The Master Admin cannot be disabled, demoted or deleted",
        ));
    }
    let display = body
        .get("displayName")
        .and_then(Value::as_str)
        .map(|value| value.trim().to_string())
        .unwrap_or(account.display_name.clone());
    let current_roles = assigned_roles(db, id).unwrap_or_default();
    let current_access = app_access_of(db, id).unwrap_or_default();
    let assignments = if body.get("roles").is_some() || body.get("appAccess").is_some() {
        validate_assignments(
            registry,
            &json!({
                "roles": body.get("roles").cloned().unwrap_or(json!(current_roles)),
                "appAccess": body.get("appAccess").cloned().unwrap_or(json!(current_access)),
            }),
        )?
    } else {
        Assignments {
            roles: current_roles,
            app_access: current_access
                .iter()
                .map(|row| AppGrantIn {
                    app: row["appName"].as_str().unwrap_or("").to_string(),
                    open: row["canOpen"].as_bool().unwrap_or(false),
                    customize: row["canCustomize"].as_bool().unwrap_or(false),
                })
                .collect(),
        }
    };
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|_| UserError::invalid("The account could not be updated"))?;
    tx.execute(
        "UPDATE FW_Account SET display_name=?1, enabled=?2 WHERE id=?3",
        params![display, if enabled { 1 } else { 0 }, id],
    )
    .map_err(|_| UserError::invalid("The account could not be updated"))?;
    replace_assignments(&tx, id, &assignments, actor)
        .map_err(|_| UserError::invalid("The account could not be updated"))?;
    if !enabled {
        store::delete_account_sessions(&tx, id)
            .map_err(|_| UserError::invalid("The account could not be updated"))?;
    }
    tx.commit()
        .map_err(|_| UserError::invalid("The account could not be updated"))?;
    let created: i64 = db
        .query_row(
            "SELECT created_at FROM FW_Account WHERE id=?1",
            [id],
            |row| row.get(0),
        )
        .unwrap_or(0);
    user_payload(db, id, &account.email, &display, enabled, created)
        .map_err(|_| UserError::invalid("The account could not be updated"))
}

pub fn delete_user(db: &mut Connection, id: i64) -> Result<(), UserError> {
    let Some(account) = store::account_by_id(db, id).map_err(|_| UserError::not_found())? else {
        return Err(UserError::not_found());
    };
    if store::is_owner(db, id).unwrap_or(false) {
        return Err(UserError::conflict(
            "The Master Admin cannot be disabled, demoted or deleted",
        ));
    }
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|_| UserError::invalid("The account could not be deleted"))?;
    store::delete_account_sessions(&tx, id)
        .map_err(|_| UserError::invalid("The account could not be deleted"))?;
    tx.execute("DELETE FROM FW_UserRole WHERE account_id=?1", [id])
        .ok();
    tx.execute("DELETE FROM FW_AppAccess WHERE account_id=?1", [id])
        .ok();
    tx.execute("DELETE FROM FW_AppAccessOrigin WHERE account_id=?1", [id])
        .ok();
    tx.execute("DELETE FROM FW_Credential WHERE account_id=?1", [id])
        .ok();
    tx.execute("DELETE FROM FW_Identity WHERE account_id=?1", [id])
        .ok();
    tx.execute(
        "UPDATE FW_Invite SET accepted_account_id=NULL WHERE accepted_account_id=?1",
        [id],
    )
    .ok();
    tx.execute("DELETE FROM FW_RecordDraft WHERE account_id=?1", [id])
        .ok();
    tx.execute("DELETE FROM FW_SavedFilter WHERE account_id=?1", [id])
        .ok();
    tx.execute("DELETE FROM FW_Account WHERE id=?1", [id])
        .map_err(|_| UserError::invalid("The account could not be deleted"))?;
    tx.commit()
        .map_err(|_| UserError::invalid("The account could not be deleted"))?;
    let _ = account;
    Ok(())
}

pub fn unlock_user(db: &Connection, id: i64) -> Result<(), UserError> {
    let Some(account) = store::account_by_id(db, id).map_err(|_| UserError::not_found())? else {
        return Err(UserError::not_found());
    };
    store::clear_login_failures(db, &account.email).map_err(|_| UserError::not_found())?;
    Ok(())
}

pub fn reset_password(db: &mut Connection, id: i64, password: &str) -> Result<(), UserError> {
    if !crypto::password_ok(password) {
        return Err(UserError::invalid(
            "Password must be at least 12 characters",
        ));
    }
    if store::account_by_id(db, id)
        .map_err(|_| UserError::not_found())?
        .is_none()
    {
        return Err(UserError::not_found());
    }
    let hash = crypto::hash_password(password)
        .map_err(|_| UserError::invalid("The password could not be stored"))?;
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|_| UserError::invalid("The password could not be stored"))?;
    tx.execute(
        "INSERT INTO FW_Credential(account_id, password_hash) VALUES(?1, ?2)
         ON CONFLICT(account_id) DO UPDATE SET password_hash=excluded.password_hash",
        params![id, hash],
    )
    .map_err(|_| UserError::invalid("The password could not be stored"))?;
    store::delete_account_sessions(&tx, id)
        .map_err(|_| UserError::invalid("The password could not be stored"))?;
    tx.commit()
        .map_err(|_| UserError::invalid("The password could not be stored"))?;
    Ok(())
}

pub fn change_password(
    db: &mut Connection,
    account_id: i64,
    current: &str,
    new_password: &str,
    keep_session_token: Option<&str>,
) -> Result<(), UserError> {
    if !crypto::password_ok(new_password) {
        return Err(UserError::invalid(
            "Password must be at least 12 characters",
        ));
    }
    let Some(stored) = store::credential_hash(db, account_id).ok().flatten() else {
        return Err(UserError {
            status: 403,
            code: "forbidden",
            message: "Current password is incorrect".into(),
        });
    };
    if !crypto::verify_password(current, &stored) {
        return Err(UserError {
            status: 403,
            code: "forbidden",
            message: "Current password is incorrect".into(),
        });
    }
    let hash = crypto::hash_password(new_password)
        .map_err(|_| UserError::invalid("The password could not be stored"))?;
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|_| UserError::invalid("The password could not be stored"))?;
    tx.execute(
        "UPDATE FW_Credential SET password_hash=?1 WHERE account_id=?2",
        params![hash, account_id],
    )
    .map_err(|_| UserError::invalid("The password could not be stored"))?;
    if let Some(token) = keep_session_token {
        tx.execute(
            "DELETE FROM FW_Session WHERE account_id=?1 AND token_hash!=?2",
            params![account_id, crypto::digest_token(token)],
        )
        .ok();
    } else {
        store::delete_account_sessions(&tx, account_id).ok();
    }
    tx.commit()
        .map_err(|_| UserError::invalid("The password could not be stored"))?;
    crate::access::record_audit(
        db,
        Some(account_id),
        crate::access::ActorVia::Session,
        "system",
        "account.change-password",
        "success",
    )
    .map_err(|_| UserError::invalid("The password could not be stored"))?;
    Ok(())
}

struct Assignments {
    roles: Vec<String>,
    app_access: Vec<AppGrantIn>,
}

struct AppGrantIn {
    app: String,
    open: bool,
    customize: bool,
}

fn validate_assignments(registry: &Registry, body: &Value) -> Result<Assignments, UserError> {
    let mut roles = Vec::new();
    if let Some(value) = body.get("roles")
        && !value.is_array()
    {
        return Err(UserError::invalid("roles must be an array of names"));
    }
    if let Some(value) = body.get("appAccess")
        && !value.is_array()
    {
        return Err(UserError::invalid("appAccess must be an array"));
    }
    for role in body
        .get("roles")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(role) = role.as_str() else {
            return Err(UserError::invalid("roles must be an array of names"));
        };
        if registry.role(role).is_none() {
            return Err(UserError::invalid(format!("Unknown role '{role}'")));
        }
        if !roles.iter().any(|item| item == role) {
            roles.push(role.to_string());
        }
    }
    let known_apps: Vec<String> = registry
        .loaded_apps()
        .into_iter()
        .map(|app| app.name)
        .filter(|name| name != "system")
        .collect();
    let mut app_access = Vec::new();
    let mut seen = Vec::new();
    for grant in body
        .get("appAccess")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let app = grant
            .get("appName")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if !known_apps.iter().any(|name| name == &app) {
            return Err(UserError::invalid(format!("Unknown app '{app}'")));
        }
        if seen.iter().any(|name| name == &app) {
            return Err(UserError::invalid(format!("Duplicate app access '{app}'")));
        }
        seen.push(app.clone());
        app_access.push(AppGrantIn {
            app,
            open: grant
                .get("canOpen")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            customize: grant
                .get("canCustomize")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        });
    }
    Ok(Assignments { roles, app_access })
}

fn replace_assignments(
    tx: &Transaction<'_>,
    id: i64,
    assignments: &Assignments,
    actor: &str,
) -> rusqlite::Result<()> {
    let previous: Vec<(String, String)> = {
        let mut stmt = tx.prepare(
            "SELECT g.app, COALESCE(o.source, 'admin') FROM FW_AppAccess g
             LEFT JOIN FW_AppAccessOrigin o ON o.account_id=g.account_id AND o.app=g.app
             WHERE g.account_id=?1 AND g.can_customize=1",
        )?;
        stmt.query_map([id], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?
    };
    tx.execute("DELETE FROM FW_UserRole WHERE account_id=?1", [id])?;
    tx.execute("DELETE FROM FW_AppAccess WHERE account_id=?1", [id])?;
    tx.execute("DELETE FROM FW_AppAccessOrigin WHERE account_id=?1", [id])?;
    for role in &assignments.roles {
        tx.execute(
            "INSERT INTO FW_UserRole(account_id, role) VALUES(?1, ?2)",
            params![id, role],
        )?;
    }
    for grant in &assignments.app_access {
        tx.execute(
            "INSERT INTO FW_AppAccess(account_id, app, can_open, can_customize, modified_by) VALUES(?1, ?2, ?3, ?4, ?5)",
            params![
                id,
                grant.app,
                if grant.open { 1 } else { 0 },
                if grant.customize { 1 } else { 0 },
                actor
            ],
        )?;
        if grant.customize {
            let source = previous
                .iter()
                .find(|(app, _)| app == &grant.app)
                .map(|(_, source)| source.as_str())
                .unwrap_or("admin");
            tx.execute(
                "INSERT INTO FW_AppAccessOrigin(account_id, app, source) VALUES(?1, ?2, ?3)",
                params![id, grant.app, source],
            )?;
        }
    }
    for (app, _) in &previous {
        let still = assignments
            .app_access
            .iter()
            .any(|grant| grant.app == *app && grant.customize);
        if !still {
            tx.execute(
                "INSERT INTO FW_AccessRevocation(account_id, email, app) SELECT ?1, email, ?2 FROM FW_Account WHERE id=?1",
                params![id, app],
            )?;
        }
    }
    Ok(())
}

pub fn catalog(registry: &Registry) -> Value {
    json!({
        "roles": registry.all_roles().into_iter().map(|role| json!({
            "name": role.name,
            "label": role.label.clone().unwrap_or_else(|| role.name.clone()),
            "legacy": false,
        })).collect::<Vec<_>>(),
        "apps": registry.loaded_apps().into_iter().filter(|app| app.name != "system").map(|app| json!({
            "name": app.name,
            "label": app.label.clone().unwrap_or_else(|| app.name.clone()),
        })).collect::<Vec<_>>(),
    })
}

pub fn customize_review(db: &Connection) -> rusqlite::Result<Vec<Value>> {
    let mut stmt = db.prepare(
        "SELECT a.id, a.email, g.app, COALESCE(o.source, 'unknown'), g.modified_by, g.modified_at
         FROM FW_AppAccess g
         JOIN FW_Account a ON a.id = g.account_id
         LEFT JOIN FW_AppAccessOrigin o ON o.account_id = g.account_id AND o.app = g.app
         WHERE g.can_customize = 1
           AND NOT EXISTS (SELECT 1 FROM FW_InstanceOwner w WHERE w.account_id = a.id)
         ORDER BY a.email, g.app",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(json!({
            "userId": row.get::<_, i64>(0)?,
            "username": row.get::<_, String>(1)?,
            "email": row.get::<_, String>(1)?,
            "appName": row.get::<_, String>(2)?,
            "source": row.get::<_, String>(3)?,
            "modifiedBy": row.get::<_, Option<String>>(4)?,
            "modifiedAt": row.get::<_, i64>(5)?,
        }))
    })?;
    rows.collect()
}

pub fn access_revocations(db: &Connection) -> rusqlite::Result<Vec<Value>> {
    let mut stmt = db.prepare(
        "SELECT id, account_id, email, app, revoked_at FROM FW_AccessRevocation ORDER BY email, app",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(json!({
            "id": row.get::<_, i64>(0)?,
            "userId": row.get::<_, i64>(1)?,
            "username": row.get::<_, String>(2)?,
            "email": row.get::<_, String>(2)?,
            "appName": row.get::<_, String>(3)?,
            "revokedAt": row.get::<_, i64>(4)?,
        }))
    })?;
    rows.collect()
}

pub fn list_invites(db: &Connection) -> rusqlite::Result<Vec<Value>> {
    let mut stmt = db.prepare(
        "SELECT id, email, created_by, expires_at, accepted_at FROM FW_Invite ORDER BY id",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(json!({
            "id": row.get::<_, i64>(0)?,
            "email": row.get::<_, String>(1)?,
            "createdBy": row.get::<_, i64>(2)?,
            "expiresAt": row.get::<_, i64>(3)?,
            "accepted": row.get::<_, Option<i64>>(4)?.is_some(),
        }))
    })?;
    rows.collect()
}
