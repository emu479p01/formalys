//! Trusted offline operator commands, run against the configured database:
//! publish immutable ISV core versions, preview and apply them to one app, and
//! grant designers the LOC or CUS layer. None of this is reachable from the web.
//! `core-change-*` moves an app to any version of its core with a single-use
//! token; `core-preview` and `core-apply` only move forward.
use super::{
    Context,
    change::{self, Change},
    db,
    db::{Error, Result},
    fields,
    layers::{self, Core, Layer},
    portable,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};

// The @ prefix distinguishes offline operations from any web principal.
const OPERATOR: &str = "@operator";
const DEV_ONLY: Error = Error(403, "layer changes are allowed in DEV only");
const PREVIEW_SECONDS: i64 = 600;
const SPENT: Error = Error(409, "change preview expired or already used, preview again");
const STALE: Error = Error(409, "app changed since the preview, preview again");

pub(super) fn dev(c: &Context) -> Result<()> {
    if c.env == "DEV" {
        Ok(())
    } else {
        Err(DEV_ONLY)
    }
}

/// One successful operator action in the app's audit log.
pub(super) fn audit(
    db: &Connection,
    app: &str,
    action: &str,
    revision: i64,
    target: &str,
) -> Result<()> {
    db.execute(
        "INSERT INTO events(app,user,action,revision,ok,target) VALUES(?,?,?,?,1,?)",
        params![app, OPERATOR, action, revision, target],
    )?;
    Ok(())
}

/// Publish one core version. Versions only grow and each must extend the latest.
pub fn publish(db: &mut Connection, c: &Context, bytes: &[u8]) -> Result<Value> {
    dev(c)?;
    let core = Core::parse(bytes)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let latest: i64 = tx.query_row(
        "SELECT coalesce(max(version),0) FROM cores WHERE name=?",
        [&core.core],
        |r| r.get(0),
    )?;
    if core.version <= latest {
        return Err(Error(
            409,
            "core version must exceed every published version",
        ));
    }
    if let Some(previous) = layers::core(&tx, &core.core, latest)?
        && !core.extends(&previous)
    {
        return Err(Error(
            409,
            "core version is not compatible: keep every field key and kind, only append options, add optional fields",
        ));
    }
    tx.execute(
        "INSERT INTO cores(name,version,body) VALUES(?,?,?)",
        params![core.core, core.version, json!(core).to_string()],
    )?;
    let target = format!("{}@{}", core.core, core.version);
    portable::reserve(&tx, &core.core)?;
    audit(&tx, "system", "core.publish", 0, &target)?;
    tx.commit()?;
    Ok(json!({"ok":true,"core":core.core,"version":core.version}))
}

/// Every published core version and the apps bound to it.
pub fn list(db: &mut Connection) -> Result<Value> {
    let tx = db.transaction()?;
    let versions = tx
        .prepare("SELECT name,version FROM cores ORDER BY name,version")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<Vec<(String, i64)>>>()?;
    let mut cores = Vec::new();
    for (name, version) in versions {
        let apps = tx
            .prepare("SELECT app FROM bindings WHERE core=? AND version=? ORDER BY app")?
            .query_map(params![name, version], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        cores.push(json!({"core":name,"version":version,"apps":apps}));
    }
    Ok(json!({"cores":cores}))
}

/// The forward-only checks of `core-preview` and `core-apply`, inside the
/// caller's transaction.
fn plan(db: &Connection, app: &str, name: &str, version: i64) -> Result<Change> {
    let bound = layers::load(db, app)?;
    let from = match &bound {
        Some(stack) if stack.core.core == name => stack.core.version,
        _ => 0,
    };
    if version <= from {
        return Err(Error(409, "app is already at this core version or newer"));
    }
    let plan = change::compose(db, app, name, version)?;
    if plan.records > 0 && !fields::compatible(&plan.current, &plan.next) {
        return Err(Error(
            409,
            "not compatible with stored records, new fields must be optional",
        ));
    }
    Ok(plan)
}

/// Dry run: the same checks as `apply`, and the transaction is always dropped.
pub fn preview(db: &mut Connection, app: &str, name: &str, version: i64) -> Result<Value> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    Ok(plan(&tx, app, name, version)?.report(app))
}

/// Bind or upgrade one app, only from the stated core version (0 when unbound)
/// and form revision. Records, views, members and history are left in place.
pub fn apply(
    db: &mut Connection,
    c: &Context,
    app: &str,
    name: &str,
    version: i64,
    from: i64,
    revision: i64,
) -> Result<Value> {
    dev(c)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let current = db::load(&tx, app)?;
    let bound = layers::load(&tx, app)?.map_or(0, |stack| stack.core.version);
    if bound != from || current.revision != revision {
        return Err(Error(409, "app changed since the preview, preview again"));
    }
    let plan = plan(&tx, app, name, version)?;
    let report = plan.report(app);
    plan.stack.store(&tx, app)?;
    let published = db::publish(&tx, app, OPERATOR, plan.next, None)?;
    let action = if from == 0 {
        "core.bind"
    } else {
        "core.upgrade"
    };
    let target = format!("{name}@{version}");
    audit(&tx, app, action, published.revision, &target)?;
    tx.commit()?;
    Ok(json!({"ok":true,"revision":published.revision,"applied":report}))
}

/// Check a bind, upgrade or rollback and issue the token that applies exactly
/// it. One preview per app is live; a new one replaces it.
pub fn change_preview(
    db: &mut Connection,
    c: &Context,
    app: &str,
    name: &str,
    version: i64,
) -> Result<Value> {
    dev(c)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let change = change::assess(&tx, app, name, version)?;
    if change.from == version {
        return Err(Error(409, "app is already at this core version"));
    }
    let impact = change.report(app);
    let token = db::random()?;
    tx.execute(
        "DELETE FROM change_previews WHERE app=? OR expires<=unixepoch()",
        [app],
    )?;
    tx.execute(
        "INSERT INTO change_previews VALUES(?,?,?,?,?,?,?,unixepoch()+?)",
        params![
            db::digest(&token),
            app,
            name,
            version,
            change.from,
            change.current.revision,
            impact.to_string(),
            PREVIEW_SECONDS
        ],
    )?;
    tx.commit()?;
    Ok(json!({"ok":true,"token":token,"expires_in":PREVIEW_SECONDS,"impact":impact}))
}

struct Previewed {
    app: String,
    core: String,
    version: i64,
    from: i64,
    revision: i64,
    impact: String,
}

/// Recheck a previewed change against the app as it is now, then publish it.
/// Every refusal comes before the first write.
fn commit_change(db: &Connection, seen: &Previewed) -> Result<Value> {
    let change = change::assess(db, &seen.app, &seen.core, seen.version)?;
    let impact = change.report(&seen.app);
    let same = serde_json::from_str::<Value>(&seen.impact).is_ok_and(|old| old == impact);
    if change.from != seen.from || change.current.revision != seen.revision || !same {
        return Err(STALE);
    }
    change.stack.store(db, &seen.app)?;
    let published = db::publish(db, &seen.app, OPERATOR, change.next, None)?;
    let action = match seen.from {
        0 => "core.bind",
        from if from < seen.version => "core.upgrade",
        _ => "core.rollback",
    };
    let target = format!("{}@{}", seen.core, seen.version);
    audit(db, &seen.app, action, published.revision, &target)?;
    Ok(json!({"ok":true,"revision":published.revision,"applied":impact}))
}

/// Apply a previewed change. The token is spent by the attempt, applied or
/// refused; only a storage failure leaves it (and the app) untouched.
pub fn change_apply(db: &mut Connection, c: &Context, token: &str) -> Result<Value> {
    dev(c)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let digest = db::digest(token);
    let seen = tx
        .query_row(
            "SELECT app,core,version,from_version,app_revision,impact FROM change_previews
            WHERE digest=? AND expires>unixepoch()",
            [&digest],
            |r| {
                Ok(Previewed {
                    app: r.get(0)?,
                    core: r.get(1)?,
                    version: r.get(2)?,
                    from: r.get(3)?,
                    revision: r.get(4)?,
                    impact: r.get(5)?,
                })
            },
        )
        .optional()?
        .ok_or(SPENT)?;
    tx.execute("DELETE FROM change_previews WHERE digest=?", [&digest])?;
    let result = commit_change(&tx, &seen);
    if !matches!(&result, Err(Error(500.., _))) {
        tx.commit()?;
    }
    result
}

/// Grant or revoke LOC or CUS for a designer of one app.
pub fn grant(
    db: &mut Connection,
    c: &Context,
    user: &str,
    app: &str,
    layer: &str,
    allowed: bool,
) -> Result<Value> {
    dev(c)?;
    let layer = Layer::parse(layer)
        .filter(|l| matches!(l, Layer::Loc | Layer::Cus))
        .ok_or(Error(422, "layer must be LOC or CUS"))?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let designer = tx
        .query_row(
            "SELECT 1 FROM principals WHERE user=? AND app=? AND role='designer'",
            [user, app],
            |_| Ok(()),
        )
        .optional()?
        .is_some();
    if !designer {
        return Err(Error(404, "no such designer in this app"));
    }
    let sql = if allowed {
        "INSERT OR IGNORE INTO layer_grants(user,app,layer) VALUES(?,?,?)"
    } else {
        "DELETE FROM layer_grants WHERE user=? AND app=? AND layer=?"
    };
    tx.execute(sql, [user, app, layer.name()])?;
    let revision = db::load(&tx, app)?.revision;
    let action = if allowed {
        "layer.grant"
    } else {
        "layer.revoke"
    };
    let target = format!("{user}:{}", layer.name());
    audit(&tx, app, action, revision, &target)?;
    tx.commit()?;
    Ok(json!({"ok":true,"user":user,"app":app,"layer":layer.name(),"granted":allowed}))
}
