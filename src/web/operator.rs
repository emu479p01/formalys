//! Trusted offline operator commands, run against the configured database:
//! publish immutable ISV core versions, preview and apply them to one app, and
//! grant designers the LOC or CUS layer. None of this is reachable from the web.
use super::{
    Context, db,
    db::{Error, Result},
    fields,
    form::Form,
    layers::{self, Clash, Core, Layer, Stack},
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};

// The @ prefix distinguishes offline operations from any web principal.
const OPERATOR: &str = "@operator";
const DEV_ONLY: Error = Error(403, "layer changes are allowed in DEV only");

fn dev(c: &Context) -> Result<()> {
    if c.env == "DEV" {
        Ok(())
    } else {
        Err(DEV_ONLY)
    }
}

/// One successful operator action in the app's audit log.
fn audit(db: &Connection, app: &str, action: &str, revision: i64, target: &str) -> Result<()> {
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

/// What applying a core version to an app would publish.
struct Plan {
    current: Form,
    next: Form,
    from: i64,
    records: i64,
    stack: Stack,
}

/// Shared by preview and apply, inside the caller's transaction.
fn plan(db: &Connection, app: &str, name: &str, version: i64) -> Result<Plan> {
    let current = db::load(db, app)?;
    let bound = layers::load(db, app)?;
    let from = match &bound {
        Some(stack) if stack.core.core != name => {
            return Err(Error(409, "app is bound to a different core"));
        }
        Some(stack) => stack.core.version,
        None => 0,
    };
    if version <= from {
        return Err(Error(409, "app is already at this core version or newer"));
    }
    let core = layers::core(db, name, version)?.ok_or(Error(404, "unknown core version"))?;
    let stack = match bound {
        Some(mut stack) => {
            stack.core = core;
            stack
        }
        None => {
            let mut stack = Stack::new(core);
            stack.adopt(&current);
            stack
        }
    };
    let next = stack.effective(&current).map_err(|clash: Clash| {
        eprintln!("{}: {}", clash.reason, clash.detail);
        Error::from(clash)
    })?;
    let records: i64 = db.query_row("SELECT count(*) FROM records WHERE app=?", [app], |r| {
        r.get(0)
    })?;
    if records > 0 && !fields::compatible(&current, &next) {
        return Err(Error(
            409,
            "not compatible with stored records, new fields must be optional",
        ));
    }
    Ok(Plan {
        current,
        next,
        from,
        records,
        stack,
    })
}

impl Plan {
    fn report(&self, app: &str) -> Value {
        let (mut added, mut relabelled, mut options) = (Vec::new(), Vec::new(), Vec::new());
        for field in &self.next.fields {
            let Some(old) = self.current.fields.iter().find(|f| f.id == field.id) else {
                added.push(json!(field));
                continue;
            };
            if old.label != field.label {
                relabelled.push(json!({"id":field.id,"from":old.label,"to":field.label}));
            }
            let before = old.options.as_deref().unwrap_or_default();
            let new: Vec<&String> = field
                .options
                .iter()
                .flatten()
                .filter(|o| !before.contains(o))
                .collect();
            if !new.is_empty() {
                options.push(json!({"id":field.id,"options":new}));
            }
        }
        json!({"app":app,"core":self.stack.core.core,"from_version":self.from,
            "to_version":self.stack.core.version,"app_revision":self.current.revision,
            "records":self.records,"title":self.next.title,"added":added,
            "relabelled":relabelled,"options_added":options})
    }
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
