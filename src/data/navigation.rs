//! Favourites and recent items per account, app and menu item.
//!
//! Only menu items the account can open right now are listed or changed. Every
//! read and write works from the live catalog, so a removed menu, a revoked app
//! or a lost grant drops the row, and nobody learns of an app they cannot open.
//! Callers run these functions inside one immediate transaction.
use crate::access::runtime_metadata;
use chrono::SecondsFormat;
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::Path;

/// Recent items kept per app, as Emu keeps them.
pub const RECENT_PER_APP: usize = 10;

#[derive(Debug, PartialEq, Eq)]
pub enum NavError {
    /// Hidden, missing, or in another app: the same answer for all three.
    Unavailable,
    Internal,
}

impl From<rusqlite::Error> for NavError {
    fn from(_: rusqlite::Error) -> Self {
        Self::Internal
    }
}

/// Menu item key → owning app, for every item this account can open now.
pub type Catalog = HashMap<(String, String), String>;

pub fn catalog(
    db: &Connection,
    state_dir: &Path,
    account_id: i64,
    owner: bool,
) -> Result<Catalog, NavError> {
    let metadata =
        runtime_metadata(db, state_dir, account_id, owner).map_err(|_| NavError::Internal)?;
    let mut out = Catalog::new();
    for app in metadata["apps"].as_array().into_iter().flatten() {
        let app_name = app["name"].as_str().unwrap_or_default();
        for menu in app["menus"].as_array().into_iter().flatten() {
            let menu_name = menu["name"].as_str().unwrap_or_default();
            collect_leaves(&menu["items"], menu_name, app_name, &mut out);
        }
    }
    Ok(out)
}

/// Only leaves are favouritable, as in Emu: a group is never a target itself.
fn collect_leaves(items: &Value, menu: &str, app: &str, out: &mut Catalog) {
    for item in items.as_array().into_iter().flatten() {
        if let Some(children) = item.get("items").and_then(Value::as_array)
            && !children.is_empty()
        {
            collect_leaves(&item["items"], menu, app, out);
            continue;
        }
        if let Some(id) = item.get("id").and_then(Value::as_str)
            && !id.is_empty()
        {
            out.insert((menu.to_string(), id.to_string()), app.to_string());
        }
    }
}

/// Drop rows whose item is no longer in the catalog. Runs before every answer.
fn prune_unavailable(db: &Connection, account_id: i64, catalog: &Catalog) -> Result<(), NavError> {
    let rows: Vec<(i64, String, String)> = db
        .prepare("SELECT id, menu_name, item_id FROM FW_NavigationItem WHERE account_id=?1")?
        .query_map([account_id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    for (id, menu, item) in rows {
        if !catalog.contains_key(&(menu, item)) {
            db.execute("DELETE FROM FW_NavigationItem WHERE id=?1", [id])?;
        }
    }
    Ok(())
}

fn iso(ms: i64) -> Option<String> {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|at| at.to_rfc3339_opts(SecondsFormat::Millis, true))
}

fn shape(app: &str, menu: &str, item: &str, last_opened_ms: Option<i64>) -> Value {
    json!({
        "app": app,
        "menuName": menu,
        "itemId": item,
        "lastOpenedAt": last_opened_ms.and_then(iso),
    })
}

/// Favourites and the recent window, after pruning. Never lists a hidden item.
pub fn list(
    db: &Connection,
    state_dir: &Path,
    account_id: i64,
    owner: bool,
) -> Result<Value, NavError> {
    let catalog = catalog(db, state_dir, account_id, owner)?;
    prune_unavailable(db, account_id, &catalog)?;
    let mut rows: Vec<(String, String, bool, Option<i64>)> = db
        .prepare(
            "SELECT menu_name, item_id, favorite, last_opened_ms FROM FW_NavigationItem
             WHERE account_id=?1 ORDER BY last_opened_ms IS NULL, last_opened_ms DESC, id",
        )?
        .query_map([account_id], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get::<_, i64>(2)? == 1,
                row.get(3)?,
            ))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let favorites: Vec<Value> = rows
        .iter()
        .filter(|row| row.2)
        .map(|(menu, item, _, opened)| {
            shape(&catalog[&(menu.clone(), item.clone())], menu, item, *opened)
        })
        .collect();
    // The window is per app; the newest rows come first.
    let mut per_app: HashMap<String, usize> = HashMap::new();
    rows.retain(|row| row.3.is_some());
    let recent: Vec<Value> = rows
        .iter()
        .filter_map(|(menu, item, _, opened)| {
            let app = catalog[&(menu.clone(), item.clone())].clone();
            let count = per_app.entry(app.clone()).or_insert(0);
            *count += 1;
            (*count <= RECENT_PER_APP).then(|| shape(&app, menu, item, *opened))
        })
        .collect();
    Ok(json!({ "favorites": favorites, "recent": recent }))
}

/// Record that an item was opened. `now_ms` is the request time.
pub fn record_recent(
    db: &Connection,
    state_dir: &Path,
    account_id: i64,
    owner: bool,
    key: (&str, &str),
    app_hint: Option<&str>,
    now_ms: i64,
) -> Result<(), NavError> {
    let catalog = catalog(db, state_dir, account_id, owner)?;
    prune_unavailable(db, account_id, &catalog)?;
    let app = permitted(&catalog, key, app_hint)?;
    // Strictly after the account's newest stamp, so same-millisecond opens keep their order.
    let newest: Option<i64> = db.query_row(
        "SELECT MAX(last_opened_ms) FROM FW_NavigationItem WHERE account_id=?1",
        [account_id],
        |row| row.get(0),
    )?;
    let stamp = now_ms.max(newest.unwrap_or(0) + 1);
    db.execute(
        "INSERT INTO FW_NavigationItem(account_id, menu_name, item_id, last_opened_ms) VALUES(?1, ?2, ?3, ?4)
         ON CONFLICT(account_id, menu_name, item_id) DO UPDATE SET last_opened_ms=excluded.last_opened_ms",
        params![account_id, key.0, key.1, stamp],
    )?;
    // Keep the newest RECENT_PER_APP rows of this app. A favourite stays, without a recent stamp.
    let mut stale: Vec<(i64, String, String, bool, i64)> = Vec::new();
    {
        let mut stmt = db.prepare(
            "SELECT id, menu_name, item_id, favorite, last_opened_ms FROM FW_NavigationItem
             WHERE account_id=?1 AND last_opened_ms IS NOT NULL ORDER BY last_opened_ms DESC, id",
        )?;
        let rows = stmt.query_map([account_id], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get::<_, i64>(3)? == 1,
                row.get(4)?,
            ))
        })?;
        let mut kept = 0usize;
        for row in rows {
            let row: (i64, String, String, bool, i64) = row?;
            if catalog
                .get(&(row.1.clone(), row.2.clone()))
                .map(String::as_str)
                != Some(app.as_str())
            {
                continue;
            }
            kept += 1;
            if kept > RECENT_PER_APP {
                stale.push(row);
            }
        }
    }
    for (id, _, _, favorite, _) in stale {
        if favorite {
            db.execute(
                "UPDATE FW_NavigationItem SET last_opened_ms=NULL WHERE id=?1",
                [id],
            )?;
        } else {
            db.execute("DELETE FROM FW_NavigationItem WHERE id=?1", [id])?;
        }
    }
    Ok(())
}

/// Set or clear a favourite. Clearing removes the row when it is not recent either.
pub fn set_favorite(
    db: &Connection,
    state_dir: &Path,
    account_id: i64,
    owner: bool,
    key: (&str, &str),
    app_hint: Option<&str>,
    favorite: bool,
) -> Result<(), NavError> {
    let catalog = catalog(db, state_dir, account_id, owner)?;
    prune_unavailable(db, account_id, &catalog)?;
    permitted(&catalog, key, app_hint)?;
    db.execute(
        "INSERT INTO FW_NavigationItem(account_id, menu_name, item_id, favorite) VALUES(?1, ?2, ?3, ?4)
         ON CONFLICT(account_id, menu_name, item_id) DO UPDATE SET favorite=excluded.favorite",
        params![account_id, key.0, key.1, i64::from(favorite)],
    )?;
    db.execute(
        "DELETE FROM FW_NavigationItem WHERE account_id=?1 AND menu_name=?2 AND item_id=?3
         AND favorite=0 AND last_opened_ms IS NULL",
        params![account_id, key.0, key.1],
    )?;
    Ok(())
}

fn permitted(
    catalog: &Catalog,
    key: (&str, &str),
    app_hint: Option<&str>,
) -> Result<String, NavError> {
    let app = catalog
        .get(&(key.0.to_string(), key.1.to_string()))
        .ok_or(NavError::Unavailable)?;
    match app_hint {
        Some(hint) if hint != app => Err(NavError::Unavailable),
        _ => Ok(app.clone()),
    }
}
