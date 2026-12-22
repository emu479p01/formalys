use super::{
    Context, change, fields,
    form::Form,
    history,
    layers::{self, Layer},
    records::FORBIDDEN,
    upgrade, views,
};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::Read,
    path::Path,
};
pub type Result<T> = std::result::Result<T, Error>;
#[derive(Debug)]
pub struct Error(pub u16, pub &'static str);
impl From<rusqlite::Error> for Error {
    fn from(_: rusqlite::Error) -> Self {
        Self(500, "storage unavailable")
    }
}
pub(super) fn random() -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| Error(500, "entropy unavailable"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}
pub(super) fn digest(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}
pub fn open(path: &Path, c: &Context, init: bool) -> Result<Connection> {
    if init {
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        opts.open(path)
            .map_err(|_| Error(400, "use a fresh database path"))?;
    }
    if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Err(Error(400, "expected regular database file"));
    }
    let mut db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=ON;")?;
    let binding = params![c.instance, c.env, c.origin];
    if init {
        let tx = db.transaction()?;
        tx.execute_batch(include_str!("schema.sql"))?;
        tx.execute("INSERT INTO web_identity VALUES(1,?,?,?)", binding)?;
        seed(&tx, "inventory")?;
        tx.commit()?;
    }
    if !db.query_row(
        "SELECT EXISTS(SELECT 1 FROM web_identity WHERE instance=? AND env=? AND origin=?)",
        binding,
        |r| r.get::<_, bool>(0),
    )? {
        return Err(Error(400, "web database identity mismatch"));
    }
    migrate(&mut db)?;
    Ok(db)
}
/// Offline: rebind the database to a new origin and sign everyone out (keys stay valid).
pub fn origin_move(conn: &mut Connection, c: &Context, new: &str) -> Result<String> {
    if new == c.origin {
        return Err(Error(400, "new origin equals the current origin"));
    }
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let moved = tx.execute(
        "UPDATE web_identity SET origin=? WHERE id=1 AND instance=? AND env=? AND origin=?",
        params![new, c.instance, c.env, c.origin],
    )?;
    if moved != 1 {
        return Err(Error(400, "web database identity mismatch"));
    }
    let revoked = tx.execute("DELETE FROM sessions", [])?;
    tx.commit()?;
    Ok(json!({"origin_from":c.origin,"origin_to":new,"sessions_revoked":revoked}).to_string())
}
/// Open an existing schema-9 or 10 web database strictly read-only. Never migrates.
pub fn open_readonly(path: &Path, c: &Context) -> Result<Connection> {
    if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Err(Error(400, "expected regular database file"));
    }
    // Check the stopped database before SQLite reads its schema. A read-only
    // connection can still create sidecars in WAL mode.
    let mut header = [0; 20];
    File::open(path)
        .and_then(|mut file| file.read_exact(&mut header))
        .map_err(|_| Error(400, "expected SQLite database file"))?;
    if &header[..16] != b"SQLite format 3\0" {
        return Err(Error(400, "expected SQLite database file"));
    }
    if header[18..20] != [1, 1] {
        return Err(Error(400, "expected offline rollback-journal database"));
    }
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut sidecar = path.as_os_str().to_os_string();
        sidecar.push(suffix);
        match std::fs::symlink_metadata(sidecar) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            _ => return Err(Error(400, "expected database without SQLite sidecars")),
        }
    }
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON;")?;
    let binding = params![c.instance, c.env, c.origin];
    if !db.query_row(
        "SELECT EXISTS(SELECT 1 FROM web_identity WHERE instance=? AND env=? AND origin=?)",
        binding,
        |r| r.get::<_, bool>(0),
    )? {
        return Err(Error(400, "web database identity mismatch"));
    }
    let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version != 9 && version != i64::from(super::WEB_SCHEMA_VERSION) {
        return Err(Error(400, "unsupported web schema version"));
    }
    Ok(db)
}
fn migrate(db: &mut Connection) -> Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let steps = [
        include_str!("migration_003.sql"),
        include_str!("migration_004.sql"),
        include_str!("migration_005.sql"),
        include_str!("migration_006.sql"),
    ];
    let version = tx.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?;
    // How many of the steps up to schema 6 are already in place.
    let applied = match version {
        0 => 0,
        3 => 1,
        4 => 2,
        5 => 3,
        6..=8 => 4,
        9 => 4,
        10 => return Ok(()),
        _ => return Err(Error(400, "unsupported web schema version")),
    };
    if version < 7 {
        for step in &steps[applied..] {
            tx.execute_batch(step)?;
        }
        upgrade::to_7(&tx)?;
    }
    if version < 8 {
        tx.execute_batch(include_str!("migration_008.sql"))?;
    }
    if version < 9 {
        tx.execute_batch(include_str!("migration_009.sql"))?;
    }
    tx.execute_batch(include_str!("migration_010.sql"))?;
    tx.commit()?;
    Ok(())
}
/// Returns whether this call created the app's starter form.
fn seed(db: &Connection, app: &str) -> Result<bool> {
    let mut form = Form::starter(app);
    if app == "inventory" {
        form.title = "Inventory".into();
    }
    fields::fill(&mut form.fields)?;
    let created = db.execute(
        "INSERT OR IGNORE INTO forms VALUES(?,?)",
        params![app, json!(form).to_string()],
    )?;
    Ok(created == 1)
}
pub fn issue(
    db: &mut Connection,
    c: &Context,
    user: &str,
    role: &str,
    app: &str,
) -> Result<String> {
    if !matches!(role, "designer" | "viewer" | "app-admin")
        || app == "system"
        || [user, app]
            .iter()
            .any(|name| formalys::validate_identifier(name).is_err())
    {
        return Err(Error(400, "invalid role, user or app"));
    }
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if c.env == "DEV" && role == "designer" && seed(&tx, app)? {
        history::snapshot(&tx, app, &load(&tx, app)?, Some(user), None)?;
    }
    let revision = load(&tx, app)?.revision;
    let key = random()?;
    tx.execute("DELETE FROM sessions WHERE user=?", [user])?;
    tx.execute("DELETE FROM import_previews WHERE user=?", [user])?;
    let admin = role == "app-admin";
    let base = if admin { "viewer" } else { role };
    tx.execute(
        "INSERT INTO principals(user,role,app,digest,app_admin) VALUES(?,?,?,?,?)
        ON CONFLICT(user) DO UPDATE SET role=excluded.role,app=excluded.app,digest=excluded.digest,
        app_admin=excluded.app_admin,editor=0",
        params![user, base, app, digest(&key), admin],
    )?;
    tx.execute(
        "DELETE FROM layer_grants WHERE user=?1 AND (app<>?2 OR ?3<>'designer')",
        params![user, app, base],
    )?;
    event(&tx, app, user, "issue", revision, true)?;
    drop_stale_link(
        &tx,
        user,
        app,
        super::sso_preflight::effective_role(base, admin, false),
    )?;
    tx.commit()?;
    Ok(key)
}
/// Deletes the user's SSO link, with an `sso.unlink` event, when its app or role snapshot no longer matches.
pub(super) fn drop_stale_link(db: &Connection, user: &str, app: &str, role: &str) -> Result<()> {
    let linked: Option<(String, String)> = db
        .query_row("SELECT app,role FROM sso_links WHERE user=?", [user], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .optional()?;
    if let Some((linked_app, linked_role)) = linked
        && (linked_app != app || linked_role != role)
    {
        db.execute("DELETE FROM sso_links WHERE user=?", [user])?;
        let at = load(db, &linked_app)?.revision;
        super::operator::audit(db, &linked_app, "sso.unlink", at, user)?;
    }
    Ok(())
}
fn event(db: &Connection, app: &str, user: &str, action: &str, rev: i64, ok: bool) -> Result<()> {
    db.execute(
        "INSERT INTO events(app,user,action,revision,ok) VALUES(?,?,?,?,?)",
        params![app, user, action, rev, ok],
    )?;
    Ok(())
}
fn has_records(db: &Connection, app: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM records WHERE app=?)",
        [app],
        |r| r.get(0),
    )?)
}
/// Whether `next` may replace `current`: anything while the app has no records,
/// otherwise only a compatible change. Records are keyed by field ID, so none is
/// rewritten. The caller owns the transaction.
fn evolves(db: &Connection, app: &str, current: &Form, next: &Form) -> Result<bool> {
    Ok(
        next.fields == current.fields
            || !has_records(db, app)?
            || fields::compatible(current, next),
    )
}
const LOCKED: Error = Error(409, "fields locked while records exist");
/// Publish the next revision and keep its snapshot. The caller owns the transaction.
pub(super) fn publish(
    db: &Connection,
    app: &str,
    user: &str,
    mut form: Form,
    restored_from: Option<i64>,
) -> Result<Form> {
    form.revision += 1;
    db.execute(
        "UPDATE forms SET body=? WHERE app=?",
        params![json!(form).to_string(), app],
    )?;
    history::snapshot(db, app, &form, Some(user), restored_from)?;
    Ok(form)
}
/// Minimal metadata from the published form: revision and string field ID order
/// only, queried via SQLite JSON functions so higher-layer field properties,
/// scalar entries, or non-string/out-of-range IDs are never deserialized into
/// Rust values.
fn load_revision_and_order(db: &Connection, app: &str) -> Result<(i64, Vec<String>)> {
    let revision: Option<i64> = db
        .query_row(
            "SELECT CASE WHEN json_type(body, '$.revision') = 'integer'
                          AND typeof(json_extract(body, '$.revision')) = 'integer'
             THEN json_extract(body, '$.revision') END
             FROM forms WHERE app=?",
            [app],
            |r| r.get(0),
        )
        .optional()?
        .ok_or(Error(404, "unknown app"))?;
    let revision = revision.ok_or(Error(500, "invalid stored form"))?;
    let fields_is_array: bool = db.query_row(
        "SELECT json_type(body, '$.fields') = 'array' FROM forms WHERE app=?",
        [app],
        |r| r.get(0),
    )?;
    if !fields_is_array {
        return Err(Error(500, "invalid stored form"));
    }
    let mut stmt = db.prepare(
        "SELECT CASE WHEN type = 'object'
             THEN CASE WHEN json_type(value, '$.id') = 'text'
                  THEN json_extract(value, '$.id') END
             END
         FROM forms, json_each(forms.body, '$.fields')
         WHERE forms.app=?
         ORDER BY CAST(key AS INTEGER)",
    )?;
    let ids = stmt
        .query_map([app], |r| r.get::<_, Option<String>>(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?
        .into_iter()
        .flatten()
        .collect();
    Ok((revision, ids))
}
pub(super) fn load(db: &Connection, app: &str) -> Result<Form> {
    let body: String = db
        .query_row("SELECT body FROM forms WHERE app=?", [app], |r| r.get(0))
        .optional()?
        .ok_or(Error(404, "unknown app"))?;
    serde_json::from_str::<Form>(&body)
        .ok()
        .filter(|form| form.fields.iter().all(|f| f.id.is_some()))
        .ok_or(Error(500, "invalid stored form"))
}
const DENIED: Error = Error(401, "sign in required");
pub fn login(db: &mut Connection, key: &str) -> Result<String> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let (user, app): (String, String) = tx
        .query_row(
            "SELECT user,app FROM principals WHERE digest=?",
            [digest(key)],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
        .ok_or(DENIED)?;
    let token = random()?;
    tx.execute("DELETE FROM sessions WHERE expires<=unixepoch()", [])?;
    tx.execute(
        "DELETE FROM sessions WHERE rowid IN (
        SELECT rowid FROM sessions WHERE user=? ORDER BY rowid DESC LIMIT -1 OFFSET 7)",
        [&user],
    )?;
    if tx.query_row("SELECT count(*) FROM sessions", [], |r| r.get::<_, i64>(0))? >= 256 {
        return Err(Error(429, "session capacity reached"));
    }
    tx.execute(
        "INSERT INTO sessions VALUES(?,?,unixepoch()+1800)",
        params![digest(&token), user],
    )?;
    event(&tx, &app, &user, "login", load(&tx, &app)?.revision, true)?;
    tx.commit()?;
    Ok(token)
}
pub enum Action {
    Data(super::records::Request),
    Read,
    Save(Vec<u8>),
    SaveWithFieldIds(Vec<u8>),
    /// The form as seen up to one layer of a layered app.
    ReadLayer(Layer),
    SaveLayer(Layer, Vec<u8>),
    /// A designer's read-only look at versions of the app's own core.
    CoreReview(Vec<u8>),
    /// A designer's read-only look at one field's layer history.
    FieldProvenance(super::provenance::Query),
    /// A designer's read-only inventory of saved local label overrides.
    LayerLabelOverrides(super::provenance::LayerQuery),
    /// The current session's read-only access summary.
    MyAccess,
    /// The current session's expiry and count of other unexpired sessions.
    MySessions,
    /// Revoke every other unexpired session for the current account.
    SignOutOtherSessions(Vec<u8>),
    History(history::Query),
    Restore(Vec<u8>),
    Audit,
    Logout,
}
/// Session capabilities shared by `scoped` enforcement and `GET /api/my-access`.
struct Capabilities {
    designer_edit: bool,
    designer_history: bool,
    record_write: bool,
    app_admin_view: bool,
    app_admin_manage: bool,
    effective_editor: bool,
    display_role: String,
    dev: bool,
    admin: bool,
}
impl Capabilities {
    fn for_session(role: &str, admin: bool, editor: bool, env: &str) -> Self {
        let dev = env == "DEV";
        let designer_edit = role == "designer" && dev;
        Self {
            designer_edit,
            designer_history: role == "designer",
            record_write: dev && !admin && (designer_edit || editor),
            app_admin_view: admin,
            app_admin_manage: admin && dev,
            effective_editor: !admin && role == "viewer" && editor,
            display_role: if admin {
                "app-admin".into()
            } else {
                role.into()
            },
            dev,
            admin,
        }
    }
}
/// Per-layer editing rows for a bound app. Dormant grants stay hidden because
/// `layers::editable` returns none unless `designer_edit` is true.
fn layer_access(caps: &Capabilities, allowed: &[Layer]) -> Value {
    json!(
        Layer::ALL
            .into_iter()
            .map(|layer| {
                let (editable, reason) = match layer {
                    Layer::Isv => (false, "operator_only"),
                    Layer::Dev if caps.designer_edit => (true, "designer_dev"),
                    Layer::Loc | Layer::Cus if caps.designer_edit && allowed.contains(&layer) => {
                        (true, "granted")
                    }
                    Layer::Loc | Layer::Cus if caps.designer_edit => (false, "no_grant"),
                    _ if caps.designer_history => (false, "read_only_env"),
                    _ => (false, "not_designer"),
                };
                json!({"layer": layer.name(), "editable": editable, "reason": reason})
            })
            .collect::<Vec<_>>()
    )
}
/// Read-only session access. Touches principals (already resolved), bindings
/// and layer grants; never deserializes `forms.body` and never writes.
fn my_access(
    tx: &rusqlite::Connection,
    c: &Context,
    user: &str,
    app: &str,
    caps: &Capabilities,
) -> Result<Value> {
    let bound = layers::binding(tx, app)?;
    let linked: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sso_links WHERE user=?)",
        [user],
        |r| r.get(0),
    )?;
    let (layered, core, layers) = match bound {
        None => (false, Value::Null, json!([])),
        Some((name, version)) => {
            let allowed = layers::editable(tx, app, user, caps.designer_edit)?;
            (
                true,
                json!({"name": name, "version": version}),
                layer_access(caps, &allowed),
            )
        }
    };
    Ok(json!({
        "user": user,
        "app": app,
        "instance": c.instance,
        "env": c.env,
        "role": caps.display_role,
        "editor": caps.effective_editor,
        "app_admin": caps.admin,
        "access": {
            "designer_edit": caps.designer_edit,
            "designer_history": caps.designer_history,
            "record_write": caps.record_write,
            "app_admin_view": caps.app_admin_view,
            "app_admin_manage": caps.app_admin_manage,
            "sso_linked": linked,
        },
        "layered": layered,
        "core": core,
        "layers": layers,
    }))
}
const CONFIRM_REQUIRED: Error = Error(422, "confirmation required");
struct ConfirmOnly;
impl<'de> serde::Deserialize<'de> for ConfirmOnly {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        struct ConfirmVisitor;
        impl<'de> serde::de::Visitor<'de> for ConfirmVisitor {
            type Value = ConfirmOnly;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a JSON object {\"confirm\": true}")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                let mut confirm: Option<bool> = None;
                while let Some(key) = map.next_key::<String>()? {
                    if key != "confirm" {
                        return Err(serde::de::Error::unknown_field(&key, &["confirm"]));
                    }
                    if confirm.is_some() {
                        return Err(serde::de::Error::duplicate_field("confirm"));
                    }
                    confirm = Some(map.next_value::<bool>()?);
                }
                if confirm == Some(true) {
                    Ok(ConfirmOnly)
                } else {
                    Err(serde::de::Error::custom("confirmation required"))
                }
            }
        }
        deserializer.deserialize_map(ConfirmVisitor)
    }
}
fn parse_confirm_object(bytes: &[u8]) -> Result<()> {
    serde_json::from_slice::<ConfirmOnly>(bytes)
        .map(|_| ())
        .map_err(|_| CONFIRM_REQUIRED)
}
fn other_active_sessions(
    tx: &Connection,
    user: &str,
    current_digest: &[u8],
    now: i64,
) -> Result<i64> {
    Ok(tx.query_row(
        "SELECT count(*) FROM sessions WHERE user=?1 AND digest<>?2 AND expires>?3",
        params![user, current_digest, now],
        |r| r.get(0),
    )?)
}
/// Read-only session expiry. Uses the transaction's single `now`, writes
/// nothing, and never deserializes `forms.body`.
fn my_sessions(
    tx: &Connection,
    user: &str,
    current_digest: &[u8],
    expires: i64,
    now: i64,
) -> Result<Value> {
    let others = other_active_sessions(tx, user, current_digest, now)?;
    Ok(json!({
        "expires_at": expires,
        "expires_in_seconds": (expires - now).max(0),
        "other_active_sessions": others,
    }))
}
/// Revoke other unexpired sessions for `user` and write one audit row.
/// The current session, other accounts, and the login key stay unchanged.
fn sign_out_other_sessions(
    tx: &Connection,
    user: &str,
    app: &str,
    current_digest: &[u8],
    expires: i64,
    now: i64,
    bytes: &[u8],
) -> Result<Value> {
    parse_confirm_object(bytes)?;
    let revoked = tx.execute(
        "DELETE FROM sessions WHERE user=?1 AND digest<>?2 AND expires>?3",
        params![user, current_digest, now],
    )?;
    let revision = load_revision_and_order(tx, app)?.0;
    tx.execute(
        "INSERT INTO events(app,user,action,revision,ok,target) VALUES(?,?,'sessions.revoke_others',?,1,NULL)",
        params![app, user, revision],
    )?;
    Ok(json!({
        "ok": true,
        "revoked": revoked,
        "expires_at": expires,
        "expires_in_seconds": (expires - now).max(0),
        "other_active_sessions": 0,
    }))
}
/// Audit a form save; a layer save names its layer.
fn saved(
    db: &Connection,
    app: &str,
    user: &str,
    revision: i64,
    ok: bool,
    layer: Option<Layer>,
) -> Result<()> {
    let action = if layer.is_some() {
        "layer.save"
    } else {
        "save"
    };
    db.execute(
        "INSERT INTO events(app,user,action,revision,ok,target) VALUES(?,?,?,?,?,?)",
        params![app, user, action, revision, ok, layer.map(Layer::name)],
    )?;
    Ok(())
}
#[cfg(test)]
fn dispatch(db: &mut Connection, c: &Context, token: &str, action: Action) -> Result<Value> {
    scoped(db, c, token, action, None, None)
}

struct Session {
    user: String,
    role: String,
    app: String,
    admin: bool,
    editor: bool,
    expires: i64,
}

fn live_session(db: &Connection, digest: &[u8], now: i64) -> Result<Session> {
    db.query_row(
        "SELECT p.user,p.role,p.app,p.app_admin,p.editor,s.expires FROM principals p JOIN sessions s
         ON p.user=s.user WHERE s.digest=?1 AND s.expires>?2",
        params![digest, now],
        |r| {
            Ok(Session {
                user: r.get(0)?,
                role: r.get(1)?,
                app: r.get(2)?,
                admin: r.get(3)?,
                editor: r.get(4)?,
                expires: r.get(5)?,
            })
        },
    )
    .optional()?
    .ok_or(DENIED)
}

pub(super) fn update_actor(db: &Connection, token: &str) -> Result<(String, String)> {
    let now = db.query_row("SELECT unixepoch()", [], |r| r.get(0))?;
    let Session { user, app, .. } = live_session(db, &digest(token), now)?;
    Ok((user, app))
}

pub fn scoped(
    db: &mut Connection,
    c: &Context,
    token: &str,
    action: Action,
    expected: Option<&str>,
    expected_revision: Option<i64>,
) -> Result<Value> {
    // Lock before resolving membership so key rotation and saves are serialized.
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let now: i64 = tx.query_row("SELECT unixepoch()", [], |r| r.get(0))?;
    let current_digest = digest(token);
    let Session {
        user,
        role,
        app,
        admin,
        editor,
        expires,
    } = live_session(&tx, &current_digest, now)?;
    if expected.is_some_and(|scope| scope != format!("{user}/{app}")) {
        return Err(Error(412, "session changed"));
    }
    let caps = Capabilities::for_session(&role, admin, editor, &c.env);
    let editable = caps.designer_edit;
    if matches!(action, Action::MyAccess) {
        // Session-scoped inspection: ignore form revision, write nothing, and
        // do not deserialize `forms.body`.
        let reply = my_access(&tx, c, &user, &app, &caps)?;
        tx.commit()?;
        return Ok(reply);
    }
    if matches!(action, Action::MySessions) {
        // Session-scoped read: ignore form revision, write nothing, and do not
        // deserialize `forms.body`.
        let reply = my_sessions(&tx, &user, &current_digest, expires, now)?;
        tx.commit()?;
        return Ok(reply);
    }
    if let Action::SignOutOtherSessions(bytes) = &action {
        // Session-scoped write: ignore form revision and do not deserialize
        // `forms.body`. Body validation happens before any mutation.
        let reply =
            sign_out_other_sessions(&tx, &user, &app, &current_digest, expires, now, bytes)?;
        tx.commit()?;
        return Ok(reply);
    }
    if let Action::LayerLabelOverrides(query) = action {
        // Same designer-only, write-nothing rules as field provenance. Only
        // reads revision/order metadata and overlays at or below `query.layer`.
        if !caps.designer_history {
            return Err(FORBIDDEN);
        }
        let (revision, order) = load_revision_and_order(&tx, &app)?;
        if expected_revision.is_some_and(|expected_rev| expected_rev != revision) {
            return Err(super::provenance::OVERRIDES_STALE);
        }
        return super::provenance::overrides(&tx, &app, revision, &order, &query);
    }
    let mut form = load(&tx, &app)?;
    if matches!(action, Action::Data(_))
        && expected_revision.is_some_and(|revision| revision != form.revision)
    {
        return Err(Error(409, "form changed, reload before using records"));
    }
    let reply = match action {
        Action::Data(request) => {
            let access = super::records::Access {
                app: &app,
                user: &user,
                design: caps.designer_edit,
                dev: caps.dev,
                admin: caps.app_admin_view,
                write: caps.record_write,
            };
            let result = access.run(&tx, &form, request);
            if !matches!(&result, Err(Error(500.., _))) {
                tx.commit()?;
            }
            return result;
        }
        Action::CoreReview(bytes) => {
            if !editable {
                return Err(FORBIDDEN);
            }
            change::review(&tx, &app, &bytes)?
        }
        Action::FieldProvenance(query) => {
            // Like history, open to designers where the form is read-only. It
            // writes nothing, not even an audit event for a refusal.
            if !caps.designer_history {
                return Err(FORBIDDEN);
            }
            if expected_revision.is_some_and(|revision| revision != form.revision) {
                return Err(super::provenance::STALE);
            }
            super::provenance::read(&tx, &app, &form, &query)?
        }
        Action::LayerLabelOverrides(_) => unreachable!("handled before full form load"),
        Action::MyAccess => unreachable!("handled before full form load"),
        Action::MySessions => unreachable!("handled before full form load"),
        Action::SignOutOtherSessions(_) => unreachable!("handled before full form load"),
        Action::History(query) => {
            // Reading history stays available to designers where the form is read-only.
            if !caps.designer_history {
                event(&tx, &app, &user, "form.history", form.revision, false)?;
                tx.commit()?;
                return Err(FORBIDDEN);
            }
            history::read(&tx, &app, query)?
        }
        Action::Restore(bytes) => {
            let request = history::Restore::parse(&bytes);
            let source = request.as_ref().map(|r| r.source.to_string());
            let result = match request {
                _ if !editable => Err(FORBIDDEN),
                _ if layers::load(&tx, &app)?.is_some() => Err(layers::NO_RESTORE),
                None => Err(Error(422, "expected revision and source")),
                Some(r) => history::restored(&tx, &app, &form, &r).and_then(|next| {
                    if !evolves(&tx, &app, &form, &next)? {
                        return Err(LOCKED);
                    }
                    publish(&tx, &app, &user, next, Some(r.source))
                }),
            };
            // Commit domain denials, but roll back storage and audit failures.
            if matches!(&result, Err(Error(500.., _))) {
                return result.map(|_| Value::Null);
            }
            let revision = result.as_ref().map_or(form.revision, |f| f.revision);
            tx.execute(
                "INSERT INTO events(app,user,action,revision,ok,target)
                VALUES(?,?,'form.restore',?,?,?)",
                params![app, user, revision, result.is_ok(), source],
            )?;
            tx.commit()?;
            return result.map(|f| json!({"ok":true,"revision":f.revision}));
        }
        Action::Logout => {
            tx.execute("DELETE FROM sessions WHERE digest=?", [digest(token)])?;
            event(&tx, &app, &user, "logout", form.revision, true)?;
            json!({"ok":true})
        }
        Action::Audit => {
            let mut stmt=tx.prepare("SELECT at,user,action,revision,ok,target FROM events WHERE app=? ORDER BY id DESC LIMIT 50")?;
            let events=stmt.query_map([&app],|r|Ok(json!({"at":r.get::<_,i64>(0)?,"user":r.get::<_,String>(1)?,"action":r.get::<_,String>(2)?,"revision":r.get::<_,i64>(3)?,"ok":r.get::<_,bool>(4)?,"target":r.get::<_,Option<String>>(5)?})))?.collect::<rusqlite::Result<Vec<_>>>()?;
            json!({"events":events})
        }
        Action::Read
        | Action::Save(_)
        | Action::SaveWithFieldIds(_)
        | Action::ReadLayer(_)
        | Action::SaveLayer(..) => {
            let mut stack = layers::load(&tx, &app)?;
            let mut through = None;
            let save = match action {
                Action::Save(bytes) => Some((bytes, false, None)),
                Action::SaveWithFieldIds(bytes) => Some((bytes, true, None)),
                Action::SaveLayer(layer, bytes) => Some((bytes, true, Some(layer))),
                Action::ReadLayer(layer) => {
                    through = Some(layer);
                    None
                }
                _ => None,
            };
            if let Some((bytes, explicit_ids, layer)) = save {
                let allowed = match layer {
                    Some(layer) => layers::editable(&tx, &app, &user, editable)?.contains(&layer),
                    None => editable,
                };
                let mut inherit_labels = Vec::new();
                let parsed = if layer.is_some() {
                    serde_json::from_slice::<layers::LayerSave>(&bytes).map(|save| {
                        inherit_labels = save.inherit_labels;
                        Form {
                            revision: save.revision,
                            title: save.title,
                            fields: save.fields,
                        }
                    })
                } else {
                    serde_json::from_slice::<Form>(&bytes)
                };
                let valid = |f: &Form| {
                    if layer.is_some() && !inherit_labels.is_empty() {
                        f.valid_with_inherit_labels(&inherit_labels)
                    } else {
                        f.valid()
                    }
                };
                let proposed = match parsed {
                    _ if !allowed => Err(Error(403, "read-only form")),
                    _ if layer.is_none() && stack.is_some() => Err(layers::LAYERED),
                    _ if layer.is_some() && stack.is_none() => Err(layers::NOT_LAYERED),
                    Ok(f) if valid(&f) && f.revision == form.revision => Ok(f),
                    Ok(f) if valid(&f) => Err(Error(409, "form changed, reload before saving")),
                    _ => Err(Error(422, "check title, labels and field types")),
                };
                let accepted = proposed.and_then(|f| {
                    let next = match (&mut stack, layer) {
                        (Some(stack), Some(layer)) => {
                            stack.edit(&form, layer, f, &inherit_labels)?
                        }
                        _ => {
                            let records = has_records(&tx, &app)?;
                            let viewed = views::referenced(&tx, &app)?.into_keys().collect();
                            fields::identify(&form, f, explicit_ids, records, &viewed, LOCKED)?
                        }
                    };
                    if evolves(&tx, &app, &form, &next)? {
                        Ok(next)
                    } else {
                        Err(LOCKED)
                    }
                });
                match accepted {
                    Ok(f) => {
                        form = publish(&tx, &app, &user, f, None)?;
                        if let Some(stack) = &stack {
                            stack.store(&tx, &app)?;
                        }
                        saved(&tx, &app, &user, form.revision, true, layer)?;
                        if let Some(layer) = layer
                            && !inherit_labels.is_empty()
                        {
                            through = Some(layer);
                        }
                    }
                    Err(e @ Error(500.., _)) => return Err(e),
                    Err(e) => {
                        saved(&tx, &app, &user, form.revision, false, layer)?;
                        tx.commit()?;
                        return Err(e);
                    }
                }
            }
            let mut v = json!(form);
            v["app"] = json!(app);
            v["user"] = json!(user);
            v["editable"] = json!(caps.designer_edit);
            v["is_admin"] = json!(caps.app_admin_view);
            v["can_write"] = json!(caps.record_write);
            match &stack {
                Some(stack) => {
                    let view = stack.view(through.unwrap_or(Layer::Cus), &form)?;
                    let allowed = layers::editable(&tx, &app, &user, editable)?;
                    v["layers"] = stack.describe(&view, &allowed);
                    // Only designers may read a field's layer history.
                    v["layers"]["history"] = json!(role == "designer");
                    v["title"] = json!(view.title);
                    v["fields"] = json!(view.fields);
                }
                None if through.is_some() => return Err(layers::NOT_LAYERED),
                None => {}
            }
            v
        }
    };
    tx.commit()?;
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn setup() -> (Connection, Context, String) {
        let c = Context {
            env: "DEV".into(),
            origin: "https://demo.test:8443".into(),
            instance: "demo".into(),
        };
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("schema.sql")).unwrap();
        migrate(&mut db).unwrap();
        let key = issue(&mut db, &c, "alice", "designer", "inventory").unwrap();
        let token = login(&mut db, &key).unwrap();
        (db, c, token)
    }
    #[test]
    fn expiry_and_rotation_revoke_access() {
        let (mut db, c, t) = setup();
        db.execute("UPDATE sessions SET expires=unixepoch()", [])
            .unwrap();
        assert_eq!(dispatch(&mut db, &c, &t, Action::Read).unwrap_err().0, 401);
        let key = issue(&mut db, &c, "alice", "viewer", "inventory").unwrap();
        let s = login(&mut db, &key).unwrap();
        issue(&mut db, &c, "alice", "designer", "inventory").unwrap();
        assert_eq!(login(&mut db, &key).unwrap_err().0, 401);
        assert_eq!(dispatch(&mut db, &c, &s, Action::Read).unwrap_err().0, 401);
    }
    #[test]
    fn failed_audit_aborts_save() {
        let (mut db, c, t) = setup();
        db.execute_batch(
            "CREATE TRIGGER no_log BEFORE INSERT ON events BEGIN SELECT RAISE(ABORT,'fail'); END;",
        )
        .unwrap();
        let bytes = serde_json::to_vec(&Form::starter("changed")).unwrap();
        assert_eq!(
            dispatch(&mut db, &c, &t, Action::Save(bytes))
                .unwrap_err()
                .0,
            500
        );
        assert_eq!(load(&db, "inventory").unwrap().revision, 1);
    }
    #[test]
    fn role_and_app_come_only_from_session() {
        let (mut db, c, t) = setup();
        let key = issue(&mut db, &c, "bob", "designer", "orders").unwrap();
        let other = login(&mut db, &key).unwrap();
        let mut payload = json!(Form::starter("changed"));
        payload["app"] = json!("orders");
        assert_eq!(
            dispatch(
                &mut db,
                &c,
                &t,
                Action::Save(payload.to_string().into_bytes())
            )
            .unwrap_err()
            .0,
            422
        );
        let events = dispatch(&mut db, &c, &other, Action::Audit).unwrap();
        assert!(!events.to_string().contains("alice"));
        assert_eq!(
            dispatch(&mut db, &c, &other, Action::Read).unwrap()["app"],
            "orders"
        );
    }

    #[test]
    fn session_limit_and_stale_tab_scope() {
        let (mut db, c, _) = setup();
        let key = issue(&mut db, &c, "alice", "designer", "inventory").unwrap();
        let oldest = login(&mut db, &key).unwrap();
        for _ in 0..7 {
            login(&mut db, &key).unwrap();
        }
        let latest = login(&mut db, &key).unwrap();
        assert_eq!(
            dispatch(&mut db, &c, &oldest, Action::Read).unwrap_err().0,
            401
        );
        assert_eq!(
            scoped(&mut db, &c, &latest, Action::Read, Some("bob/orders"), None)
                .unwrap_err()
                .0,
            412
        );
        assert!(
            scoped(
                &mut db,
                &c,
                &latest,
                Action::Read,
                Some("alice/inventory"),
                None
            )
            .is_ok()
        );
    }

    use super::super::records::Request as Data;
    fn mutation(v: Value) -> Action {
        Action::Data(Data::Change(v.to_string().into_bytes()))
    }
    fn grant(user: &str, editor: bool) -> Action {
        Action::Data(Data::Grant(
            json!({"user":user,"editor":editor})
                .to_string()
                .into_bytes(),
        ))
    }
    fn manage(v: Value) -> Action {
        Action::Data(Data::Manage(v.to_string().into_bytes()))
    }
    fn session(db: &mut Connection, c: &Context, user: &str, role: &str, app: &str) -> String {
        let key = issue(db, c, user, role, app).unwrap();
        login(db, &key).unwrap()
    }
    #[test]
    fn record_scope_conflicts_and_redaction() {
        let (mut db, c, t) = setup();
        let other = session(&mut db, &c, "other", "designer", "other");
        let create = |v: Value| mutation(json!({"op":"create","revision":1,"values":[v]}));
        for value in [json!(null), json!("  "), json!(3), json!("x".repeat(501))] {
            assert_eq!(dispatch(&mut db, &c, &t, create(value)).unwrap_err().0, 422);
        }
        let id = dispatch(&mut db, &c, &t, create(json!("private"))).unwrap()["id"].clone();
        let update = || {
            mutation(json!({"op":"update","revision":1,"id":id,"version":1,"values":["changed"]}))
        };
        assert_eq!(dispatch(&mut db, &c, &other, update()).unwrap_err().0, 404);
        assert_eq!(dispatch(&mut db, &c, &t, update()).unwrap()["version"], 2);
        assert_eq!(dispatch(&mut db, &c, &t, update()).unwrap_err().0, 409);
        let log = dispatch(&mut db, &c, &t, Action::Audit)
            .unwrap()
            .to_string();
        assert!(!log.contains("private") && !log.contains("changed"));
    }
    #[test]
    fn editor_grant_and_revoke_drop_a_stale_sso_link() {
        let (mut db, c, _t) = setup();
        let admin = session(&mut db, &c, "boss", "app-admin", "inventory");
        issue(&mut db, &c, "bob", "viewer", "inventory").unwrap();
        let link = |db: &Connection, role: &str| {
            db.execute("DELETE FROM sso_links", []).unwrap();
            db.execute(
                "INSERT INTO sso_links(user,issuer,subject,app,role) VALUES('bob','https://i.test','s','inventory',?)",
                [role],
            )
            .unwrap();
        };
        let count =
            |db: &Connection, sql: &str| -> i64 { db.query_row(sql, [], |r| r.get(0)).unwrap() };
        let links = "SELECT count(*) FROM sso_links";
        let unlinks = "SELECT count(*) FROM events WHERE action='sso.unlink' AND target='bob' AND app='inventory'";
        link(&db, "viewer");
        dispatch(&mut db, &c, &admin, grant("bob", true)).unwrap();
        assert_eq!((count(&db, links), count(&db, unlinks)), (0, 1));
        link(&db, "editor");
        dispatch(&mut db, &c, &admin, grant("bob", true)).unwrap();
        assert_eq!((count(&db, links), count(&db, unlinks)), (1, 1));
        dispatch(&mut db, &c, &admin, grant("bob", false)).unwrap();
        assert_eq!((count(&db, links), count(&db, unlinks)), (0, 2));
        link(&db, "viewer");
        dispatch(&mut db, &c, &admin, grant("bob", false)).unwrap();
        assert_eq!((count(&db, links), count(&db, unlinks)), (1, 2));
    }
    #[test]
    fn grants_recheck_existing_sessions_and_protect_admins() {
        let (mut db, c, t) = setup();
        let admin = session(&mut db, &c, "boss", "app-admin", "inventory");
        let viewer = session(&mut db, &c, "bob", "viewer", "inventory");
        let create = || mutation(json!({"op":"create","revision":1,"values":["Sample"]}));
        for (token, who) in [(&t, "bob"), (&admin, "boss"), (&admin, "alice")] {
            assert_eq!(
                dispatch(&mut db, &c, token, grant(who, true))
                    .unwrap_err()
                    .0,
                403
            );
        }
        assert_eq!(dispatch(&mut db, &c, &admin, create()).unwrap_err().0, 403);
        dispatch(&mut db, &c, &admin, grant("bob", true)).unwrap();
        dispatch(&mut db, &c, &viewer, create()).unwrap();
        dispatch(&mut db, &c, &admin, grant("bob", false)).unwrap();
        assert_eq!(dispatch(&mut db, &c, &viewer, create()).unwrap_err().0, 403);
    }
    #[test]
    fn audit_failure_rolls_back_records_and_membership() {
        let (mut db, c, t) = setup();
        let admin = session(&mut db, &c, "boss", "app-admin", "inventory");
        let viewer = session(&mut db, &c, "bob", "viewer", "inventory");
        db.execute_batch(
            "CREATE TRIGGER no_log BEFORE INSERT ON events BEGIN SELECT RAISE(ABORT,'fail'); END;",
        )
        .unwrap();
        let create = mutation(json!({"op":"create","revision":1,"values":["Sample"]}));
        assert_eq!(dispatch(&mut db, &c, &t, create).unwrap_err().0, 500);
        assert_eq!(
            dispatch(&mut db, &c, &admin, grant("bob", true))
                .unwrap_err()
                .0,
            500
        );
        let data = dispatch(
            &mut db,
            &c,
            &viewer,
            Action::Data(Data::List(Default::default())),
        )
        .unwrap();
        assert_eq!(data["total"], 0);
        assert_eq!(data["can_write"], false);
    }

    fn call(db: &mut Connection, c: &Context, token: &str, request: Data) -> Result<Value> {
        dispatch(db, c, token, Action::Data(request))
    }
    fn change(db: &mut Connection, c: &Context, token: &str, v: Value) -> Result<Value> {
        dispatch(db, c, token, mutation(v))
    }
    fn import(db: &mut Connection, c: &Context, token: &str, v: &Value) -> Result<Value> {
        call(db, c, token, Data::Import(v.to_string().into_bytes()))
    }
    fn export(db: &mut Connection, c: &Context, token: &str) -> Result<Value> {
        call(db, c, token, Data::Export)
    }
    fn total(db: &Connection, app: &str) -> i64 {
        db.query_row("SELECT count(*) FROM records WHERE app=?", [app], |r| {
            r.get(0)
        })
        .unwrap()
    }
    /// Replace the starter form with name, optional parent reference and optional choice.
    fn linked_form(db: &mut Connection, c: &Context, token: &str) {
        let form = json!({"revision":1,"title":"Inventory","fields":[
            {"label":"Name","kind":"text","required":true},
            {"label":"Parent","kind":"reference","required":false},
            {"label":"Colour","kind":"choice","required":false,"options":["Red","Blue"]}]});
        let saved = dispatch(db, c, token, Action::Save(form.to_string().into_bytes())).unwrap();
        assert_eq!(saved["revision"], 2);
        assert_eq!(saved["fields"][2]["options"], json!(["Red", "Blue"]));
        assert!(saved["fields"][0].get("options").is_none());
    }
    fn row(name: &str, parent: Value) -> Value {
        json!({"op":"create","revision":2,"values":[name,parent,"Red"]})
    }

    #[test]
    fn references_stay_inside_the_app_and_block_deletes() {
        let (mut db, c, t) = setup();
        let other = session(&mut db, &c, "other", "designer", "other");
        let foreign = change(
            &mut db,
            &c,
            &other,
            json!({"op":"create","revision":1,"values":["x"]}),
        )
        .unwrap()["id"]
            .clone();
        linked_form(&mut db, &c, &t);
        for bad in [foreign, json!(999), json!(0), json!("1")] {
            assert_eq!(change(&mut db, &c, &t, row("bad", bad)).unwrap_err().0, 422);
        }
        let parent = change(&mut db, &c, &t, row("parent", json!(null))).unwrap()["id"].clone();
        let child = change(&mut db, &c, &t, row("child", parent.clone())).unwrap()["id"].clone();
        let update = |parent: Value| json!({"op":"update","revision":2,"id":child,"version":1,"values":["child",parent,null]});
        assert_eq!(
            change(&mut db, &c, &t, update(json!(999))).unwrap_err().0,
            422
        );
        let delete = |id: &Value, version: i64| json!({"op":"delete","revision":2,"id":id,"version":version});
        assert_eq!(
            change(&mut db, &c, &t, delete(&parent, 1)).unwrap_err().0,
            409
        );
        // A self reference does not keep a record alive.
        change(&mut db, &c, &t, update(child.clone())).unwrap();
        change(&mut db, &c, &t, delete(&child, 2)).unwrap();
        change(&mut db, &c, &t, delete(&parent, 1)).unwrap();
        assert_eq!(total(&db, "inventory"), 0);
    }

    #[test]
    fn import_appends_with_remapped_references_exactly_once() {
        let (mut db, c, t) = setup();
        linked_form(&mut db, &c, &t);
        let first = change(&mut db, &c, &t, row("a", json!(null))).unwrap()["id"].clone();
        let second = change(&mut db, &c, &t, row("b", first.clone())).unwrap()["id"].clone();
        // A forward reference: the first row points at the second.
        change(
            &mut db,
            &c,
            &t,
            json!({"op":"update","revision":2,"id":first,"version":1,"values":["a",second,null]}),
        )
        .unwrap();
        let package = export(&mut db, &c, &t).unwrap();
        assert_eq!(package["format"], "formalys.records.v1");
        assert_eq!(package["app"], "inventory");
        assert_eq!(package["rows"][0]["id"], first);
        assert_eq!(package.as_object().unwrap().len(), 4);

        let preview = import(&mut db, &c, &t, &json!({"package":package})).unwrap();
        assert_eq!(preview["count"], 2);
        assert_eq!(total(&db, "inventory"), 2);
        let commit = json!({"package":package,"token":preview["token"]});
        assert_eq!(import(&mut db, &c, &t, &commit).unwrap()["count"], 2);
        assert_eq!(import(&mut db, &c, &t, &commit).unwrap_err().0, 409);

        let rows = export(&mut db, &c, &t).unwrap()["rows"].clone();
        assert_eq!(rows.as_array().unwrap().len(), 4);
        assert_eq!(rows[2]["values"][1], rows[3]["id"]);
        assert_eq!(rows[3]["values"][1], rows[2]["id"]);
        assert_eq!(rows[0]["values"][1], second);
        let log = dispatch(&mut db, &c, &t, Action::Audit)
            .unwrap()
            .to_string();
        assert!(log.contains("import.preview") && log.contains("record.import"));
        assert!(!log.contains("Red"));
    }

    #[test]
    fn import_preview_is_bound_to_actor_app_package_and_revision() {
        let (mut db, c, t) = setup();
        let other = session(&mut db, &c, "other", "designer", "other");
        let peer = session(&mut db, &c, "peer", "designer", "inventory");
        linked_form(&mut db, &c, &t);
        change(&mut db, &c, &t, row("a", json!(null))).unwrap();
        let package = export(&mut db, &c, &t).unwrap();
        let ask = json!({"package":package});
        let token = import(&mut db, &c, &t, &ask).unwrap()["token"].clone();
        let commit = json!({"package":package,"token":token});

        assert_eq!(import(&mut db, &c, &peer, &commit).unwrap_err().0, 409);
        assert_eq!(import(&mut db, &c, &other, &commit).unwrap_err().0, 409);
        assert_eq!(import(&mut db, &c, &other, &ask).unwrap_err().0, 422);
        let mut changed = commit.clone();
        changed["package"]["rows"][0]["values"][0] = json!("z");
        assert_eq!(import(&mut db, &c, &t, &changed).unwrap_err().0, 409);

        // Saving the form, even without field changes, makes the preview stale.
        let mut form = dispatch(&mut db, &c, &t, Action::Read).unwrap();
        for key in ["app", "user", "editable", "is_admin", "can_write"] {
            form.as_object_mut().unwrap().remove(key);
        }
        dispatch(&mut db, &c, &t, Action::Save(form.to_string().into_bytes())).unwrap();
        assert_eq!(import(&mut db, &c, &t, &commit).unwrap_err().0, 409);

        let token = import(&mut db, &c, &t, &ask).unwrap()["token"].clone();
        db.execute("UPDATE import_previews SET expires=unixepoch()", [])
            .unwrap();
        let expired = json!({"package":package,"token":token});
        assert_eq!(import(&mut db, &c, &t, &expired).unwrap_err().0, 409);
        assert_eq!(total(&db, "inventory"), 1);
    }

    #[test]
    fn invalid_batches_and_non_writers_change_nothing() {
        let (mut db, mut c, t) = setup();
        let viewer = session(&mut db, &c, "bob", "viewer", "inventory");
        let admin = session(&mut db, &c, "boss", "app-admin", "inventory");
        linked_form(&mut db, &c, &t);
        change(&mut db, &c, &t, row("a", json!(null))).unwrap();
        let package = export(&mut db, &c, &viewer).unwrap();
        assert_eq!(export(&mut db, &c, &admin).unwrap(), package);
        let good = package["rows"][0].clone();
        let broken = |edit: &dyn Fn(&mut Value)| {
            let mut p = package.clone();
            edit(&mut p);
            json!({"package":p})
        };
        let with_row = |id: i64, values: Value| {
            broken(&|p| p["rows"] = json!([good, {"id":id,"values":values}]))
        };
        let own = good["id"].as_i64().unwrap();
        for bad in [
            with_row(own, json!(["b", null, null])),
            with_row(0, json!(["b", null, null])),
            with_row(own + 1, json!(["b", 999, null])),
            with_row(own + 1, json!(["b", null, "Green"])),
            with_row(own + 1, json!(["b", null])),
            broken(&|p| p["format"] = json!("other")),
            broken(&|p| p["app"] = json!("other")),
            broken(&|p| p["fields"][0]["label"] = json!("Renamed")),
            broken(&|p| p["keys"] = json!([])),
            broken(&|p| {
                p["rows"] = (1..=101)
                    .map(|id| json!({"id":id,"values":["b",null,null]}))
                    .collect()
            }),
            json!({"package":package,"app":"other"}),
        ] {
            assert_eq!(import(&mut db, &c, &t, &bad).unwrap_err().0, 422, "{bad}");
        }
        let ask = json!({"package":package});
        for token in [&viewer, &admin] {
            assert_eq!(import(&mut db, &c, token, &ask).unwrap_err().0, 403);
        }
        let preview = import(&mut db, &c, &t, &ask).unwrap()["token"].clone();
        c.env = "PROD".into();
        let commit = json!({"package":package,"token":preview});
        assert_eq!(import(&mut db, &c, &t, &commit).unwrap_err().0, 403);
        assert_eq!(total(&db, "inventory"), 1);

        // A storage failure part way through keeps neither rows nor the used preview.
        c.env = "DEV".into();
        db.execute_batch(
            "CREATE TRIGGER no_remap BEFORE UPDATE ON records BEGIN SELECT RAISE(ABORT,'fail'); END;",
        )
        .unwrap();
        assert_eq!(import(&mut db, &c, &t, &commit).unwrap_err().0, 500);
        assert_eq!(total(&db, "inventory"), 1);
        db.execute_batch("DROP TRIGGER no_remap").unwrap();
        assert_eq!(import(&mut db, &c, &t, &commit).unwrap()["count"], 1);
    }

    #[test]
    fn export_limits_rows_and_bytes() {
        let (mut db, c, t) = setup();
        let fill = |db: &Connection, n: usize, text: &str| {
            db.execute("DELETE FROM records", []).unwrap();
            for _ in 0..n {
                insert(db, "inventory", &json!([text]));
            }
        };
        fill(&db, 100, "x");
        assert_eq!(
            export(&mut db, &c, &t).unwrap()["rows"]
                .as_array()
                .unwrap()
                .len(),
            100
        );
        fill(&db, 101, "x");
        assert_eq!(export(&mut db, &c, &t).unwrap_err().0, 413);
        fill(&db, 50, &"x".repeat(500));
        assert_eq!(export(&mut db, &c, &t).unwrap_err().0, 413);
        fill(&db, 40, &"x".repeat(500));
        assert!(export(&mut db, &c, &t).unwrap().to_string().len() <= 24_000);
    }

    #[test]
    fn catalog_is_scoped_checked_and_audited() {
        let (mut db, mut c, t) = setup();
        let other = session(&mut db, &c, "other", "designer", "other");
        let viewer = session(&mut db, &c, "bob", "viewer", "inventory");
        let admin = session(&mut db, &c, "boss", "app-admin", "inventory");
        let start = call(&mut db, &c, &viewer, Data::Catalog).unwrap();
        assert_eq!(
            start,
            json!({"revision":1,"name":"inventory","description":"","menu":[
                {"id":"designer","label":"Designer"},
                {"id":"records","label":"Records"},
                {"id":"members","label":"App Admin"}]})
        );
        let save = |v: &Value| Data::SaveCatalog(v.to_string().into_bytes());
        let mut next = start.clone();
        next["name"] = json!("Stock");
        next["description"] = json!("Line one\nLine two");
        next["menu"].as_array_mut().unwrap().reverse();
        for token in [&viewer, &admin] {
            assert_eq!(call(&mut db, &c, token, save(&next)).unwrap_err().0, 403);
        }
        c.env = "UAT".into();
        assert_eq!(call(&mut db, &c, &t, save(&next)).unwrap_err().0, 403);
        c.env = "DEV".into();

        let broken = |edit: &dyn Fn(&mut Value)| {
            let mut v = next.clone();
            edit(&mut v);
            v
        };
        for bad in [
            broken(&|v| v["app"] = json!("other")),
            broken(&|v| v["name"] = json!("")),
            broken(&|v| v["name"] = json!("x".repeat(81))),
            broken(&|v| v["description"] = json!("x".repeat(301))),
            broken(&|v| v["menu"][0]["label"] = json!("x".repeat(41))),
            broken(&|v| v["menu"][0]["label"] = json!("records")),
            broken(&|v| v["menu"][0]["id"] = json!("records")),
            broken(&|v| v["menu"][0]["id"] = json!("extra")),
            broken(&|v| {
                v["menu"].as_array_mut().unwrap().pop();
            }),
        ] {
            assert_eq!(
                call(&mut db, &c, &t, save(&bad)).unwrap_err().0,
                422,
                "{bad}"
            );
        }
        let saved = call(&mut db, &c, &t, save(&next)).unwrap();
        assert_eq!(saved["revision"], 2);
        assert_eq!(saved["menu"][0]["id"], "members");
        assert_eq!(call(&mut db, &c, &t, save(&next)).unwrap_err().0, 409);
        assert_eq!(call(&mut db, &c, &viewer, Data::Catalog).unwrap(), saved);
        assert_eq!(
            call(&mut db, &c, &other, Data::Catalog).unwrap()["name"],
            "other"
        );
        let log = dispatch(&mut db, &c, &t, Action::Audit)
            .unwrap()
            .to_string();
        assert!(log.contains("catalog.save") && !log.contains("Stock"));
    }

    fn save(db: &mut Connection, c: &Context, token: &str, v: &Value) -> Result<Value> {
        dispatch(db, c, token, Action::Save(v.to_string().into_bytes()))
    }
    fn titled(revision: i64, title: &str) -> Value {
        let mut form = json!(Form::starter(title));
        form["revision"] = json!(revision);
        form
    }
    /// A form reply without its server-issued field IDs.
    fn unidentified(mut form: Value) -> Value {
        for field in form["fields"].as_array_mut().unwrap() {
            assert!(field["id"].as_str().unwrap().starts_with("isv."));
            field.as_object_mut().unwrap().remove("id");
        }
        form
    }
    fn history(db: &mut Connection, c: &Context, token: &str, query: &str) -> Result<Value> {
        let uri: axum::http::Uri = format!("/api/history{query}").parse().unwrap();
        let query = axum::extract::Query::try_from_uri(&uri)
            .map_err(|_| Error(422, "invalid query"))?
            .0;
        dispatch(db, c, token, Action::History(query))
    }
    fn restore(db: &mut Connection, c: &Context, token: &str, body: &str) -> Result<Value> {
        dispatch(db, c, token, Action::Restore(body.as_bytes().to_vec()))
    }
    fn back(revision: i64, source: i64) -> String {
        json!({"revision":revision,"source":source}).to_string()
    }
    /// Form, history, records, catalog and audit rows, to prove nothing moved.
    fn dump(db: &Connection) -> Vec<String> {
        [
            "SELECT app||body FROM forms ORDER BY app",
            "SELECT app||revision||body||ifnull(user,'-')||ifnull(restored_from,'-')
                FROM form_history ORDER BY app,revision",
            "SELECT app||id||version||form_revision||body FROM records ORDER BY id",
            "SELECT app||body FROM catalogs ORDER BY app",
            "SELECT id||action FROM events ORDER BY id",
        ]
        .iter()
        .flat_map(|sql| {
            let mut stmt = db.prepare(sql).unwrap();
            stmt.query_map([], |r| r.get::<_, String>(0))
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap()
        })
        .collect()
    }

    #[test]
    fn migration_snapshots_only_the_current_form_of_each_app() {
        let base = include_str!("schema.sql");
        let three = include_str!("migration_003.sql");
        let four = include_str!("migration_004.sql");
        for steps in [vec![base], vec![base, three], vec![base, three, four]] {
            let mut db = Connection::open_in_memory().unwrap();
            for step in &steps {
                db.execute_batch(step).unwrap();
            }
            for (app, revision) in [("inventory", 7), ("orders", 1)] {
                db.execute(
                    "INSERT INTO forms VALUES(?,?)",
                    params![app, titled(revision, app).to_string()],
                )
                .unwrap();
            }
            // A conflicting object rolls the whole upgrade back.
            db.execute_batch("CREATE TABLE form_history(sentinel TEXT)")
                .unwrap();
            let version = |db: &Connection| {
                db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
                    .unwrap()
            };
            let before = version(&db);
            assert_eq!(migrate(&mut db).unwrap_err().0, 500);
            assert_eq!(version(&db), before);
            db.execute_batch("DROP TABLE form_history").unwrap();
            migrate(&mut db).unwrap();
            migrate(&mut db).unwrap();
            assert_eq!(version(&db), 10);
            let rows: i64 = db
                .query_row(
                    "SELECT count(*) FROM form_history h JOIN forms f USING(app)
                    WHERE h.body=f.body AND h.user IS NULL AND h.restored_from IS NULL
                    AND h.at>0 AND h.revision=json_extract(f.body,'$.revision')",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(rows, 2);
            for sql in [
                "UPDATE form_history SET user='x'",
                "DELETE FROM form_history",
            ] {
                assert!(db.execute(sql, []).is_err(), "{sql}");
            }
        }
    }

    #[test]
    fn history_lists_starter_and_saves_newest_first() {
        let (mut db, c, t) = setup();
        let first = history(&mut db, &c, &t, "").unwrap();
        assert_eq!(first["page"], 1);
        assert_eq!(first["more"], false);
        assert_eq!(first["items"][0]["revision"], 1);
        assert_eq!(first["items"][0]["user"], "alice");
        assert_eq!(first["items"][0]["restored_from"], Value::Null);
        for revision in 1..=20 {
            save(
                &mut db,
                &c,
                &t,
                &titled(revision, &format!("v{}", revision + 1)),
            )
            .unwrap();
        }
        let page = history(&mut db, &c, &t, "?page=1").unwrap();
        assert_eq!(page["more"], true);
        assert_eq!(page["items"].as_array().unwrap().len(), 20);
        assert_eq!(page["items"][0]["revision"], 21);
        assert_eq!(page["items"][0]["title"], "v21");
        assert!(page["items"][0]["at"].as_i64().unwrap() > 0);
        let rest = history(&mut db, &c, &t, "?page=2").unwrap();
        assert_eq!(rest["more"], false);
        assert_eq!(rest["items"].as_array().unwrap().len(), 1);
        assert_eq!(
            unidentified(history(&mut db, &c, &t, "?revision=2").unwrap()),
            titled(2, "v2")
        );
        assert_eq!(history(&mut db, &c, &t, "?revision=99").unwrap_err().0, 404);
        for query in [
            "?page=0",
            "?page=-1",
            "?page=x",
            "?revision=0",
            "?revision=",
            "?page=1&revision=1",
            "?app=other",
        ] {
            assert_eq!(
                history(&mut db, &c, &t, query).unwrap_err().0,
                422,
                "{query}"
            );
        }
    }

    #[test]
    fn restore_appends_a_revision_and_respects_the_field_lock() {
        let (mut db, c, t) = setup();
        save(&mut db, &c, &t, &titled(1, "Second")).unwrap();
        let mut wider = titled(2, "Wider");
        wider["fields"].as_array_mut().unwrap().push(
            json!({"label":"Colour","kind":"choice","required":false,"options":["Red","Blue"]}),
        );
        save(&mut db, &c, &t, &wider).unwrap();
        // Without records a restore may change fields.
        assert_eq!(
            restore(&mut db, &c, &t, &back(3, 2)).unwrap(),
            json!({"ok":true,"revision":4})
        );
        assert_eq!(load(&db, "inventory").unwrap().title, "Second");
        assert_eq!(load(&db, "inventory").unwrap().fields.len(), 1);
        let newest = history(&mut db, &c, &t, "").unwrap()["items"][0].clone();
        assert_eq!(newest["revision"], 4);
        assert_eq!(newest["restored_from"], 2);
        assert_eq!(newest["user"], "alice");

        change(
            &mut db,
            &c,
            &t,
            json!({"op":"create","revision":4,"values":["kept"]}),
        )
        .unwrap();
        let catalog = call(&mut db, &c, &t, Data::Catalog).unwrap();
        let export_before = export(&mut db, &c, &t).unwrap();
        let preview = import(&mut db, &c, &t, &json!({"package":export_before})).unwrap();
        let before = dump(&db);
        for (body, status) in [
            (back(3, 1), 409),
            (back(4, 4), 409),
            (back(4, 9), 404),
            (back(4, 0), 422),
            (back(0, 1), 422),
            ("[4,1]".into(), 422),
            (r#"{"revision":4}"#.into(), 422),
            (r#"{"revision":4,"source":1,"app":"other"}"#.into(), 422),
            (r#"{"revision":4,"revision":4,"source":1}"#.into(), 422),
            (r#"{"revision":4,"source":"1"}"#.into(), 422),
        ] {
            assert_eq!(
                restore(&mut db, &c, &t, &body).unwrap_err().0,
                status,
                "{body}"
            );
        }
        // Denials add audit rows and nothing else.
        let after = dump(&db);
        assert!(after.starts_with(&before));
        assert!(
            after[before.len()..]
                .iter()
                .all(|row| row.ends_with("form.restore"))
        );
        // The same fields may come back under another title while records exist.
        assert_eq!(
            restore(&mut db, &c, &t, &back(4, 1)).unwrap()["revision"],
            5
        );
        assert_eq!(load(&db, "inventory").unwrap().title, "Inventory");
        assert_eq!(export(&mut db, &c, &t).unwrap(), export_before);
        assert_eq!(call(&mut db, &c, &t, Data::Catalog).unwrap(), catalog);
        let commit = json!({"package":export_before,"token":preview["token"]});
        assert_eq!(import(&mut db, &c, &t, &commit).unwrap_err().0, 409);
        let log = dispatch(&mut db, &c, &t, Action::Audit).unwrap();
        let done = log["events"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["action"] == "form.restore" && e["ok"] == true)
            .unwrap();
        assert_eq!(done["target"], "1");
        assert_eq!(done["revision"], 5);
        assert!(!log.to_string().contains("Second"));
    }

    #[test]
    fn history_and_restore_are_scoped_by_role_app_and_env() {
        let (mut db, mut c, t) = setup();
        let other = session(&mut db, &c, "other", "designer", "other");
        let viewer = session(&mut db, &c, "bob", "viewer", "inventory");
        let admin = session(&mut db, &c, "boss", "app-admin", "inventory");
        save(&mut db, &c, &t, &titled(1, "Second")).unwrap();
        // Another app's revision 2 does not exist for this designer.
        assert_eq!(
            history(&mut db, &c, &other, "?revision=2").unwrap_err().0,
            404
        );
        assert_eq!(
            restore(&mut db, &c, &other, &back(1, 2)).unwrap_err().0,
            404
        );
        assert!(
            !history(&mut db, &c, &other, "")
                .unwrap()
                .to_string()
                .contains("Second")
        );
        for token in [&viewer, &admin] {
            for query in ["", "?revision=1"] {
                assert_eq!(history(&mut db, &c, token, query).unwrap_err().0, 403);
            }
            assert_eq!(restore(&mut db, &c, token, &back(2, 1)).unwrap_err().0, 403);
        }
        for env in ["UAT", "PROD"] {
            c.env = env.into();
            assert!(history(&mut db, &c, &t, "").is_ok());
            assert!(history(&mut db, &c, &t, "?revision=1").is_ok());
            assert_eq!(restore(&mut db, &c, &t, &back(2, 1)).unwrap_err().0, 403);
        }
        c.env = "DEV".into();
        assert_eq!(
            scoped(
                &mut db,
                &c,
                &t,
                Action::Restore(back(2, 1).into_bytes()),
                Some("other/other"),
                None,
            )
            .unwrap_err()
            .0,
            412
        );
        issue(&mut db, &c, "alice", "designer", "inventory").unwrap();
        assert_eq!(history(&mut db, &c, &t, "").unwrap_err().0, 401);
        assert_eq!(restore(&mut db, &c, &t, &back(2, 1)).unwrap_err().0, 401);
        assert_eq!(load(&db, "inventory").unwrap().revision, 2);
        // Reissuing a designer for an existing app adds no snapshot.
        let rows: i64 = db
            .query_row("SELECT count(*) FROM form_history", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 3);
    }

    #[test]
    fn snapshot_or_audit_failure_leaves_form_and_history_untouched() {
        for table in ["form_history", "events"] {
            let (mut db, c, t) = setup();
            save(&mut db, &c, &t, &titled(1, "Second")).unwrap();
            db.execute_batch(&format!(
                "CREATE TRIGGER broken BEFORE INSERT ON {table}
                BEGIN SELECT RAISE(ABORT,'fail'); END;"
            ))
            .unwrap();
            let before = dump(&db);
            assert_eq!(
                save(&mut db, &c, &t, &titled(2, "Third")).unwrap_err().0,
                500
            );
            assert_eq!(restore(&mut db, &c, &t, &back(2, 1)).unwrap_err().0, 500);
            let key = issue(&mut db, &c, "carol", "designer", "fresh");
            assert_eq!(key.unwrap_err().0, 500);
            assert_eq!(dump(&db), before, "{table}");
        }
    }

    fn report(db: &mut Connection, c: &Context, token: &str, query: &str) -> Result<Value> {
        let uri: axum::http::Uri = format!("/api/report{query}").parse().unwrap();
        let search = axum::extract::Query::try_from_uri(&uri)
            .ok()
            .map(|query| query.0);
        call(db, c, token, Data::Report(search))
    }
    /// Store positional values under the app's current field IDs, bypassing checks.
    fn insert(db: &Connection, app: &str, values: &Value) {
        db.execute(
            "INSERT INTO records(app,version,form_revision,body) VALUES(?,1,1,?)",
            params![
                app,
                fields::keyed(&load(db, app).unwrap(), values.as_array().unwrap())
            ],
        )
        .unwrap();
    }

    #[test]
    fn report_returns_every_match_of_the_session_app_to_any_reader() {
        let (mut db, mut c, t) = setup();
        let other = session(&mut db, &c, "other", "designer", "other");
        let viewer = session(&mut db, &c, "bob", "viewer", "inventory");
        let admin = session(&mut db, &c, "boss", "app-admin", "inventory");
        assert_eq!(
            report(&mut db, &c, &viewer, "").unwrap(),
            json!({"app":"inventory","title":"Inventory","revision":1,
                "fields":[{"label":"Item","kind":"text","required":true}],
                "sort":{"by":"id","dir":"desc"},"filter":null,"rows":[]})
        );
        linked_form(&mut db, &c, &t);
        for i in 0..25 {
            insert(&db, "inventory", &json!([format!("item{i}"), null, "Red"]));
        }
        insert(&db, "inventory", &json!(["50%_Off", 1, null]));
        insert(&db, "other", &json!(["foreign"]));

        let all = report(&mut db, &c, &viewer, "").unwrap();
        assert_eq!(all.as_object().unwrap().len(), 7);
        assert_eq!(all["revision"], 2);
        assert_eq!(all["fields"][2]["options"], json!(["Red", "Blue"]));
        let rows = all["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 26);
        assert_eq!(rows[0], json!({"id":26,"values":["50%_Off",1,null]}));
        assert!(
            rows.windows(2)
                .all(|w| w[0]["id"].as_i64() > w[1]["id"].as_i64())
        );
        assert!(!all.to_string().contains("foreign"));
        // Literal and case-insensitive, like the records list.
        for (query, count) in [
            ("?q=%25_off", 1),
            ("?q=ITEM2", 6),
            ("?q=%25item", 0),
            ("?q=foreign", 0),
        ] {
            let found = report(&mut db, &c, &t, query).unwrap();
            assert_eq!(found["rows"].as_array().unwrap().len(), count, "{query}");
        }
        assert_eq!(report(&mut db, &c, &other, "").unwrap()["app"], "other");
        for env in ["DEV", "UAT", "PROD"] {
            c.env = env.into();
            for token in [&t, &viewer, &admin] {
                assert_eq!(report(&mut db, &c, token, "").unwrap(), all);
            }
        }
        let scope = |db: &mut Connection, scope| {
            scoped(
                db,
                &c,
                &viewer,
                Action::Data(Data::Report(None)),
                Some(scope),
                None,
            )
            .unwrap_err()
            .0
        };
        assert_eq!(scope(&mut db, "other/other"), 412);
        assert_eq!(scope(&mut db, "bob/inventory"), 422);
        db.execute("DELETE FROM sessions", []).unwrap();
        assert_eq!(report(&mut db, &c, &viewer, "").unwrap_err().0, 401);
    }

    #[test]
    fn report_refuses_over_limit_instead_of_truncating() {
        let (mut db, c, t) = setup();
        for _ in 0..250 {
            insert(&db, "inventory", &json!(["x"]));
        }
        let full = report(&mut db, &c, &t, "").unwrap();
        assert_eq!(full["rows"].as_array().unwrap().len(), 250);
        insert(&db, "inventory", &json!(["keep"]));
        assert_eq!(report(&mut db, &c, &t, "").unwrap_err().0, 413);
        assert!(report(&mut db, &c, &t, "?q=keep").is_ok());

        // Exactly 2 MiB of JSON passes and one byte more does not.
        db.execute("DELETE FROM records", []).unwrap();
        insert(&db, "inventory", &json!([""]));
        let base = report(&mut db, &c, &t, "").unwrap().to_string().len();
        let size = |db: &Connection, n: usize| {
            db.execute(
                "UPDATE records SET body=?",
                [fields::keyed(
                    &load(db, "inventory").unwrap(),
                    &[json!("x".repeat(n))],
                )],
            )
            .unwrap();
        };
        let room = 2 * 1024 * 1024 - base;
        size(&db, room);
        assert_eq!(
            report(&mut db, &c, &t, "").unwrap().to_string().len(),
            2 * 1024 * 1024
        );
        size(&db, room + 1);
        assert_eq!(report(&mut db, &c, &t, "").unwrap_err().0, 413);
    }

    #[test]
    fn report_reads_and_refusals_are_audited_without_values_or_search() {
        let (mut db, c, t) = setup();
        insert(&db, "inventory", &json!(["private"]));
        report(&mut db, &c, &t, "?q=priv").unwrap();
        let long = format!("?q={}", "q".repeat(101));
        assert!(report(&mut db, &c, &t, &format!("?q={}", "q".repeat(100))).is_ok());
        for query in [long.as_str(), "?q=%00", "?secret=1"] {
            assert_eq!(
                report(&mut db, &c, &t, query).unwrap_err().0,
                422,
                "{query}"
            );
        }
        for _ in 0..250 {
            insert(&db, "inventory", &json!(["private"]));
        }
        assert_eq!(report(&mut db, &c, &t, "?q=priv").unwrap_err().0, 413);
        let log = dispatch(&mut db, &c, &t, Action::Audit).unwrap();
        let reads: Vec<_> = log["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["action"] == "report.read")
            .collect();
        assert_eq!(
            reads
                .iter()
                .rev()
                .map(|e| e["ok"] == true)
                .collect::<Vec<_>>(),
            [true, true, false, false, false, false]
        );
        assert!(reads.iter().all(|e| e["target"].is_null()));
        let text = log.to_string();
        assert!(!text.contains("priv") && !text.contains("qqq") && !text.contains("secret"));

        // No report without its audit row.
        db.execute_batch(
            "CREATE TRIGGER no_log BEFORE INSERT ON events BEGIN SELECT RAISE(ABORT,'fail'); END;",
        )
        .unwrap();
        assert_eq!(report(&mut db, &c, &t, "?q=none").unwrap_err().0, 500);
    }

    fn csv(db: &mut Connection, c: &Context, token: &str, query: &str) -> Result<(String, String)> {
        let uri: axum::http::Uri = format!("/api/report.csv{query}").parse().unwrap();
        let search = axum::extract::Query::try_from_uri(&uri)
            .ok()
            .map(|query| query.0);
        call(db, c, token, Data::ReportCsv(search)).map(|v| {
            (
                v["filename"].as_str().unwrap().to_string(),
                v["csv"].as_str().unwrap().to_string(),
            )
        })
    }
    fn kinds_form(db: &mut Connection, c: &Context, token: &str) {
        let form = json!({"revision":1,"title":"Inventory","fields":[
            {"label":"=Name","kind":"text","required":false},
            {"label":"Qty","kind":"number","required":false},
            {"label":"When","kind":"date","required":false},
            {"label":"Ok","kind":"checkbox","required":false},
            {"label":"Colour","kind":"choice","required":false,"options":["Red","Blue"]},
            {"label":"Parent","kind":"reference","required":false}]});
        dispatch(db, c, token, Action::Save(form.to_string().into_bytes())).unwrap();
    }

    #[test]
    fn csv_export_escapes_guards_and_renders_every_kind() {
        let (mut db, c, t) = setup();
        let empty = csv(&mut db, &c, &t, "").unwrap();
        assert_eq!(
            empty,
            (
                "inventory-records-r1.csv".into(),
                "\u{feff}\"ID\",\"Item\"\r\n".into()
            )
        );
        kinds_form(&mut db, &c, &t);
        insert(
            &db,
            "inventory",
            &json!(["say \"hi\",\nbye", 2.5, "2026-01-02", true, "Red", 1]),
        );
        insert(
            &db,
            "inventory",
            &json!(["=1+1", -3, "2026-01-03", false, null, null]),
        );
        insert(&db, "inventory", &json!(["+x", 0, null, null, "Blue", 2]));
        insert(&db, "inventory", &json!(["@y", 1, null, null, null, null]));
        insert(&db, "inventory", &json!(["\tz", 1, null, null, null, null]));
        insert(&db, "inventory", &json!(["\rw", 1, null, null, null, null]));
        let (name, body) = csv(&mut db, &c, &t, "").unwrap();
        assert_eq!(name, "inventory-records-r2.csv");
        let want = [
            "\u{feff}\"ID\",\"'=Name\",\"Qty\",\"When\",\"Ok\",\"Colour\",\"Parent\"",
            "\"6\",\"'\rw\",\"1\",\"\",\"\",\"\",\"\"",
            "\"5\",\"'\tz\",\"1\",\"\",\"\",\"\",\"\"",
            "\"4\",\"'@y\",\"1\",\"\",\"\",\"\",\"\"",
            "\"3\",\"'+x\",\"0\",\"\",\"\",\"Blue\",\"#2\"",
            "\"2\",\"'=1+1\",\"-3\",\"2026-01-03\",\"No\",\"\",\"\"",
            "\"1\",\"say \"\"hi\"\",\nbye\",\"2.5\",\"2026-01-02\",\"Yes\",\"Red\",\"#1\"",
            "",
        ]
        .join("\r\n");
        assert_eq!(body, want);
        assert_eq!(body.matches("\r\n").count(), 7);
        // q rules match the JSON report; unknown or repeated keys are refused.
        let (_, found) = csv(&mut db, &c, &t, "?q=hi").unwrap();
        assert_eq!(found.matches("\r\n").count(), 2);
        assert!(found.contains("say"));
        assert!(!found.contains("@y"));
        for query in [
            "?page=1",
            "?q=a&q=b",
            "?q=%0A",
            &format!("?q={}", "q".repeat(101)),
        ] {
            assert_eq!(csv(&mut db, &c, &t, query).unwrap_err().0, 422, "{query}");
        }
        // Any reader may export, and filenames keep to [a-z0-9-].
        let viewer = session(&mut db, &c, "bob", "viewer", "inventory");
        assert_eq!(csv(&mut db, &c, &viewer, "").unwrap().1, body);
        let other = session(&mut db, &c, "other", "designer", "other");
        assert_eq!(
            csv(&mut db, &c, &other, "").unwrap().0,
            "other-records-r1.csv"
        );
        let snake = session(&mut db, &c, "snake", "designer", "my_app");
        assert_eq!(
            csv(&mut db, &c, &snake, "").unwrap().0,
            "my-app-records-r1.csv"
        );
    }

    #[test]
    fn csv_export_row_and_byte_limits() {
        let (mut db, c, t) = setup();
        for _ in 0..250 {
            insert(&db, "inventory", &json!(["x"]));
        }
        let (_, body) = csv(&mut db, &c, &t, "").unwrap();
        assert_eq!(body.matches("\r\n").count(), 251);
        insert(&db, "inventory", &json!(["keep"]));
        assert_eq!(csv(&mut db, &c, &t, "").unwrap_err().0, 413);
        assert!(csv(&mut db, &c, &t, "?q=keep").is_ok());

        // Exactly 2 MiB of CSV including the BOM passes, one byte more does not.
        db.execute("DELETE FROM records", []).unwrap();
        insert(&db, "inventory", &json!([""]));
        let base = csv(&mut db, &c, &t, "").unwrap().1.len();
        let size = |db: &Connection, n: usize| {
            db.execute(
                "UPDATE records SET body=?",
                [fields::keyed(
                    &load(db, "inventory").unwrap(),
                    &[json!("x".repeat(n))],
                )],
            )
            .unwrap();
        };
        let room = 2 * 1024 * 1024 - base;
        size(&db, room);
        assert_eq!(csv(&mut db, &c, &t, "").unwrap().1.len(), 2 * 1024 * 1024);
        size(&db, room + 1);
        assert_eq!(csv(&mut db, &c, &t, "").unwrap_err().0, 413);
    }

    #[test]
    fn csv_export_is_audited_without_values_or_search() {
        let (mut db, c, t) = setup();
        insert(&db, "inventory", &json!(["private"]));
        csv(&mut db, &c, &t, "?q=priv").unwrap();
        assert_eq!(csv(&mut db, &c, &t, "?secret=1").unwrap_err().0, 422);
        for _ in 0..250 {
            insert(&db, "inventory", &json!(["private"]));
        }
        assert_eq!(csv(&mut db, &c, &t, "?q=priv").unwrap_err().0, 413);
        let log = dispatch(&mut db, &c, &t, Action::Audit).unwrap();
        let exports: Vec<_> = log["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["action"] == "report.export")
            .collect();
        assert_eq!(
            exports
                .iter()
                .rev()
                .map(|e| e["ok"] == true)
                .collect::<Vec<_>>(),
            [true, false, false]
        );
        assert!(exports.iter().all(|e| e["target"].is_null()));
        assert!(
            log["events"]
                .as_array()
                .unwrap()
                .iter()
                .all(|e| e["action"] != "report.read")
        );
        let text = log.to_string();
        assert!(!text.contains("priv") && !text.contains("secret"));
        db.execute_batch(
            "CREATE TRIGGER no_log BEFORE INSERT ON events BEGIN SELECT RAISE(ABORT,'fail'); END;",
        )
        .unwrap();
        assert_eq!(csv(&mut db, &c, &t, "?q=none").unwrap_err().0, 500);
    }

    fn summary(db: &mut Connection, c: &Context, token: &str, query: &str) -> Result<Value> {
        let uri: axum::http::Uri = format!("/api/report/summary{query}").parse().unwrap();
        let search = axum::extract::Query::try_from_uri(&uri)
            .ok()
            .map(|query| query.0);
        call(db, c, token, Data::ReportSummary(search))
    }
    fn summary_form(db: &mut Connection, c: &Context, token: &str) {
        let form = json!({"revision":1,"title":"Inventory","fields":[
            {"label":"Name","kind":"text","required":false},
            {"label":"Colour","kind":"choice","required":false,"options":["Red","Green","Blue"]},
            {"label":"Ok","kind":"checkbox","required":false},
            {"label":"Size","kind":"choice","required":false,"options":["S","L"]}]});
        dispatch(db, c, token, Action::Save(form.to_string().into_bytes())).unwrap();
    }

    #[test]
    fn summary_counts_options_in_order_with_zero_blank_and_other() {
        let (mut db, c, t) = setup();
        summary_form(&mut db, &c, &t);
        let empty = summary(&mut db, &c, &t, "").unwrap();
        assert_eq!(empty["total"], 0);
        assert_eq!(
            empty["fields"][0],
            json!({"index":1,"label":"Colour","kind":"choice","counts":[
                {"value":"Red","count":0},{"value":"Green","count":0},{"value":"Blue","count":0}]})
        );
        assert_eq!(
            empty["fields"][1]["counts"],
            json!([{"value":true,"count":0},{"value":false,"count":0}])
        );
        session(&mut db, &c, "other", "designer", "other");
        insert(&db, "inventory", &json!(["a", "Blue", true, "S"]));
        insert(&db, "inventory", &json!(["b", "Blue", false, null]));
        insert(&db, "inventory", &json!(["c", "Red", null, "L"]));
        insert(&db, "inventory", &json!(["d", null, true, "L"]));
        insert(&db, "inventory", &json!(["e", "Purple", true]));
        insert(&db, "inventory", &json!(["f"]));
        insert(&db, "other", &json!(["g", "Red", true, "S"]));
        let got = summary(&mut db, &c, &t, "").unwrap();
        assert_eq!(
            got,
            json!({"app":"inventory","title":"Inventory","revision":2,"total":6,"filter":null,"fields":[
                {"index":1,"label":"Colour","kind":"choice","counts":[
                    {"value":"Red","count":1},{"value":"Green","count":0},
                    {"value":"Blue","count":2},{"value":"(other)","count":1},
                    {"value":null,"count":2}]},
                {"index":2,"label":"Ok","kind":"checkbox","counts":[
                    {"value":true,"count":3},{"value":false,"count":1},
                    {"value":null,"count":2}]},
                {"index":3,"label":"Size","kind":"choice","counts":[
                    {"value":"S","count":1},{"value":"L","count":2},
                    {"value":null,"count":3}]}]})
        );
    }

    #[test]
    fn summary_without_choice_or_checkbox_fields_has_total_only() {
        let (mut db, c, t) = setup();
        insert(&db, "inventory", &json!(["a"]));
        insert(&db, "inventory", &json!(["b"]));
        let got = summary(&mut db, &c, &t, "").unwrap();
        assert_eq!(got["total"], 2);
        assert_eq!(got["fields"], json!([]));
    }

    #[test]
    fn summary_q_matches_records_search_and_readers_may_read() {
        let (mut db, mut c, t) = setup();
        summary_form(&mut db, &c, &t);
        insert(&db, "inventory", &json!(["Apple", "Red", true, "S"]));
        insert(&db, "inventory", &json!(["apple pie", "Blue", false, "L"]));
        insert(&db, "inventory", &json!(["Pear", "Blue", true, "L"]));
        insert(&db, "inventory", &json!(["Plum", "Green", true, "L"]));
        let key = issue(&mut db, &c, "vera", "viewer", "inventory").unwrap();
        let viewer = login(&mut db, &key).unwrap();
        for query in [
            "", "?q=APPLE", "?q=true", "?q=blue", "?q=%25", "?q=zzz", "?q=l",
        ] {
            let list = report(&mut db, &c, &t, query).unwrap();
            let sum = summary(&mut db, &c, &viewer, query).unwrap();
            assert_eq!(
                sum["total"].as_u64().unwrap(),
                list["rows"].as_array().unwrap().len() as u64,
                "{query}"
            );
            let blue = sum["fields"][0]["counts"][2]["count"].as_u64().unwrap();
            let tally = list["rows"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|r| r["values"][1] == "Blue")
                .count() as u64;
            assert_eq!(blue, tally, "{query}");
        }
        assert_eq!(summary(&mut db, &c, &t, "?q=apple").unwrap()["total"], 2);
        assert_eq!(summary(&mut db, &c, &t, "?q=true").unwrap()["total"], 3);
        // Other apps never leak in.
        let other = session(&mut db, &c, "other", "designer", "other");
        assert_eq!(summary(&mut db, &c, &other, "").unwrap()["total"], 0);
        c.env = "PROD".into();
        assert_eq!(summary(&mut db, &c, &viewer, "").unwrap()["total"], 4);
        assert_eq!(summary(&mut db, &c, "bad", "").unwrap_err().0, 401);
    }

    #[test]
    fn summary_scans_up_to_10000_matches_and_refuses_one_more() {
        let (mut db, c, t) = setup();
        summary_form(&mut db, &c, &t);
        let body = fields::keyed(
            &load(&db, "inventory").unwrap(),
            json!(["x", "Red", true, "S"]).as_array().unwrap(),
        );
        db.execute(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<10000)
            INSERT INTO records(app,version,form_revision,body)
            SELECT 'inventory',1,1,?1 FROM n",
            [body],
        )
        .unwrap();
        let got = summary(&mut db, &c, &t, "").unwrap();
        assert_eq!(got["total"], 10000);
        assert_eq!(got["fields"][0]["counts"][0]["count"], 10000);
        insert(&db, "inventory", &json!(["keep", "Blue", false, "L"]));
        let refused = summary(&mut db, &c, &t, "").unwrap_err();
        assert_eq!(refused.0, 413);
        assert_eq!(summary(&mut db, &c, &t, "?q=keep").unwrap()["total"], 1);
        // The 250-row report cap does not apply to the summary.
        assert_eq!(report(&mut db, &c, &t, "").unwrap_err().0, 413);
    }

    #[test]
    fn summary_reads_and_refusals_are_audited_without_values_or_search() {
        let (mut db, c, t) = setup();
        summary_form(&mut db, &c, &t);
        insert(&db, "inventory", &json!(["private", "Red", true, "S"]));
        summary(&mut db, &c, &t, "?q=priv").unwrap();
        let long = format!("?q={}", "q".repeat(101));
        for query in [long.as_str(), "?q=%00", "?secret=1", "?q=a&q=b"] {
            assert_eq!(
                summary(&mut db, &c, &t, query).unwrap_err().0,
                422,
                "{query}"
            );
        }
        let body = fields::keyed(
            &load(&db, "inventory").unwrap(),
            json!(["private", null, null, null]).as_array().unwrap(),
        );
        db.execute(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<10001)
            INSERT INTO records(app,version,form_revision,body)
            SELECT 'inventory',1,1,?1 FROM n",
            [body],
        )
        .unwrap();
        assert_eq!(summary(&mut db, &c, &t, "?q=priv").unwrap_err().0, 413);
        let log = dispatch(&mut db, &c, &t, Action::Audit).unwrap();
        let events = log["events"].as_array().unwrap();
        let mine: Vec<_> = events
            .iter()
            .filter(|e| e["action"] == "report.summary")
            .collect();
        assert_eq!(
            mine.iter()
                .rev()
                .map(|e| e["ok"] == true)
                .collect::<Vec<_>>(),
            [true, false, false, false, false, false]
        );
        assert!(mine.iter().all(|e| e["target"].is_null()));
        assert!(events.iter().all(|e| e["action"] != "report.read"));
        let text = log.to_string();
        assert!(!text.contains("priv") && !text.contains("secret") && !text.contains("Colour"));
        db.execute_batch(
            "CREATE TRIGGER no_log BEFORE INSERT ON events BEGIN SELECT RAISE(ABORT,'fail'); END;",
        )
        .unwrap();
        assert_eq!(summary(&mut db, &c, &t, "?q=none").unwrap_err().0, 500);
    }

    fn list(db: &mut Connection, c: &Context, token: &str, query: &str) -> Result<Value> {
        let uri: axum::http::Uri = format!("/api/records{query}").parse().unwrap();
        let page = axum::extract::Query::try_from_uri(&uri)
            .map_err(|_| Error(422, "invalid query"))?
            .0;
        call(db, c, token, Data::List(page))
    }
    fn ids(v: &Value, key: &str) -> Vec<i64> {
        v[key]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_i64().unwrap())
            .collect()
    }
    fn sorted_fixture() -> (Connection, Context, String) {
        let (mut db, c, t) = setup();
        kinds_form(&mut db, &c, &t);
        insert(
            &db,
            "inventory",
            &json!(["b", 10, "2024-03-01", true, "Red", 3]),
        );
        insert(
            &db,
            "inventory",
            &json!(["B", 2, "2023-01-01", false, "Blue", 1]),
        );
        insert(&db, "inventory", &json!(["a", 10, null, null, null, null]));
        insert(&db, "inventory", &json!(["C"]));
        insert(
            &db,
            "inventory",
            &json!(["a", 2.5, "2024-03-01", true, "Blue", 2]),
        );
        (db, c, t)
    }

    #[test]
    fn sort_orders_every_kind_with_nulls_last_and_id_tie_break() {
        let (mut db, c, t) = sorted_fixture();
        let cases: [(&str, [i64; 5], [i64; 5]); 6] = [
            ("0", [3, 5, 2, 1, 4], [4, 1, 2, 5, 3]),
            ("1", [2, 5, 1, 3, 4], [3, 1, 5, 2, 4]),
            ("2", [2, 1, 5, 3, 4], [5, 1, 2, 4, 3]),
            ("3", [2, 1, 5, 3, 4], [5, 1, 2, 4, 3]),
            ("4", [2, 5, 1, 3, 4], [1, 5, 2, 4, 3]),
            ("5", [2, 5, 1, 3, 4], [1, 5, 2, 4, 3]),
        ];
        for (by, asc, desc) in cases {
            for (dir, want) in [("asc", asc), ("desc", desc)] {
                let q = format!("?sort={by}&dir={dir}");
                let got = list(&mut db, &c, &t, &q).unwrap();
                assert_eq!(ids(&got, "records"), want, "{q}");
                assert_eq!(
                    got["sort"],
                    json!({"by":by.parse::<u32>().unwrap(),"dir":dir})
                );
                let rep = report(&mut db, &c, &t, &q).unwrap();
                assert_eq!(ids(&rep, "rows"), want, "report {q}");
                assert_eq!(rep["sort"], got["sort"]);
                // CSV follows the same order (first column is the ID).
                let (_, text) = csv(&mut db, &c, &t, &q).unwrap();
                let order: Vec<i64> = text
                    .split("\r\n")
                    .skip(1)
                    .filter(|l| !l.is_empty())
                    .map(|l| {
                        l.split(',')
                            .next()
                            .unwrap()
                            .trim_matches('"')
                            .parse()
                            .unwrap()
                    })
                    .collect();
                assert_eq!(order, want, "csv {q}");
            }
        }
        let id_asc = list(&mut db, &c, &t, "?sort=id&dir=asc").unwrap();
        assert_eq!(ids(&id_asc, "records"), [1, 2, 3, 4, 5]);
        assert_eq!(id_asc["sort"], json!({"by":"id","dir":"asc"}));
    }

    #[test]
    fn sort_defaults_match_the_old_newest_first_order() {
        let (mut db, c, t) = sorted_fixture();
        for query in ["", "?sort=id", "?dir=desc", "?sort=id&dir=desc"] {
            let got = list(&mut db, &c, &t, query).unwrap();
            assert_eq!(ids(&got, "records"), [5, 4, 3, 2, 1], "{query}");
            assert_eq!(got["sort"], json!({"by":"id","dir":"desc"}));
            let rep = report(&mut db, &c, &t, query).unwrap();
            assert_eq!(ids(&rep, "rows"), [5, 4, 3, 2, 1], "{query}");
        }
        assert_eq!(
            list(&mut db, &c, &t, "?dir=asc").unwrap()["sort"],
            json!({"by":"id","dir":"asc"})
        );
    }

    #[test]
    fn sort_refuses_bad_values_and_summary_rejects_sort() {
        let (mut db, c, t) = sorted_fixture();
        let bad = [
            "?sort=6",
            "?sort=32",
            "?sort=99",
            "?sort=-1",
            "?sort=%2B1",
            "?sort=01",
            "?sort=00",
            "?sort=",
            "?sort=x",
            "?sort=ID",
            "?sort=1.0",
            "?sort=1e0",
            "?sort=%201",
            "?sort=0;DROP",
            "?sort=1)--",
            "?sort=999999999999999999999",
            "?dir=",
            "?dir=up",
            "?dir=ASC",
            "?dir=asc;x",
            "?sort=1&dir=",
            "?sort=1&sort=2",
            "?dir=asc&dir=desc",
            "?sort=1&dir=asc&dir=asc",
        ];
        for query in bad {
            for r in [
                list(&mut db, &c, &t, query),
                report(&mut db, &c, &t, query),
                csv(&mut db, &c, &t, query).map(|_| json!(null)),
            ] {
                assert_eq!(r.unwrap_err().0, 422, "{query}");
            }
        }
        assert_eq!(
            list(&mut db, &c, &t, "?sort=6").unwrap_err().1,
            "invalid sort"
        );
        for ok in ["?sort=0", "?sort=5", "?sort=id"] {
            assert!(list(&mut db, &c, &t, ok).is_ok(), "{ok}");
        }
        // The table still exists and is unchanged.
        assert_eq!(list(&mut db, &c, &t, "").unwrap()["total"], 5);
        for query in ["?sort=1", "?dir=asc", "?sort=id&dir=desc", "?q=a&sort=0"] {
            assert_eq!(
                summary(&mut db, &c, &t, query).unwrap_err().0,
                422,
                "{query}"
            );
        }
        assert!(summary(&mut db, &c, &t, "?q=a").is_ok());
    }

    #[test]
    fn sort_is_not_audited_and_a_viewer_may_sort() {
        let (mut db, c, t) = sorted_fixture();
        let viewer = session(&mut db, &c, "bob", "viewer", "inventory");
        assert_eq!(
            ids(
                &list(&mut db, &c, &viewer, "?sort=1&dir=asc").unwrap(),
                "records"
            ),
            [2, 5, 1, 3, 4]
        );
        report(&mut db, &c, &t, "?sort=1&dir=asc").unwrap();
        csv(&mut db, &c, &t, "?sort=2&dir=desc").unwrap();
        assert_eq!(report(&mut db, &c, &t, "?sort=9").unwrap_err().0, 422);
        let log = dispatch(&mut db, &c, &t, Action::Audit).unwrap();
        let events = log["events"].as_array().unwrap();
        assert!(
            events
                .iter()
                .any(|e| e["action"] == "report.read" && e["ok"] == false)
        );
        let text = log.to_string();
        assert!(!text.contains("sort") && !text.contains("asc"));
    }

    #[test]
    fn sorted_pages_concatenate_without_duplicates_or_gaps() {
        let (mut db, c, t) = setup();
        kinds_form(&mut db, &c, &t);
        for i in 0..45 {
            let n = if i % 7 == 0 {
                json!(null)
            } else {
                json!(i % 4)
            };
            insert(&db, "inventory", &json!([format!("n{}", i % 3), n]));
        }
        for by in ["0", "1"] {
            for dir in ["asc", "desc"] {
                let q = format!("?sort={by}&dir={dir}");
                let whole = ids(&report(&mut db, &c, &t, &q).unwrap(), "rows");
                assert_eq!(whole.len(), 45);
                let mut paged = Vec::new();
                for page in 1..=3 {
                    let got = list(&mut db, &c, &t, &format!("{q}&page={page}")).unwrap();
                    assert_eq!(got["total"], 45);
                    paged.extend(ids(&got, "records"));
                }
                assert_eq!(paged, whole, "{q}");
                let mut unique = paged.clone();
                unique.sort();
                unique.dedup();
                assert_eq!(unique.len(), 45);
                // Page 4 is empty.
                let past = list(&mut db, &c, &t, &format!("{q}&page=4")).unwrap();
                assert!(past["records"].as_array().unwrap().is_empty());
            }
        }
        // Sorting composes with search.
        let got = list(&mut db, &c, &t, "?q=n1&sort=1&dir=asc").unwrap();
        assert_eq!(got["total"], 15);
    }

    #[test]
    fn filter_by_choice_checkbox_and_blank_with_totals_and_json() {
        let (mut db, c, t) = sorted_fixture();
        let got = list(&mut db, &c, &t, "?field=4&value=Blue").unwrap();
        assert_eq!(ids(&got, "records"), [5, 2]);
        assert_eq!(got["total"], 2);
        assert_eq!(got["filter"], json!({"field":4,"value":"Blue"}));
        let got = list(&mut db, &c, &t, "?field=3&value=true").unwrap();
        assert_eq!(ids(&got, "records"), [5, 1]);
        assert_eq!(got["filter"], json!({"field":3,"value":true}));
        let got = list(&mut db, &c, &t, "?field=3&value=false").unwrap();
        assert_eq!(ids(&got, "records"), [2]);
        assert_eq!(got["filter"], json!({"field":3,"value":false}));
        // Blank covers stored null and a body shorter than the index.
        let got = list(&mut db, &c, &t, "?field=4&blank=true").unwrap();
        assert_eq!(ids(&got, "records"), [4, 3]);
        assert_eq!(got["total"], 2);
        assert_eq!(got["filter"], json!({"field":4,"blank":true}));
        let got = list(&mut db, &c, &t, "?field=3&blank=true").unwrap();
        assert_eq!(ids(&got, "records"), [4, 3]);
        // No filter: the key is null and nothing else changes.
        let all = list(&mut db, &c, &t, "").unwrap();
        assert_eq!(all["filter"], Value::Null);
        assert_eq!(all["total"], 5);
        // The report and CSV carry the same rows.
        let rep = report(&mut db, &c, &t, "?field=4&value=Blue").unwrap();
        assert_eq!(ids(&rep, "rows"), [5, 2]);
        assert_eq!(rep["filter"], json!({"field":4,"value":"Blue"}));
        assert_eq!(report(&mut db, &c, &t, "").unwrap()["filter"], Value::Null);
        let csv_text = csv(&mut db, &c, &t, "?field=3&value=false").unwrap();
        let lines: Vec<_> = csv_text.1.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[1].starts_with("\"2\","));
        assert!(csv(&mut db, &c, &t, "?field=4&value=Red").is_ok());
    }

    #[test]
    fn filter_composes_with_search_sort_and_pagination() {
        let (mut db, c, t) = setup();
        kinds_form(&mut db, &c, &t);
        for i in 0..45 {
            let colour = match i % 3 {
                0 => json!("Red"),
                1 => json!("Blue"),
                _ => json!(null),
            };
            insert(
                &db,
                "inventory",
                &json!([format!("n{}", i % 2), i, null, i % 2 == 0, colour]),
            );
        }
        for dir in ["asc", "desc"] {
            let q = format!("?field=4&value=Red&sort=1&dir={dir}");
            let whole = ids(&report(&mut db, &c, &t, &q).unwrap(), "rows");
            assert_eq!(whole.len(), 15);
            let mut paged = Vec::new();
            for page in 1..=2 {
                let got = list(&mut db, &c, &t, &format!("{q}&page={page}")).unwrap();
                assert_eq!(got["total"], 15);
                paged.extend(ids(&got, "records"));
            }
            assert_eq!(paged, whole);
        }
        // q is ANDed: Red rows are i%3==0, "n1" rows are odd i.
        let got = list(&mut db, &c, &t, "?q=n1&field=4&value=Red").unwrap();
        assert_eq!(got["total"], 7);
        let got = list(&mut db, &c, &t, "?q=n1&field=3&blank=true").unwrap();
        assert_eq!(got["total"], 0);
        let got = list(&mut db, &c, &t, "?q=n1&field=4&blank=true&sort=1&page=2").unwrap();
        assert_eq!(got["total"], 7);
        assert_eq!(got["records"].as_array().unwrap().len(), 0);
        let got = list(&mut db, &c, &t, "?field=4&value=Red&page=2").unwrap();
        assert_eq!(got["records"].as_array().unwrap().len(), 0);
        assert_eq!(got["total"], 15);
        let csv_text = csv(&mut db, &c, &t, "?q=n1&field=3&value=true").unwrap();
        assert_eq!(csv_text.1.lines().count(), 1);
    }

    #[test]
    fn summary_counts_within_the_filtered_set() {
        let (mut db, c, t) = setup();
        summary_form(&mut db, &c, &t);
        insert(&db, "inventory", &json!(["a", "Red", true, "S"]));
        insert(&db, "inventory", &json!(["b", "Red", false, "L"]));
        insert(&db, "inventory", &json!(["c", "Blue", true, "L"]));
        insert(&db, "inventory", &json!(["d", null, null]));
        let all = summary(&mut db, &c, &t, "").unwrap();
        assert_eq!(all["filter"], Value::Null);
        assert_eq!(all["total"], 4);
        let red = summary(&mut db, &c, &t, "?field=1&value=Red").unwrap();
        assert_eq!(red["total"], 2);
        assert_eq!(red["filter"], json!({"field":1,"value":"Red"}));
        assert_eq!(
            red["fields"][0]["counts"],
            json!([{"value":"Red","count":2},{"value":"Green","count":0},{"value":"Blue","count":0}])
        );
        assert_eq!(
            red["fields"][1]["counts"],
            json!([{"value":true,"count":1},{"value":false,"count":1}])
        );
        let blank = summary(&mut db, &c, &t, "?field=3&blank=true").unwrap();
        assert_eq!(blank["total"], 1);
        assert_eq!(blank["filter"], json!({"field":3,"blank":true}));
        assert_eq!(
            blank["fields"][1]["counts"],
            json!([{"value":true,"count":0},{"value":false,"count":0},{"value":null,"count":1}])
        );
        let yes = summary(&mut db, &c, &t, "?q=a&field=2&value=true").unwrap();
        assert_eq!(yes["total"], 1);
        assert_eq!(yes["filter"], json!({"field":2,"value":true}));
        let none = summary(&mut db, &c, &t, "?field=2&value=false").unwrap();
        assert_eq!(none["total"], 1);
        // The summary still refuses sorting.
        for query in ["?field=1&value=Red&sort=1", "?field=1&value=Red&dir=asc"] {
            assert_eq!(summary(&mut db, &c, &t, query).unwrap_err().0, 422);
        }
    }

    #[test]
    fn filter_refuses_bad_combinations_on_every_route() {
        let (mut db, c, t) = sorted_fixture();
        let bad = [
            "?field=0&value=a",
            "?field=1&value=10",
            "?field=2&blank=true",
            "?field=5&value=1",
            "?field=6&value=Red",
            "?field=99&value=Red",
            "?field=04&value=Red",
            "?field=00&blank=true",
            "?field=-1&value=Red",
            "?field=%2B4&value=Red",
            "?field=&value=Red",
            "?field=x&value=Red",
            "?field=4.0&value=Red",
            "?field=999999999999999999999&value=Red",
            "?field=4",
            "?field=4&value=",
            "?field=4&value=red",
            "?field=4&value=Red%20",
            "?field=4&value=Green",
            "?field=4&value=Red&blank=true",
            "?field=4&blank=false",
            "?field=4&blank=",
            "?field=4&blank=1",
            "?field=4&blank=TRUE",
            "?field=3&value=True",
            "?field=3&value=yes",
            "?field=3&value=1",
            "?field=3&value=",
            "?field=3&value=true&blank=true",
            "?value=Red",
            "?blank=true",
            "?value=Red&blank=true",
            "?field=4&field=3&value=Red",
            "?field=4&value=Red&value=Blue",
            "?field=4&blank=true&blank=true",
            "?field=4&value=Red'%20OR%201=1--",
            "?field=4&value=Red%00",
            "?field=1)--&value=Red",
        ];
        for query in bad {
            for route in ["list", "report", "csv"] {
                let got = match route {
                    "list" => list(&mut db, &c, &t, query),
                    "report" => report(&mut db, &c, &t, query),
                    _ => csv(&mut db, &c, &t, query).map(|_| Value::Null),
                };
                let e = got.unwrap_err();
                assert_eq!(e.0, 422, "{route} {query}");
            }
            assert_eq!(
                summary(&mut db, &c, &t, query).unwrap_err().0,
                422,
                "{query}"
            );
        }
        for query in ["?field=4&value=Green", "?field=1&value=1"] {
            assert_eq!(
                list(&mut db, &c, &t, query).unwrap_err().1,
                "invalid filter"
            );
        }
        // A value that looks like SQL is just an unknown option, never run.
        let rows: i64 = db
            .query_row("SELECT count(*) FROM records", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 5);
    }

    #[test]
    fn filter_follows_current_options_and_is_not_audited() {
        let (mut db, c, t) = sorted_fixture();
        let viewer = session(&mut db, &c, "bob", "viewer", "inventory");
        assert_eq!(
            list(&mut db, &c, &viewer, "?field=4&value=Red").unwrap()["total"],
            1
        );
        report(&mut db, &c, &t, "?field=4&value=Blue").unwrap();
        csv(&mut db, &c, &t, "?field=3&blank=true").unwrap();
        assert_eq!(
            report(&mut db, &c, &t, "?field=4&value=Nope")
                .unwrap_err()
                .0,
            422
        );
        // A form without that option refuses it.
        db.execute("DELETE FROM records", []).unwrap();
        let form = json!({"revision":2,"title":"Inventory","fields":[
            {"label":"=Name","kind":"text","required":false},
            {"label":"Qty","kind":"number","required":false},
            {"label":"When","kind":"date","required":false},
            {"label":"Ok","kind":"checkbox","required":false},
            {"label":"Colour","kind":"choice","required":false,"options":["Blue","Green"]},
            {"label":"Parent","kind":"reference","required":false}]});
        dispatch(&mut db, &c, &t, Action::Save(form.to_string().into_bytes())).unwrap();
        assert_eq!(
            list(&mut db, &c, &t, "?field=4&value=Red").unwrap_err().0,
            422
        );
        assert_eq!(
            list(&mut db, &c, &t, "?field=4&value=Blue").unwrap()["total"],
            0
        );
        let log = dispatch(&mut db, &c, &t, Action::Audit).unwrap();
        let text = log.to_string();
        assert!(!text.contains("Blue") && !text.contains("field=") && !text.contains("filter"));
        let events = log["events"].as_array().unwrap();
        assert!(
            events
                .iter()
                .any(|e| e["action"] == "report.read" && e["ok"] == false)
        );
        assert!(
            events
                .iter()
                .any(|e| e["action"] == "report.export" && e["ok"] == true)
        );
        assert!(events.iter().all(|e| e["target"].is_null()
            || e["action"].as_str().unwrap().starts_with("form")
            || e["action"].as_str().unwrap().starts_with("record")));
    }

    fn views_post(db: &mut Connection, c: &Context, token: &str, v: Value) -> Result<Value> {
        call(db, c, token, Data::ChangeView(v.to_string().into_bytes()))
    }
    fn views_get(db: &mut Connection, c: &Context, token: &str) -> Value {
        call(db, c, token, Data::Views).unwrap()["views"].clone()
    }
    fn new_view(name: &str) -> Value {
        json!({"op":"create","name":name,"q":"","sort":{"by":"id","dir":"desc"},"filter":null})
    }
    fn view_events(db: &Connection) -> Vec<(String, bool, Option<String>, i64)> {
        let mut stmt = db
            .prepare(
                "SELECT action,ok,target,revision FROM events WHERE action LIKE 'view.%' ORDER BY id",
            )
            .unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
    }

    #[test]
    fn migration_to_schema_7_from_every_supported_version() {
        let base = include_str!("schema.sql");
        let steps = [
            include_str!("migration_003.sql"),
            include_str!("migration_004.sql"),
            include_str!("migration_005.sql"),
        ];
        let version = |db: &Connection| {
            db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
                .unwrap()
        };
        // Fresh (0), 3, 4 and 5 all end at 7 with their data kept.
        for applied in 0..=3 {
            let mut db = Connection::open_in_memory().unwrap();
            db.execute_batch(base).unwrap();
            for step in &steps[..applied] {
                db.execute_batch(step).unwrap();
            }
            db.execute(
                "INSERT INTO forms VALUES('inventory',?)",
                [titled(1, "Inventory").to_string()],
            )
            .unwrap();
            if applied == 0 {
                assert_eq!(version(&db), 0);
            }
            // A conflicting object rolls the whole upgrade back.
            db.execute_batch("CREATE TABLE saved_views(sentinel TEXT)")
                .unwrap();
            let before = version(&db);
            assert_eq!(migrate(&mut db).unwrap_err().0, 500);
            assert_eq!(version(&db), before);
            db.execute_batch("DROP TABLE saved_views").unwrap();
            migrate(&mut db).unwrap();
            migrate(&mut db).unwrap();
            assert_eq!(version(&db), 10);
            let forms: i64 = db
                .query_row("SELECT count(*) FROM forms", [], |r| r.get(0))
                .unwrap();
            assert_eq!(forms, 1);
            db.execute(
                "INSERT INTO saved_views(app,name,query,revision) VALUES('inventory','a','{}',1)",
                [],
            )
            .unwrap();
            for sql in [
                "INSERT INTO saved_views(app,name,query,revision) VALUES('inventory','a','{}',1)",
                "INSERT INTO saved_views(app,name,query,revision) VALUES('inventory','b','nope',1)",
                "INSERT INTO saved_views(app,name,query,revision) VALUES('inventory','b','{}',0)",
                "INSERT INTO saved_views(app,name,query,revision) VALUES('missing','b','{}',1)",
            ] {
                assert!(db.execute(sql, []).is_err(), "{sql}");
            }
        }
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch("PRAGMA user_version=11").unwrap();
        assert_eq!(migrate(&mut db).unwrap_err().0, 400);
        assert_eq!(version(&db), 11);
    }

    #[test]
    fn views_create_list_delete_and_isolation() {
        let (mut db, c, t) = setup();
        linked_form(&mut db, &c, &t);
        let other = session(&mut db, &c, "other", "designer", "other");
        assert_eq!(views_get(&mut db, &c, &t), json!([]));
        let mut make = |name: &str, q: &str, filter: Value| {
            views_post(
                &mut db,
                &c,
                &t,
                json!({"op":"create","name":name,"q":q,
                    "sort":{"by":0,"dir":"asc"},"filter":filter}),
            )
            .unwrap()["id"]
                .as_i64()
                .unwrap()
        };
        let red = make("beta red", "x", json!({"field":2,"value":"Red"}));
        let blank = make("Alpha", "", json!({"field":2,"blank":true}));
        let list = views_get(&mut db, &c, &t);
        assert_eq!(list[0]["name"], "Alpha");
        assert_eq!(list[1]["name"], "beta red");
        assert_eq!(
            list[1],
            json!({"id":red,"name":"beta red","q":"x","sort":{"by":0,"dir":"asc"},
                "filter":{"field":2,"value":"Red"},"revision":2,"valid":true})
        );
        assert_eq!(list[0]["filter"], json!({"field":2,"blank":true}));
        assert_eq!(list[0]["id"], blank);
        // Every app sees only its own views and cannot delete another app's.
        assert_eq!(views_get(&mut db, &c, &other), json!([]));
        assert_eq!(
            views_post(&mut db, &c, &other, json!({"op":"delete","id":red}))
                .unwrap_err()
                .0,
            404
        );
        views_post(&mut db, &c, &other, new_view("Alpha")).unwrap();
        assert_eq!(views_get(&mut db, &c, &t).as_array().unwrap().len(), 2);
        assert_eq!(
            views_post(&mut db, &c, &t, json!({"op":"delete","id":red})).unwrap(),
            json!({"ok":true})
        );
        assert_eq!(views_get(&mut db, &c, &t).as_array().unwrap().len(), 1);
        assert_eq!(
            views_post(&mut db, &c, &t, json!({"op":"delete","id":red}))
                .unwrap_err()
                .0,
            404
        );
        let id = views_post(&mut db, &c, &t, new_view("beta red")).unwrap();
        assert!(id["id"].as_i64().unwrap() > 0);
        assert_eq!(views_get(&mut db, &c, &t).as_array().unwrap().len(), 2);
    }

    #[test]
    fn views_are_designer_in_dev_only() {
        let (mut db, c, t) = setup();
        let viewer = session(&mut db, &c, "bob", "viewer", "inventory");
        let admin = session(&mut db, &c, "boss", "app-admin", "inventory");
        let id = views_post(&mut db, &c, &t, new_view("Mine")).unwrap()["id"].clone();
        for token in [&viewer, &admin] {
            assert_eq!(views_get(&mut db, &c, token)[0]["name"], "Mine");
            assert_eq!(
                views_post(&mut db, &c, token, new_view("Theirs"))
                    .unwrap_err()
                    .0,
                403
            );
            assert_eq!(
                views_post(&mut db, &c, token, json!({"op":"delete","id":id}))
                    .unwrap_err()
                    .0,
                403
            );
            // Authorization comes before parsing.
            assert_eq!(
                views_post(&mut db, &c, token, json!({"op":"nope"}))
                    .unwrap_err()
                    .0,
                403
            );
        }
        assert_eq!(views_get(&mut db, &c, &t).as_array().unwrap().len(), 1);
        // A DEV viewer granted editor access can write records, not views.
        dispatch(&mut db, &c, &admin, grant("bob", true)).unwrap();
        assert_eq!(
            db.query_row("SELECT editor FROM principals WHERE user='bob'", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap(),
            1
        );
        let form = dispatch(&mut db, &c, &viewer, Action::Read).unwrap();
        assert_eq!(form["can_write"], true);
        assert_eq!(form["editable"], false);
        assert_eq!(views_get(&mut db, &c, &viewer)[0]["name"], "Mine");
        assert_eq!(
            views_post(&mut db, &c, &viewer, new_view("Editor"))
                .unwrap_err()
                .0,
            403
        );
        assert_eq!(
            views_post(&mut db, &c, &viewer, json!({"op":"delete","id":id}))
                .unwrap_err()
                .0,
            403
        );
        assert_eq!(views_get(&mut db, &c, &t).as_array().unwrap().len(), 1);
        // The same rows are readable in UAT and PROD but never writable there.
        for env in ["UAT", "PROD"] {
            let ec = Context {
                env: env.into(),
                origin: c.origin.clone(),
                instance: c.instance.clone(),
            };
            let designer = session(&mut db, &ec, "carol", "designer", "inventory");
            assert_eq!(views_get(&mut db, &ec, &designer)[0]["name"], "Mine");
            assert_eq!(
                views_post(&mut db, &ec, &designer, new_view("Other"))
                    .unwrap_err()
                    .0,
                403,
                "{env}"
            );
            assert_eq!(
                views_post(&mut db, &ec, &designer, json!({"op":"delete","id":id}))
                    .unwrap_err()
                    .0,
                403
            );
        }
        assert_eq!(views_get(&mut db, &c, &t).as_array().unwrap().len(), 1);
    }

    #[test]
    fn views_validate_name_limit_uniqueness_and_shape() {
        let (mut db, c, t) = setup();
        linked_form(&mut db, &c, &t);
        views_post(&mut db, &c, &t, new_view("Ärger")).unwrap();
        for name in ["ärger", "ÄRGER"] {
            let e = views_post(&mut db, &c, &t, new_view(name)).unwrap_err();
            assert_eq!((e.0, e.1), (409, "view name already exists"));
        }
        for name in [
            "".to_string(),
            " x".into(),
            "x ".into(),
            "a\nb".into(),
            "\u{7f}".into(),
            "x".repeat(61),
        ] {
            assert_eq!(
                views_post(&mut db, &c, &t, new_view(&name)).unwrap_err().0,
                422,
                "{name:?}"
            );
        }
        views_post(&mut db, &c, &t, new_view(&"y".repeat(60))).unwrap();
        views_post(&mut db, &c, &t, new_view(&"ก".repeat(60))).unwrap();
        let ok = |q: Value| {
            let mut v = new_view("probe");
            for (k, x) in q.as_object().unwrap() {
                v[k] = x.clone();
            }
            v
        };
        for bad in [
            json!({"q":"x".repeat(101)}),
            json!({"q":"a\nb"}),
            json!({"q":null}),
            json!({"sort":{"by":"1","dir":"asc"}}),
            json!({"sort":{"by":"name","dir":"asc"}}),
            json!({"sort":{"by":3,"dir":"asc"}}),
            json!({"sort":{"by":-1,"dir":"asc"}}),
            json!({"sort":{"by":0,"dir":"up"}}),
            json!({"sort":{"by":0}}),
            json!({"sort":{"by":0,"dir":"asc","x":1}}),
            json!({"sort":"id"}),
            json!({"filter":{"field":0,"value":"a"}}),
            json!({"filter":{"field":2,"value":"Green"}}),
            json!({"filter":{"field":2,"value":true}}),
            json!({"filter":{"field":2,"value":"Red","blank":true}}),
            json!({"filter":{"field":2,"blank":false}}),
            json!({"filter":{"field":2}}),
            json!({"filter":{"field":9,"blank":true}}),
            json!({"filter":{"field":-1,"blank":true}}),
            json!({"filter":{"field":"2","blank":true}}),
            json!({"filter":{"field":2,"blank":true,"x":1}}),
            json!({"filter":[]}),
            json!({"extra":1}),
        ] {
            assert_eq!(
                views_post(&mut db, &c, &t, ok(bad.clone())).unwrap_err().0,
                422,
                "{bad}"
            );
        }
        for bad in [
            json!({"op":"create"}),
            json!({"op":"delete"}),
            json!({"op":"delete","id":"1"}),
            json!({"op":"delete","id":1,"x":1}),
            json!({"op":"update","id":1}),
        ] {
            assert_eq!(views_post(&mut db, &c, &t, bad).unwrap_err().0, 422);
        }
        for raw in [&b"[]"[..], b"", b"nope", b"[\"create\"]"] {
            assert_eq!(
                call(&mut db, &c, &t, Data::ChangeView(raw.to_vec()))
                    .unwrap_err()
                    .0,
                422
            );
        }
        // No filter key at all is the same as null.
        let mut bare = new_view("bare");
        bare.as_object_mut().unwrap().remove("filter");
        views_post(&mut db, &c, &t, bare).unwrap();
        assert_eq!(views_get(&mut db, &c, &t).as_array().unwrap().len(), 4);
        // The cap is 20 per app, and another app has its own.
        for n in 4..20 {
            views_post(&mut db, &c, &t, new_view(&format!("v{n}"))).unwrap();
        }
        let e = views_post(&mut db, &c, &t, new_view("one more")).unwrap_err();
        assert_eq!((e.0, e.1), (409, "too many views"));
        let other = session(&mut db, &c, "other", "designer", "other");
        views_post(&mut db, &c, &other, new_view("fresh")).unwrap();
        let id = views_get(&mut db, &c, &t)[0]["id"].clone();
        views_post(&mut db, &c, &t, json!({"op":"delete","id":id})).unwrap();
        views_post(&mut db, &c, &t, new_view("one more")).unwrap();
    }

    #[test]
    fn views_reuse_list_rules_and_flag_stale_queries() {
        let (mut db, c, t) = setup();
        let form = json!({"revision":1,"title":"Stock","fields":[
            {"label":"Name","kind":"text","required":true},
            {"label":"Colour","kind":"choice","required":false,"options":["Red","Blue"]},
            {"label":"Done","kind":"checkbox","required":false}]});
        dispatch(&mut db, &c, &t, Action::Save(form.to_string().into_bytes())).unwrap();
        let make = |db: &mut Connection, name: &str, sort: Value, filter: Value| {
            views_post(
                db,
                &c,
                &t,
                json!({"op":"create","name":name,"q":"","sort":sort,"filter":filter}),
            )
        };
        let asc = |by: i64| json!({"by":by,"dir":"asc"});
        // Same outcome as the list endpoint for the same parameters.
        for (value, kind_ok) in [
            (json!({"field":1,"value":"Blue"}), true),
            (json!({"field":2,"value":true}), true),
            (json!({"field":2,"value":"true"}), false),
            (json!({"field":1,"value":false}), false),
            (json!({"field":2,"blank":true}), true),
        ] {
            let name = value.to_string();
            let got = make(&mut db, &name, asc(0), value);
            assert_eq!(got.is_ok(), kind_ok, "{name}");
        }
        make(&mut db, "sorted", asc(2), Value::Null).unwrap();
        let blue = make(&mut db, "blue", asc(0), json!({"field":1,"value":"Blue"})).unwrap();
        assert!(
            views_get(&mut db, &c, &t)
                .as_array()
                .unwrap()
                .iter()
                .all(|v| v["valid"] == true)
        );
        // Changing options and dropping a field (no records yet) make views stale, not gone.
        let next = json!({"revision":2,"title":"Stock","fields":[
            {"label":"Name","kind":"text","required":true},
            {"label":"Colour","kind":"choice","required":false,"options":["Red","Green"]}]});
        dispatch(&mut db, &c, &t, Action::Save(next.to_string().into_bytes())).unwrap();
        fn by_name(db: &mut Connection, c: &Context, t: &str, name: &str) -> Value {
            views_get(db, c, t)
                .as_array()
                .unwrap()
                .iter()
                .find(|v| v["name"] == name)
                .unwrap()
                .clone()
        }
        assert_eq!(by_name(&mut db, &c, &t, "blue")["valid"], false);
        assert_eq!(by_name(&mut db, &c, &t, "blue")["revision"], 2);
        assert_eq!(by_name(&mut db, &c, &t, "blue")["id"], blue["id"]);
        assert_eq!(by_name(&mut db, &c, &t, "sorted")["valid"], false);
        assert_eq!(
            by_name(&mut db, &c, &t, r#"{"blank":true,"field":2}"#)["valid"],
            false
        );
        assert_eq!(
            by_name(&mut db, &c, &t, r#"{"field":1,"value":"Blue"}"#)["valid"],
            false
        );
        // A saved view keeps working once the form fits again.
        let back = json!({"revision":3,"title":"Stock","fields":form["fields"]});
        dispatch(&mut db, &c, &t, Action::Save(back.to_string().into_bytes())).unwrap();
        assert_eq!(by_name(&mut db, &c, &t, "blue")["valid"], true);
        // Corrupt rows degrade to invalid instead of failing the list.
        db.execute(
            "UPDATE saved_views SET query='{\"x\":1}' WHERE id=?",
            [blue["id"].as_i64()],
        )
        .unwrap();
        assert_eq!(by_name(&mut db, &c, &t, "blue")["valid"], false);
    }

    #[test]
    fn restore_leaves_saved_views_and_marks_unfit_views_invalid() {
        let (mut db, c, t) = setup();
        let fitted = json!({"revision":1,"title":"Stock","fields":[
            {"label":"Name","kind":"text","required":true},
            {"label":"Colour","kind":"choice","required":false,"options":["Red","Blue"]}]});
        dispatch(
            &mut db,
            &c,
            &t,
            Action::Save(fitted.to_string().into_bytes()),
        )
        .unwrap();
        views_post(
            &mut db,
            &c,
            &t,
            json!({"op":"create","name":"blue","q":"","sort":{"by":0,"dir":"asc"},
                "filter":{"field":1,"value":"Blue"}}),
        )
        .unwrap();
        assert_eq!(views_get(&mut db, &c, &t)[0]["valid"], true);
        let view_rows = |db: &Connection| {
            db.prepare(
                "SELECT id,app,name,query,revision,ifnull(user,''),at FROM saved_views ORDER BY id",
            )
            .unwrap()
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, i64>(6)?,
                ))
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
        };
        let kept = view_rows(&db);
        assert_eq!(kept.len(), 1);
        // Restore the starter form, which has no Colour field, so the stored filter no longer fits.
        assert_eq!(
            restore(&mut db, &c, &t, &back(2, 1)).unwrap(),
            json!({"ok":true,"revision":3})
        );
        assert_eq!(view_rows(&db), kept, "restore changed saved_views");
        let listed = views_get(&mut db, &c, &t);
        assert_eq!(listed.as_array().unwrap().len(), 1);
        assert_eq!(listed[0]["name"], "blue");
        assert_eq!(listed[0]["valid"], false);
        // The dropped field is not replaced by whatever now sits at its position.
        assert_eq!(listed[0]["filter"], json!({"field":-1,"value":"Blue"}));
        // Restoring brings the same field ID back, and the view with it.
        restore(&mut db, &c, &t, &back(3, 2)).unwrap();
        let listed = views_get(&mut db, &c, &t);
        assert_eq!(listed[0]["valid"], true);
        assert_eq!(listed[0]["filter"], json!({"field":1,"value":"Blue"}));
    }

    #[test]
    fn views_audit_names_nothing_and_commits_refusals() {
        let (mut db, c, t) = setup();
        linked_form(&mut db, &c, &t);
        let viewer = session(&mut db, &c, "bob", "viewer", "inventory");
        let secret = "Secret name Quux";
        let made = views_post(
            &mut db,
            &c,
            &t,
            json!({"op":"create","name":secret,"q":"needle-q","sort":{"by":0,"dir":"asc"},
                "filter":{"field":2,"value":"Red"}}),
        )
        .unwrap();
        let id = made["id"].as_i64().unwrap();
        views_post(&mut db, &c, &t, new_view(&secret.to_lowercase())).unwrap_err();
        views_post(&mut db, &c, &t, json!({"op":"create","name":"x"})).unwrap_err();
        views_post(&mut db, &c, &t, json!({"op":"delete","id":9999})).unwrap_err();
        views_post(&mut db, &c, &viewer, new_view("nope")).unwrap_err();
        views_post(&mut db, &c, &viewer, json!({"op":"delete","id":id})).unwrap_err();
        views_post(&mut db, &c, &t, json!({"op":"delete","id":id})).unwrap();
        assert_eq!(
            view_events(&db),
            vec![
                ("view.create".into(), true, Some(id.to_string()), 2),
                ("view.create".into(), false, None, 2),
                ("view.create".into(), false, None, 2),
                ("view.delete".into(), false, Some("9999".into()), 2),
                ("view.create".into(), false, None, 2),
                ("view.delete".into(), false, Some(id.to_string()), 2),
                ("view.delete".into(), true, Some(id.to_string()), 2),
            ]
        );
        let all: String = db
            .prepare("SELECT app||user||action||ifnull(target,'') FROM events")
            .unwrap()
            .query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
            .join("\n");
        let log = dispatch(&mut db, &c, &t, Action::Audit)
            .unwrap()
            .to_string();
        for text in [&all, &log] {
            let text = text.to_lowercase();
            assert!(!text.contains("quux") && !text.contains("needle") && !text.contains("red"));
        }
        // A failed audit write rolls the change back.
        db.execute_batch(
            "CREATE TRIGGER no_log BEFORE INSERT ON events BEGIN SELECT RAISE(ABORT,'fail'); END;",
        )
        .unwrap();
        assert_eq!(
            views_post(&mut db, &c, &t, new_view("late")).unwrap_err().0,
            500
        );
        assert_eq!(views_get(&mut db, &c, &t), json!([]));
    }

    fn import_csv(db: &mut Connection, c: &Context, token: &str, v: &Value) -> Result<Value> {
        call(db, c, token, Data::ImportCsv(v.to_string().into_bytes()))
    }
    fn csv_form(db: &mut Connection, c: &Context, token: &str) {
        let form = json!({"revision":1,"title":"Inventory","fields":[
            {"label":"Name","kind":"text","required":true},
            {"label":"Qty","kind":"number","required":false},
            {"label":"When","kind":"date","required":false},
            {"label":"Ok","kind":"checkbox","required":false},
            {"label":"Colour","kind":"choice","required":false,"options":["Red","Blue"]},
            {"label":"Parent","kind":"reference","required":false}]});
        dispatch(db, c, token, Action::Save(form.to_string().into_bytes())).unwrap();
    }
    /// Every record of the app as its positional values, in ID order.
    fn bodies(db: &Connection, app: &str) -> Vec<String> {
        let form = load(db, app).unwrap();
        db.prepare("SELECT body FROM records WHERE app=? ORDER BY id")
            .unwrap()
            .query_map([app], |r| r.get::<_, String>(0))
            .unwrap()
            .map(|body| json!(fields::project(&form, &body.unwrap()).unwrap()).to_string())
            .collect()
    }

    #[test]
    fn csv_import_previews_then_appends_without_touching_existing_rows() {
        let (mut db, c, t) = setup();
        csv_form(&mut db, &c, &t);
        let kept = change(
            &mut db,
            &c,
            &t,
            json!({"op":"create","revision":2,"values":["kept",1,null,true,"Red",null]}),
        )
        .unwrap()["id"]
            .clone();
        let csv = "Name,Qty,When,Ok,Colour,Parent\n\
            \"say \"\"hi\"\", there\",2.5,2026-01-02,Yes,Red,\n\
            second,,,No,Blue,\n";
        let preview = import_csv(&mut db, &c, &t, &json!({"csv":csv})).unwrap();
        assert_eq!(preview["count"], 2);
        assert_eq!(preview["revision"], 2);
        assert_eq!(preview["ignored_id_column"], false);
        assert_eq!(total(&db, "inventory"), 1);
        let applied = import_csv(
            &mut db,
            &c,
            &t,
            &json!({"csv":csv,"token":preview["token"]}),
        )
        .unwrap();
        assert_eq!(applied, json!({"ok":true,"imported":2,"revision":2}));
        assert_eq!(total(&db, "inventory"), 3);
        let rows = bodies(&db, "inventory");
        assert_eq!(
            rows[0],
            json!(["kept", 1, null, true, "Red", null]).to_string()
        );
        assert_eq!(
            serde_json::from_str::<Value>(&rows[1]).unwrap()[0],
            "say \"hi\", there"
        );
        assert_eq!(
            serde_json::from_str::<Value>(&rows[2]).unwrap(),
            json!(["second", null, null, false, "Blue", null])
        );
        let listed = call(&mut db, &c, &t, Data::List(Default::default())).unwrap();
        assert_eq!(listed["records"][2]["id"], kept);
        let log = dispatch(&mut db, &c, &t, Action::Audit)
            .unwrap()
            .to_string();
        assert!(
            log.contains("record.import_csv.preview") && log.contains("record.import_csv.apply")
        );
        assert!(!log.contains("say") && !log.contains("second") && !log.contains("kept"));
    }

    #[test]
    fn csv_import_reads_bom_crlf_quotes_and_optional_id() {
        let (mut db, c, t) = setup();
        csv_form(&mut db, &c, &t);
        let csv = "\u{feff}\"Name\",\"Qty\",\"When\",\"Ok\",\"Colour\",\"Parent\"\r\n\
            \"say \"\"hi\"\", there\",\"1\",\"\",\"true\",\"Red\",\"\"\r\n";
        let preview = import_csv(&mut db, &c, &t, &json!({"csv":csv})).unwrap();
        assert_eq!(preview["ignored_id_column"], false);
        import_csv(
            &mut db,
            &c,
            &t,
            &json!({"csv":csv,"token":preview["token"]}),
        )
        .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&bodies(&db, "inventory")[0]).unwrap()[0],
            "say \"hi\", there"
        );
        // Quoted newlines parse, then text validation refuses the control character.
        let broken = "Name,Qty,When,Ok,Colour,Parent\n\"line\nbreak\",,,,,\n";
        let err = import_csv(&mut db, &c, &t, &json!({"csv":broken})).unwrap_err();
        assert_eq!((err.0, err.1), (422, "csv row failed form validation"));
        assert!(!err.1.contains("line") && !err.1.contains("break"));
        assert_eq!(total(&db, "inventory"), 1);

        let with_id = "ID,Name,Qty,When,Ok,Colour,Parent\n9,from-id,,,,,\n";
        let preview = import_csv(&mut db, &c, &t, &json!({"csv":with_id})).unwrap();
        assert_eq!(preview["ignored_id_column"], true);
        assert_eq!(preview["count"], 1);
        import_csv(
            &mut db,
            &c,
            &t,
            &json!({"csv":with_id,"token":preview["token"]}),
        )
        .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&bodies(&db, "inventory")[1]).unwrap()[0],
            "from-id"
        );
    }

    #[test]
    fn csv_import_round_trips_report_csv_export() {
        let (mut db, c, t) = setup();
        csv_form(&mut db, &c, &t);
        let parent = change(
            &mut db,
            &c,
            &t,
            json!({"op":"create","revision":2,"values":["parent",1,null,true,"Red",null]}),
        )
        .unwrap()["id"]
            .as_i64()
            .unwrap();
        change(
            &mut db,
            &c,
            &t,
            json!({"op":"create","revision":2,"values":["child",2.5,"2026-01-02",false,"Blue",parent]}),
        )
        .unwrap();
        let (_, exported) = csv(&mut db, &c, &t, "").unwrap();
        assert!(exported.starts_with('\u{feff}'));
        assert!(exported.contains("#"));
        let preview = import_csv(&mut db, &c, &t, &json!({"csv":exported})).unwrap();
        assert_eq!(preview["count"], 2);
        assert_eq!(preview["ignored_id_column"], true);
        import_csv(
            &mut db,
            &c,
            &t,
            &json!({"csv":exported,"token":preview["token"]}),
        )
        .unwrap();
        assert_eq!(total(&db, "inventory"), 4);
        let rows = bodies(&db, "inventory");
        let first: Value = serde_json::from_str(&rows[0]).unwrap();
        let copied: Value = serde_json::from_str(&rows[3]).unwrap();
        assert_eq!(copied[0], first[0]);
        assert_eq!(copied[3], first[3]);
        assert_eq!(copied[4], first[4]);
        let child: Value = serde_json::from_str(&rows[1]).unwrap();
        let copied_child: Value = serde_json::from_str(&rows[2]).unwrap();
        assert_eq!(copied_child[0], child[0]);
        assert_eq!(copied_child[5], parent);
    }

    #[test]
    fn csv_import_accepts_checkbox_spellings_and_hashed_references() {
        let (mut db, c, t) = setup();
        csv_form(&mut db, &c, &t);
        let parent = change(
            &mut db,
            &c,
            &t,
            json!({"op":"create","revision":2,"values":["parent",null,null,null,null,null]}),
        )
        .unwrap()["id"]
            .as_i64()
            .unwrap();
        for (i, flag) in ["Yes", "No", "true", "false", "1", "0", "YES", "FALSE"]
            .into_iter()
            .enumerate()
        {
            let csv = format!("Name,Qty,When,Ok,Colour,Parent\nrow{i},,,{flag},,\n");
            let preview = import_csv(&mut db, &c, &t, &json!({"csv":csv})).unwrap();
            import_csv(
                &mut db,
                &c,
                &t,
                &json!({"csv":csv,"token":preview["token"]}),
            )
            .unwrap();
        }
        let flags: Vec<Value> = bodies(&db, "inventory")
            .into_iter()
            .skip(1)
            .map(|body| serde_json::from_str::<Value>(&body).unwrap()[3].clone())
            .collect();
        assert_eq!(
            flags,
            vec![
                json!(true),
                json!(false),
                json!(true),
                json!(false),
                json!(true),
                json!(false),
                json!(true),
                json!(false)
            ]
        );
        for cell in [format!("#{parent}"), parent.to_string()] {
            let csv = format!("Name,Qty,When,Ok,Colour,Parent\nref,,,,,{cell}\n");
            let preview = import_csv(&mut db, &c, &t, &json!({"csv":csv})).unwrap();
            import_csv(
                &mut db,
                &c,
                &t,
                &json!({"csv":csv,"token":preview["token"]}),
            )
            .unwrap();
        }
        let refs: Vec<Value> = bodies(&db, "inventory")
            .into_iter()
            .rev()
            .take(2)
            .map(|body| serde_json::from_str::<Value>(&body).unwrap()[5].clone())
            .collect();
        assert_eq!(refs, vec![json!(parent), json!(parent)]);
        let missing = "Name,Qty,When,Ok,Colour,Parent\nbad,,,,,#999\n";
        let err = import_csv(&mut db, &c, &t, &json!({"csv":missing})).unwrap_err();
        assert_eq!(err.0, 422);
        assert_eq!(err.1, "referenced record does not exist");
        assert!(!err.1.contains("999") && !err.1.contains("bad"));
        assert_eq!(total(&db, "inventory"), 11);
    }

    #[test]
    fn csv_import_rejects_bad_input_without_writing_rows() {
        let (mut db, c, t) = setup();
        csv_form(&mut db, &c, &t);
        change(
            &mut db,
            &c,
            &t,
            json!({"op":"create","revision":2,"values":["kept",null,null,null,null,null]}),
        )
        .unwrap();
        let before = bodies(&db, "inventory");
        let header = "Name,Qty,When,Ok,Colour,Parent\n";
        let cases = [
            (
                format!("{header}ok,nope,,,,\n"),
                422,
                "invalid number in csv",
            ),
            (
                format!("{header}ok,,,maybe,,\n"),
                422,
                "invalid checkbox in csv",
            ),
            (
                format!("{header},,,,,\n"),
                422,
                "csv row failed form validation",
            ),
            (
                format!("{header}ok,,,,Green,\n"),
                422,
                "csv row failed form validation",
            ),
            (
                "Wrong,Qty,When,Ok,Colour,Parent\nok,,,,,\n".into(),
                422,
                "csv headers do not match form fields",
            ),
            (
                format!("{header}ok,1\n"),
                422,
                "csv row column count mismatch",
            ),
            (format!("{header}\"unclosed\n"), 422, "invalid csv syntax"),
            (format!("{header}\"ok\"x,,,,,\n"), 422, "invalid csv syntax"),
            (header.into(), 422, "csv has no records"),
            (
                format!(
                    "{header}{}",
                    (0..101).map(|i| format!("r{i},,,,,\n")).collect::<String>()
                ),
                422,
                "csv import is limited to 100 rows",
            ),
            (
                "x".repeat(24_001),
                413,
                "csv import is larger than 24000 bytes",
            ),
            (
                format!("{header}ok,,,,,nope\n"),
                422,
                "invalid reference in csv",
            ),
        ];
        for (csv, status, message) in cases {
            let err = import_csv(&mut db, &c, &t, &json!({"csv":csv})).unwrap_err();
            assert_eq!((err.0, err.1), (status, message), "{message}");
            assert!(
                !err.1.contains("nope")
                    && !err.1.contains("maybe")
                    && !err.1.contains("Green")
                    && !err.1.contains("unclosed")
                    && !err.1.contains("Wrong")
            );
        }
        assert_eq!(
            import_csv(&mut db, &c, &t, &json!({"csv":header,"extra":1}))
                .unwrap_err()
                .0,
            422
        );
        assert_eq!(bodies(&db, "inventory"), before);
        let log = dispatch(&mut db, &c, &t, Action::Audit)
            .unwrap()
            .to_string();
        assert!(log.contains("record.import_csv.preview"));
        assert!(!log.contains("nope") && !log.contains("maybe") && !log.contains("Green"));
    }

    #[test]
    fn csv_import_tokens_are_single_use_and_not_cross_replayed() {
        let (mut db, c, t) = setup();
        csv_form(&mut db, &c, &t);
        change(
            &mut db,
            &c,
            &t,
            json!({"op":"create","revision":2,"values":["kept",null,null,null,null,null]}),
        )
        .unwrap();
        let csv = "Name,Qty,When,Ok,Colour,Parent\nfresh,,,,,\n";
        let preview = import_csv(&mut db, &c, &t, &json!({"csv":csv})).unwrap();
        let commit = json!({"csv":csv,"token":preview["token"]});
        let changed =
            json!({"csv":"Name,Qty,When,Ok,Colour,Parent\nother,,,,,\n","token":preview["token"]});
        assert_eq!(import_csv(&mut db, &c, &t, &changed).unwrap_err().0, 409);
        import_csv(&mut db, &c, &t, &commit).unwrap();
        assert_eq!(import_csv(&mut db, &c, &t, &commit).unwrap_err().0, 409);

        let preview = import_csv(&mut db, &c, &t, &json!({"csv":csv})).unwrap();
        db.execute("UPDATE import_previews SET expires=unixepoch()", [])
            .unwrap();
        assert_eq!(
            import_csv(
                &mut db,
                &c,
                &t,
                &json!({"csv":csv,"token":preview["token"]})
            )
            .unwrap_err()
            .0,
            409
        );

        let preview = import_csv(&mut db, &c, &t, &json!({"csv":csv})).unwrap();
        let mut form = dispatch(&mut db, &c, &t, Action::Read).unwrap();
        for key in ["app", "user", "editable", "is_admin", "can_write"] {
            form.as_object_mut().unwrap().remove(key);
        }
        dispatch(&mut db, &c, &t, Action::Save(form.to_string().into_bytes())).unwrap();
        assert_eq!(
            import_csv(
                &mut db,
                &c,
                &t,
                &json!({"csv":csv,"token":preview["token"]})
            )
            .unwrap_err()
            .0,
            409
        );

        let package = export(&mut db, &c, &t).unwrap();
        let json_preview = import(&mut db, &c, &t, &json!({"package":package})).unwrap();
        assert_eq!(
            import_csv(
                &mut db,
                &c,
                &t,
                &json!({"csv":csv,"token":json_preview["token"]})
            )
            .unwrap_err()
            .0,
            409
        );
        let csv_preview = import_csv(&mut db, &c, &t, &json!({"csv":csv})).unwrap();
        assert_eq!(
            import(
                &mut db,
                &c,
                &t,
                &json!({"package":package,"token":csv_preview["token"]})
            )
            .unwrap_err()
            .0,
            409
        );
        assert_eq!(total(&db, "inventory"), 2);
    }

    #[test]
    fn csv_import_permissions_match_json_import() {
        let (mut db, mut c, t) = setup();
        csv_form(&mut db, &c, &t);
        let viewer = session(&mut db, &c, "bob", "viewer", "inventory");
        let admin = session(&mut db, &c, "boss", "app-admin", "inventory");
        let csv = "Name,Qty,When,Ok,Colour,Parent\nperm,,,,,\n";
        let ask = json!({"csv":csv});
        for token in [&viewer, &admin] {
            assert_eq!(import_csv(&mut db, &c, token, &ask).unwrap_err().0, 403);
        }
        dispatch(&mut db, &c, &admin, grant("bob", true)).unwrap();
        let preview = import_csv(&mut db, &c, &viewer, &ask).unwrap();
        assert_eq!(preview["count"], 1);
        import_csv(
            &mut db,
            &c,
            &viewer,
            &json!({"csv":csv,"token":preview["token"]}),
        )
        .unwrap();
        dispatch(&mut db, &c, &admin, grant("bob", false)).unwrap();
        assert_eq!(import_csv(&mut db, &c, &viewer, &ask).unwrap_err().0, 403);
        for env in ["UAT", "PROD"] {
            c.env = env.into();
            assert_eq!(import_csv(&mut db, &c, &t, &ask).unwrap_err().0, 403);
        }
        c.env = "DEV".into();
        assert_eq!(total(&db, "inventory"), 1);
        let log = dispatch(&mut db, &c, &t, Action::Audit)
            .unwrap()
            .to_string();
        assert!(!log.contains("perm"));
        let events = dispatch(&mut db, &c, &t, Action::Audit).unwrap();
        assert!(
            events["events"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|e| e["action"]
                    .as_str()
                    .is_some_and(|a| a.starts_with("record.import_csv")))
                .all(|e| e["target"].is_null() && e["revision"] == 2)
        );
    }

    fn events_text(db: &Connection) -> String {
        let mut stmt = db
            .prepare("SELECT app,user,action,revision,ok,target FROM events")
            .unwrap();
        stmt.query_map([], |r| {
            Ok(format!(
                "{} {} {} {} {} {:?}",
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, bool>(4)?,
                r.get::<_, Option<String>>(5)?
            ))
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap()
        .join("\n")
    }
    fn member_events(db: &Connection, action: &str) -> Vec<(Option<String>, bool, i64)> {
        let mut stmt = db
            .prepare("SELECT target,ok,revision FROM events WHERE action=? ORDER BY id")
            .unwrap();
        stmt.query_map([action], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
    }

    #[test]
    fn members_list_and_grant_stay_unchanged() {
        let (mut db, c, t) = setup();
        let admin = session(&mut db, &c, "boss", "app-admin", "inventory");
        let viewer = session(&mut db, &c, "bob", "viewer", "inventory");
        let listed = call(&mut db, &c, &admin, Data::Members).unwrap();
        assert_eq!(listed["manageable"], true);
        assert!(
            listed["members"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["user"] == "bob" && m["role"] == "viewer" && m["editor"] == false)
        );
        assert_eq!(call(&mut db, &c, &t, Data::Members).unwrap_err().0, 403);
        dispatch(&mut db, &c, &admin, grant("bob", true)).unwrap();
        let form = dispatch(&mut db, &c, &viewer, Action::Read).unwrap();
        assert_eq!(form["can_write"], true);
        dispatch(&mut db, &c, &admin, grant("bob", false)).unwrap();
        assert_eq!(
            dispatch(&mut db, &c, &viewer, Action::Read).unwrap()["can_write"],
            false
        );
        assert_eq!(
            db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            10
        );
    }

    #[test]
    fn app_admin_creates_viewers_who_sign_in_with_the_issued_key() {
        let (mut db, c, t) = setup();
        let admin = session(&mut db, &c, "boss", "app-admin", "inventory");
        let mut keys = Vec::new();
        let read_only = dispatch(
            &mut db,
            &c,
            &admin,
            manage(json!({"op":"create","user":"jane","editor":false})),
        )
        .unwrap();
        assert_eq!(read_only["ok"], true);
        assert_eq!(read_only["user"], "jane");
        let jane_key = read_only["key"].as_str().unwrap().to_string();
        assert_eq!(jane_key.len(), 64);
        keys.push(jane_key.clone());
        let jane = login(&mut db, &jane_key).unwrap();
        let form = dispatch(&mut db, &c, &jane, Action::Read).unwrap();
        assert_eq!(form["user"], "jane");
        assert_eq!(form["can_write"], false);
        assert_eq!(
            change(
                &mut db,
                &c,
                &jane,
                json!({"op":"create","revision":1,"values":["Sample"]})
            )
            .unwrap_err()
            .0,
            403
        );
        let editor = dispatch(
            &mut db,
            &c,
            &admin,
            manage(json!({"op":"create","user":"erin","editor":true})),
        )
        .unwrap();
        let erin_key = editor["key"].as_str().unwrap().to_string();
        keys.push(erin_key.clone());
        let erin = login(&mut db, &erin_key).unwrap();
        assert_eq!(
            dispatch(&mut db, &c, &erin, Action::Read).unwrap()["can_write"],
            true
        );
        change(
            &mut db,
            &c,
            &erin,
            json!({"op":"create","revision":1,"values":["Edited"]}),
        )
        .unwrap();
        let listed = call(&mut db, &c, &admin, Data::Members).unwrap();
        let members = listed["members"].as_array().unwrap();
        assert!(
            members
                .iter()
                .any(|m| m["user"] == "jane" && m["role"] == "viewer" && m["editor"] == false)
        );
        assert!(
            members
                .iter()
                .any(|m| m["user"] == "erin" && m["role"] == "viewer" && m["editor"] == true)
        );
        let taken = dispatch(
            &mut db,
            &c,
            &admin,
            manage(json!({"op":"create","user":"jane","editor":false})),
        )
        .unwrap_err();
        assert_eq!((taken.0, taken.1), (409, "user name is not available"));
        session(&mut db, &c, "lead", "designer", "orders");
        session(&mut db, &c, "other", "viewer", "orders");
        let cross = dispatch(
            &mut db,
            &c,
            &admin,
            manage(json!({"op":"create","user":"other","editor":false})),
        )
        .unwrap_err();
        assert_eq!((cross.0, cross.1), (409, "user name is not available"));
        let designer = dispatch(
            &mut db,
            &c,
            &admin,
            manage(json!({"op":"create","user":"alice","editor":false})),
        )
        .unwrap_err();
        assert_eq!(
            (designer.0, designer.1),
            (409, "user name is not available")
        );
        for bad in ["", "Bad", "../x", &"a".repeat(49)] {
            let err = dispatch(
                &mut db,
                &c,
                &admin,
                manage(json!({"op":"create","user":bad,"editor":false})),
            )
            .unwrap_err();
            assert_eq!((err.0, err.1), (422, "invalid user identifier"), "{bad}");
        }
        for body in [
            json!({"op":"create","user":"kim"}),
            json!({"op":"create","user":"kim","editor":false,"extra":1}),
            json!({"op":"rename","user":"kim"}),
            json!({"user":"kim","editor":false}),
        ] {
            let err = dispatch(&mut db, &c, &admin, manage(body)).unwrap_err();
            assert_eq!((err.0, err.1), (422, "invalid member management request"));
        }
        let err = dispatch(
            &mut db,
            &c,
            &admin,
            Action::Data(Data::Manage(b"{".to_vec())),
        )
        .unwrap_err();
        assert_eq!((err.0, err.1), (422, "invalid member management request"));
        let created = member_events(&db, "member.create");
        assert!(
            created
                .iter()
                .any(|(target, ok, rev)| { target.as_deref() == Some("jane") && *ok && *rev == 1 })
        );
        assert!(
            created
                .iter()
                .any(|(target, ok, _)| { target.as_deref() == Some("erin") && *ok })
        );
        assert!(
            created
                .iter()
                .any(|(target, ok, _)| target.is_none() && !*ok)
        );
        assert!(
            member_events(&db, "member.manage")
                .iter()
                .all(|(_, ok, rev)| !*ok && *rev == 1)
        );
        let log = events_text(&db);
        assert!(!log.contains(&jane_key) && !log.contains(&erin_key));
        let audit = dispatch(&mut db, &c, &t, Action::Audit)
            .unwrap()
            .to_string();
        for key in keys {
            assert!(!audit.contains(&key));
        }
    }

    #[test]
    fn create_refuses_when_the_app_already_has_fifty_principals() {
        let (mut db, c, _) = setup();
        let admin = session(&mut db, &c, "boss", "app-admin", "inventory");
        let existing: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM principals WHERE app='inventory'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        for i in existing..50 {
            let mut digest = vec![0u8; 32];
            digest[0] = i as u8;
            digest[1] = 7;
            db.execute(
                "INSERT INTO principals(user,role,app,digest,app_admin,editor)
                VALUES(?,'viewer','inventory',?,0,0)",
                params![format!("p{i:02}"), digest],
            )
            .unwrap();
        }
        let full = dispatch(
            &mut db,
            &c,
            &admin,
            manage(json!({"op":"create","user":"overflow","editor":false})),
        )
        .unwrap_err();
        assert_eq!((full.0, full.1), (409, "too many app members"));
        db.execute("DELETE FROM principals WHERE user='p49'", [])
            .unwrap();
        let created = dispatch(
            &mut db,
            &c,
            &admin,
            manage(json!({"op":"create","user":"overflow","editor":false})),
        )
        .unwrap();
        assert_eq!(created["user"], "overflow");
        assert!(!events_text(&db).contains(created["key"].as_str().unwrap()));
    }

    #[test]
    fn rotate_and_remove_invalidate_keys_sessions_and_previews() {
        let (mut db, c, t) = setup();
        let admin = session(&mut db, &c, "boss", "app-admin", "inventory");
        let created = dispatch(
            &mut db,
            &c,
            &admin,
            manage(json!({"op":"create","user":"jane","editor":true})),
        )
        .unwrap();
        let old_key = created["key"].as_str().unwrap().to_string();
        let jane = login(&mut db, &old_key).unwrap();
        let package = export(&mut db, &c, &jane).unwrap();
        import(&mut db, &c, &jane, &json!({"package":package})).unwrap();
        assert_eq!(
            db.query_row(
                "SELECT COUNT(*) FROM import_previews WHERE user='jane'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            1
        );
        let rotated = dispatch(
            &mut db,
            &c,
            &admin,
            manage(json!({"op":"rotate","user":"jane"})),
        )
        .unwrap();
        let new_key = rotated["key"].as_str().unwrap().to_string();
        assert_ne!(old_key, new_key);
        assert_eq!(login(&mut db, &old_key).unwrap_err().0, 401);
        assert_eq!(
            dispatch(&mut db, &c, &jane, Action::Read).unwrap_err().0,
            401
        );
        let jane = login(&mut db, &new_key).unwrap();
        assert_eq!(
            dispatch(&mut db, &c, &jane, Action::Read).unwrap()["user"],
            "jane"
        );
        let package = export(&mut db, &c, &jane).unwrap();
        import(&mut db, &c, &jane, &json!({"package":package})).unwrap();
        dispatch(
            &mut db,
            &c,
            &admin,
            manage(json!({"op":"remove","user":"jane"})),
        )
        .unwrap();
        assert_eq!(
            dispatch(&mut db, &c, &jane, Action::Read).unwrap_err().0,
            401
        );
        assert_eq!(login(&mut db, &new_key).unwrap_err().0, 401);
        assert_eq!(
            db.query_row(
                "SELECT COUNT(*) FROM import_previews WHERE user='jane'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
        assert_eq!(
            db.query_row(
                "SELECT COUNT(*) FROM principals WHERE user='jane'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
        assert!(
            member_events(&db, "member.create")
                .iter()
                .any(|(target, ok, _)| target.as_deref() == Some("jane") && *ok)
        );
        assert!(
            member_events(&db, "member.rotate_key")
                .iter()
                .any(|(target, ok, rev)| target.as_deref() == Some("jane") && *ok && *rev == 1)
        );
        assert!(
            member_events(&db, "member.remove")
                .iter()
                .any(|(target, ok, rev)| target.as_deref() == Some("jane") && *ok && *rev == 1)
        );
        let again = dispatch(
            &mut db,
            &c,
            &admin,
            manage(json!({"op":"create","user":"jane","editor":false})),
        )
        .unwrap();
        let again_key = again["key"].as_str().unwrap().to_string();
        login(&mut db, &again_key).unwrap();
        let log = events_text(&db);
        for key in [&old_key, &new_key, &again_key] {
            assert!(!log.contains(key));
        }
        let audit = dispatch(&mut db, &c, &t, Action::Audit)
            .unwrap()
            .to_string();
        assert!(audit.contains("member.create"));
        assert!(audit.contains("member.rotate_key"));
        assert!(audit.contains("member.remove"));
        for key in [&old_key, &new_key, &again_key] {
            assert!(!audit.contains(key));
        }
        for bad in ["", "Bad", "../x", &"a".repeat(49)] {
            assert_eq!(
                dispatch(
                    &mut db,
                    &c,
                    &admin,
                    manage(json!({"op":"rotate","user":bad}))
                )
                .unwrap_err()
                .0,
                422,
                "{bad}"
            );
            assert_eq!(
                dispatch(
                    &mut db,
                    &c,
                    &admin,
                    manage(json!({"op":"remove","user":bad}))
                )
                .unwrap_err()
                .0,
                422,
                "{bad}"
            );
        }
        assert!(
            member_events(&db, "member.rotate_key")
                .iter()
                .any(|(target, ok, _)| target.is_none() && !*ok)
        );
    }

    #[test]
    fn member_manage_is_dev_app_admin_only() {
        let (mut db, mut c, t) = setup();
        let admin = session(&mut db, &c, "boss", "app-admin", "inventory");
        let viewer = session(&mut db, &c, "bob", "viewer", "inventory");
        let plain = session(&mut db, &c, "pat", "viewer", "inventory");
        dispatch(&mut db, &c, &admin, grant("bob", true)).unwrap();
        session(&mut db, &c, "peer", "app-admin", "inventory");
        session(&mut db, &c, "lead", "designer", "orders");
        session(&mut db, &c, "far", "viewer", "orders");
        let create = manage(json!({"op":"create","user":"jane","editor":false}));
        let rotate = manage(json!({"op":"rotate","user":"bob"}));
        let remove = manage(json!({"op":"remove","user":"bob"}));
        for token in [&t, &viewer, &plain] {
            for action in [
                manage(json!({"op":"create","user":"jane","editor":false})),
                manage(json!({"op":"rotate","user":"bob"})),
                manage(json!({"op":"remove","user":"bob"})),
            ] {
                assert_eq!(dispatch(&mut db, &c, token, action).unwrap_err().0, 403);
            }
        }
        for who in ["boss", "alice", "peer", "far", "missing"] {
            assert_eq!(
                dispatch(
                    &mut db,
                    &c,
                    &admin,
                    manage(json!({"op":"rotate","user":who}))
                )
                .unwrap_err()
                .0,
                403,
                "{who}"
            );
            assert_eq!(
                dispatch(
                    &mut db,
                    &c,
                    &admin,
                    manage(json!({"op":"remove","user":who}))
                )
                .unwrap_err()
                .0,
                403,
                "{who}"
            );
        }
        assert_eq!(
            dispatch(
                &mut db,
                &c,
                &admin,
                manage(json!({"op":"create","user":"boss","editor":false}))
            )
            .unwrap_err()
            .0,
            403
        );
        for env in ["UAT", "PROD"] {
            c.env = env.into();
            assert_eq!(
                dispatch(
                    &mut db,
                    &c,
                    &admin,
                    manage(json!({"op":"create","user":"jane","editor":false}))
                )
                .unwrap_err()
                .0,
                403,
                "{env}"
            );
            assert_eq!(
                dispatch(
                    &mut db,
                    &c,
                    &admin,
                    manage(json!({"op":"rotate","user":"bob"}))
                )
                .unwrap_err()
                .0,
                403,
                "{env}"
            );
            assert_eq!(
                dispatch(
                    &mut db,
                    &c,
                    &admin,
                    manage(json!({"op":"remove","user":"bob"}))
                )
                .unwrap_err()
                .0,
                403,
                "{env}"
            );
        }
        c.env = "DEV".into();
        dispatch(&mut db, &c, &admin, create).unwrap();
        dispatch(&mut db, &c, &admin, rotate).unwrap();
        dispatch(&mut db, &c, &admin, remove).unwrap();
        assert_eq!(
            db.query_row(
                "SELECT COUNT(*) FROM principals WHERE user='bob'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
        let refused = member_events(&db, "member.create");
        assert!(
            refused
                .iter()
                .any(|(target, ok, _)| { target.as_deref() == Some("jane") && !*ok })
        );
        assert!(
            member_events(&db, "member.rotate_key")
                .iter()
                .any(|(target, ok, _)| target.as_deref() == Some("alice") && !*ok)
        );
    }

    /// Save a form with records present; the revision is read from the stored form.
    fn evolve_save(db: &mut Connection, c: &Context, t: &str, fields: Value) -> Result<Value> {
        let revision = load(db, "inventory").unwrap().revision;
        save(
            db,
            c,
            t,
            &json!({"revision":revision,"title":"Inventory","fields":fields}),
        )
    }
    fn base_fields() -> Value {
        json!([
            {"label":"Name","kind":"text","required":true},
            {"label":"Colour","kind":"choice","required":false,"options":["Red","Blue"]},
            {"label":"Qty","kind":"number","required":false}])
    }
    /// An app with the base form and two records, plus a record in another app.
    fn evolving() -> (Connection, Context, String) {
        let (mut db, c, t) = setup();
        evolve_save(&mut db, &c, &t, base_fields()).unwrap();
        for v in [json!(["one", "Red", 1]), json!(["two", null, null])] {
            change(
                &mut db,
                &c,
                &t,
                json!({"op":"create","revision":2,"values":v}),
            )
            .unwrap();
        }
        session(&mut db, &c, "other", "designer", "other");
        insert(&db, "other", &json!(["theirs"]));
        (db, c, t)
    }
    fn with(mut fields: Value, f: impl FnOnce(&mut Vec<Value>)) -> Value {
        f(fields.as_array_mut().unwrap());
        fields
    }

    #[test]
    fn compatible_changes_are_accepted_and_old_rows_read_blank() {
        let (mut db, c, t) = evolving();
        let other = bodies(&db, "other");
        // Label rename, required to optional, appended options.
        let step = with(base_fields(), |f| {
            f[0]["label"] = json!("Item");
            f[0]["required"] = json!(false);
            f[1]["options"] = json!(["Red", "Blue", "Green"]);
        });
        evolve_save(&mut db, &c, &t, step).unwrap();
        assert_eq!(bodies(&db, "inventory")[0], r#"["one","Red",1]"#);
        // One appended optional field of each kind, including reference and checkbox.
        let wide = with(load_fields(&db), |f| {
            for (label, kind) in [
                ("Note", "text"),
                ("Count", "number"),
                ("Due", "date"),
                ("Done", "checkbox"),
                ("Parent", "reference"),
            ] {
                f.push(json!({"label":label,"kind":kind,"required":false}));
            }
            f.push(json!({"label":"Size","kind":"choice","required":false,"options":["S","L"]}));
        });
        let saved = evolve_save(&mut db, &c, &t, wide).unwrap();
        assert_eq!(saved["revision"], 4);
        let width = load(&db, "inventory").unwrap().fields.len();
        assert_eq!(width, 9);
        assert_eq!(
            bodies(&db, "inventory"),
            [
                r#"["one","Red",1,null,null,null,null,null,null]"#,
                r#"["two",null,null,null,null,null,null,null,null]"#
            ]
        );
        // Ids, versions and record form revisions stay.
        let meta: Vec<(i64, i64, i64)> = db
            .prepare(
                "SELECT id,version,form_revision FROM records WHERE app='inventory' ORDER BY id",
            )
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert!(meta.iter().all(|m| m.1 == 1 && m.2 == 2));
        assert_eq!(bodies(&db, "other"), other);
        // Readers see the new columns blank for old rows.
        let list = call(&mut db, &c, &t, Data::List(Default::default())).unwrap();
        for r in list["records"].as_array().unwrap() {
            assert_eq!(r["values"].as_array().unwrap().len(), width);
        }
        let rep = report(&mut db, &c, &t, "").unwrap();
        assert!(
            rep["rows"]
                .as_array()
                .unwrap()
                .iter()
                .all(|r| r["values"].as_array().unwrap().len() == width)
        );
        let (_, text) = csv(&mut db, &c, &t, "").unwrap();
        assert!(text.contains("\"Note\",\"Count\",\"Due\",\"Done\",\"Parent\",\"Size\""));
        assert!(text.contains(",\"1\",\"\",\"\",\"\",\"\",\"\",\"\"\r\n"));
        let sum = call(
            &mut db,
            &c,
            &t,
            Data::ReportSummary(Some(Default::default())),
        )
        .unwrap();
        let done = sum["fields"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["label"] == "Done")
            .unwrap()
            .clone();
        assert_eq!(done["counts"][2], json!({"value":null,"count":2}));
        let package = export(&mut db, &c, &t).unwrap();
        assert!(
            package["rows"]
                .as_array()
                .unwrap()
                .iter()
                .all(|r| r["values"].as_array().unwrap().len() == width)
        );
        // A new record can set the appended field.
        let mut values = vec![json!("three"), json!("Green"), json!(2)];
        values.extend([
            json!("n"),
            json!(5),
            json!("2026-01-02"),
            json!(true),
            json!(1),
            json!("L"),
        ]);
        change(
            &mut db,
            &c,
            &t,
            json!({"op":"create","revision":4,"values":values}),
        )
        .unwrap();
        // CSV import with the new header works.
        let text = "Item,Colour,Qty,Note,Count,Due,Done,Parent,Size\nfour,,,hi,,,,,\n";
        let preview = import_csv(&mut db, &c, &t, &json!({"csv":text})).unwrap();
        import_csv(
            &mut db,
            &c,
            &t,
            &json!({"csv":text,"token":preview["token"]}),
        )
        .unwrap();
        assert_eq!(total(&db, "inventory"), 4);
    }
    fn load_fields(db: &Connection) -> Value {
        json!(load(db, "inventory").unwrap().fields)
    }

    #[test]
    fn incompatible_changes_are_refused_and_leave_everything_unchanged() {
        let (mut db, c, t) = evolving();
        let before = dump(&db);
        let cases = [
            with(base_fields(), |f| {
                f.pop();
            }),
            with(base_fields(), |f| f.swap(1, 2)),
            with(base_fields(), |f| f[2]["kind"] = json!("text")),
            with(base_fields(), |f| f[2]["required"] = json!(true)),
            with(base_fields(), |f| f[1]["options"] = json!(["Red", "Green"])),
            with(base_fields(), |f| f[1]["options"] = json!(["Blue", "Red"])),
            with(base_fields(), |f| {
                f[1]["options"] = json!(["Red", "Mid", "Blue"])
            }),
            with(base_fields(), |f| {
                f.push(json!({"label":"Must","kind":"text","required":true}))
            }),
            with(base_fields(), |f| {
                f.insert(1, json!({"label":"Mid","kind":"text","required":false}))
            }),
            with(base_fields(), |f| {
                f[0]["kind"] = json!("choice");
                f[0]["options"] = json!(["a", "b"]);
            }),
        ];
        for fields in cases {
            let err = evolve_save(&mut db, &c, &t, fields.clone()).unwrap_err();
            assert_eq!(
                (err.0, err.1),
                (409, "fields locked while records exist"),
                "{fields}"
            );
        }
        // Only audit rows were added.
        let after = dump(&db);
        let (old, new) = after.split_at(before.len());
        assert_eq!(old, before);
        assert!(new.iter().all(|row| row.ends_with("save")));
        assert_eq!(load(&db, "inventory").unwrap().revision, 2);
        assert_eq!(
            bodies(&db, "inventory"),
            [r#"["one","Red",1]"#, r#"["two",null,null]"#]
        );
    }

    #[test]
    fn saved_views_survive_compatible_changes() {
        let (mut db, c, t) = evolving();
        views_post(
            &mut db,
            &c,
            &t,
            json!({"op":"create","name":"red","q":"","sort":{"by":0,"dir":"asc"},
                "filter":{"field":1,"value":"Red"}}),
        )
        .unwrap();
        let wide = with(base_fields(), |f| {
            f[1]["label"] = json!("Shade");
            f[1]["options"] = json!(["Red", "Blue", "Green"]);
            f.push(json!({"label":"Note","kind":"text","required":false}));
        });
        evolve_save(&mut db, &c, &t, wide).unwrap();
        assert_eq!(views_get(&mut db, &c, &t)[0]["valid"], true);
    }

    #[test]
    fn restore_follows_the_compatibility_rule_against_the_current_form() {
        let (mut db, c, t) = evolving();
        // Revision 2 holds the three base fields; widen twice.
        let wide = with(base_fields(), |f| {
            f.push(json!({"label":"Note","kind":"text","required":false}))
        });
        evolve_save(&mut db, &c, &t, wide).unwrap();
        let wider = with(load_fields(&db), |f| {
            f.push(json!({"label":"Done","kind":"checkbox","required":false}))
        });
        evolve_save(&mut db, &c, &t, wider).unwrap();
        // Restoring a shorter revision would drop fields.
        let before = dump(&db);
        let err = restore(&mut db, &c, &t, &back(4, 3)).unwrap_err();
        assert_eq!((err.0, err.1), (409, "fields locked while records exist"));
        assert_eq!(load(&db, "inventory").unwrap().revision, 4);
        assert_eq!(dump(&db)[..before.len() - 1], before[..before.len() - 1]);
        // The current revision and shorter ones are refused.
        assert_eq!(restore(&mut db, &c, &t, &back(4, 4)).unwrap_err().0, 409);
        assert_eq!(restore(&mut db, &c, &t, &back(4, 2)).unwrap_err().0, 409);
    }

    #[test]
    fn restore_of_a_compatible_longer_revision_reads_blank() {
        let (mut db, c, t) = evolving();
        let wide = with(base_fields(), |f| {
            f.push(json!({"label":"Note","kind":"text","required":false}))
        });
        evolve_save(&mut db, &c, &t, wide).unwrap();
        // Records exist, so build the shorter current form through an unlocked app.
        db.execute("DELETE FROM records WHERE app='inventory'", [])
            .unwrap();
        evolve_save(&mut db, &c, &t, base_fields()).unwrap();
        insert(&db, "inventory", &json!(["solo", null, null]));
        assert_eq!(
            restore(&mut db, &c, &t, &back(4, 3)).unwrap()["revision"],
            5
        );
        assert_eq!(bodies(&db, "inventory"), [r#"["solo",null,null,null]"#]);
    }

    fn events(db: &Connection) -> i64 {
        db.query_row("SELECT count(*) FROM events", [], |r| r.get(0))
            .unwrap()
    }
    fn access(db: &mut Connection, c: &Context, token: &str) -> Value {
        let before = events(db);
        let reply = dispatch(db, c, token, Action::MyAccess).unwrap();
        assert_eq!(events(db), before, "my-access wrote events");
        reply
    }
    fn bind(db: &mut Connection, c: &Context, app: &str) {
        let core = json!({"core":"starter","version":1,"title":"Starter","fields":[
            {"key":"serial","label":"Serial","kind":"text","required":false}]});
        super::super::operator::publish(db, c, core.to_string().as_bytes()).unwrap();
        let seen = super::super::operator::preview(db, app, "starter", 1).unwrap();
        super::super::operator::apply(
            db,
            c,
            app,
            "starter",
            1,
            seen["from_version"].as_i64().unwrap(),
            seen["app_revision"].as_i64().unwrap(),
        )
        .unwrap();
    }
    fn no_secrets(reply: &Value, token: &str) {
        let text = reply.to_string();
        for key in [
            "token", "key", "digest", "expires", "origin", "cookie", "members", "users", "grants",
        ] {
            assert!(reply.get(key).is_none(), "forbidden key leaked in response");
            assert!(
                reply["access"].get(key).is_none(),
                "forbidden key leaked in access object"
            );
        }
        assert!(!text.contains(token), "session token leaked");
        let mut keys = reply
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        keys.sort();
        assert_eq!(
            keys,
            [
                "access",
                "app",
                "app_admin",
                "core",
                "editor",
                "env",
                "instance",
                "layered",
                "layers",
                "role",
                "user"
            ]
        );
    }
    #[test]
    fn my_access_matches_enforced_capabilities_for_every_role_and_env() {
        let (mut db, mut c, designer) = setup();
        let viewer = session(&mut db, &c, "bob", "viewer", "inventory");
        let admin = session(&mut db, &c, "boss", "app-admin", "inventory");
        dispatch(&mut db, &c, &admin, grant("bob", true)).unwrap();
        let editor = viewer;
        let plain = session(&mut db, &c, "pat", "viewer", "inventory");
        for env in ["DEV", "UAT", "PROD"] {
            c.env = env.into();
            let dev = env == "DEV";
            for (token, user, role, editor_flag, admin_flag) in [
                (&designer, "alice", "designer", false, false),
                (&plain, "pat", "viewer", false, false),
                (&editor, "bob", "viewer", true, false),
                (&admin, "boss", "app-admin", false, true),
            ] {
                let reply = access(&mut db, &c, token);
                no_secrets(&reply, token);
                let designer_role = role == "designer";
                assert_eq!(
                    reply,
                    json!({
                        "user": user,
                        "app": "inventory",
                        "instance": "demo",
                        "env": env,
                        "role": role,
                        "editor": editor_flag,
                        "app_admin": admin_flag,
                        "access": {
                            "designer_edit": designer_role && dev,
                            "designer_history": designer_role,
                            "record_write": dev && !admin_flag && ((designer_role && dev) || editor_flag),
                            "app_admin_view": admin_flag,
                            "app_admin_manage": admin_flag && dev,
                            "sso_linked": false,
                        },
                        "layered": false,
                        "core": null,
                        "layers": [],
                    }),
                    "{user} {env}"
                );
                let form = dispatch(&mut db, &c, token, Action::Read).unwrap();
                assert_eq!(form["editable"], reply["access"]["designer_edit"]);
                assert_eq!(form["can_write"], reply["access"]["record_write"]);
                assert_eq!(form["is_admin"], reply["app_admin"]);
                let create_record = dispatch(
                    &mut db,
                    &c,
                    token,
                    Action::Data(Data::Change(
                        json!({"op":"create","revision":form["revision"],"values":["probe"]})
                            .to_string()
                            .into_bytes(),
                    )),
                );
                if reply["access"]["record_write"] == true {
                    let created = create_record.expect("record_write should allow record create");
                    let id = created["id"].as_i64().unwrap();
                    let version = created["version"].as_i64().unwrap();
                    dispatch(
                        &mut db,
                        &c,
                        token,
                        Action::Data(Data::Change(
                            json!({"op":"delete","id":id,"version":version,"revision":form["revision"]})
                                .to_string()
                                .into_bytes(),
                        )),
                    )
                    .unwrap();
                } else {
                    assert_eq!(
                        create_record.unwrap_err().0,
                        403,
                        "{user} {env} record_write"
                    );
                }
                let history = dispatch(&mut db, &c, token, Action::History(Default::default()));
                assert_eq!(history.is_ok(), reply["access"]["designer_history"] == true);
                let members = dispatch(&mut db, &c, token, Action::Data(Data::Members));
                assert_eq!(members.is_ok(), reply["access"]["app_admin_view"] == true);
                let managed = dispatch(
                    &mut db,
                    &c,
                    token,
                    manage(json!({"op":"create","user":"erin","editor":false})),
                );
                if reply["access"]["app_admin_manage"] == true {
                    assert!(managed.is_ok(), "{user} {env} manage");
                    dispatch(
                        &mut db,
                        &c,
                        token,
                        manage(json!({"op":"remove","user":"erin"})),
                    )
                    .unwrap();
                } else {
                    assert_eq!(managed.unwrap_err().0, 403, "{user} {env} manage");
                }
            }
        }
    }

    #[test]
    fn my_access_reports_sso_linked_as_a_boolean_for_the_session_user_only() {
        let (mut db, c, _designer) = setup();
        let bob = session(&mut db, &c, "bob", "viewer", "inventory");
        let pat = session(&mut db, &c, "pat", "viewer", "inventory");
        assert_eq!(access(&mut db, &c, &bob)["access"]["sso_linked"], false);
        db.execute(
            "INSERT INTO sso_links(user,issuer,subject,app,role) VALUES('bob','https://i.test','s','inventory','viewer')",
            [],
        )
        .unwrap();
        let reply = access(&mut db, &c, &bob);
        assert_eq!(reply["access"]["sso_linked"], true);
        assert_eq!(access(&mut db, &c, &pat)["access"]["sso_linked"], false);
        assert!(!reply.to_string().contains("i.test"));
    }
    #[test]
    fn migration_9_to_10_keeps_rows_and_failure_keeps_9() {
        let (mut db, c, _t) = setup();
        let version = |db: &Connection| {
            db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
                .unwrap()
        };
        session(&mut db, &c, "bob", "viewer", "inventory");
        db.execute_batch("DROP TABLE sso_links; PRAGMA user_version=9;")
            .unwrap();
        let before: i64 = db
            .query_row("SELECT count(*) FROM principals", [], |r| r.get(0))
            .unwrap();
        db.execute_batch("CREATE VIEW sso_links AS SELECT 1 AS x")
            .unwrap();
        assert_eq!(migrate(&mut db).unwrap_err().0, 500);
        assert_eq!(version(&db), 9);
        db.execute_batch("DROP VIEW sso_links").unwrap();
        migrate(&mut db).unwrap();
        assert_eq!(version(&db), 10);
        let after: i64 = db
            .query_row("SELECT count(*) FROM principals", [], |r| r.get(0))
            .unwrap();
        assert_eq!(before, after);
    }
    #[test]
    fn my_access_reports_bound_layers_without_disclosing_dormant_grants() {
        let (mut db, mut c, designer) = setup();
        let viewer = session(&mut db, &c, "bob", "viewer", "inventory");
        let admin = session(&mut db, &c, "boss", "app-admin", "inventory");
        dispatch(&mut db, &c, &admin, grant("bob", true)).unwrap();
        bind(&mut db, &c, "inventory");
        let unbound_events = events(&db);

        let reply = access(&mut db, &c, &designer);
        no_secrets(&reply, &designer);
        assert_eq!(reply["layered"], true);
        assert_eq!(reply["core"], json!({"name":"starter","version":1}));
        assert_eq!(
            reply["layers"],
            json!([
                {"layer":"ISV","editable":false,"reason":"operator_only"},
                {"layer":"LOC","editable":false,"reason":"no_grant"},
                {"layer":"DEV","editable":true,"reason":"designer_dev"},
                {"layer":"CUS","editable":false,"reason":"no_grant"}
            ])
        );
        assert_eq!(
            dispatch(&mut db, &c, &designer, Action::Read).unwrap()["layers"]["editable"],
            json!(["DEV"])
        );

        super::super::operator::grant(&mut db, &c, "alice", "inventory", "LOC", true).unwrap();
        super::super::operator::grant(&mut db, &c, "alice", "inventory", "CUS", true).unwrap();
        let granted = access(&mut db, &c, &designer);
        assert_eq!(
            granted["layers"],
            json!([
                {"layer":"ISV","editable":false,"reason":"operator_only"},
                {"layer":"LOC","editable":true,"reason":"granted"},
                {"layer":"DEV","editable":true,"reason":"designer_dev"},
                {"layer":"CUS","editable":true,"reason":"granted"}
            ])
        );
        super::super::operator::grant(&mut db, &c, "alice", "inventory", "LOC", false).unwrap();
        let revoked = access(&mut db, &c, &designer);
        assert_eq!(revoked["layers"][1]["reason"], "no_grant");
        assert_eq!(revoked["layers"][3]["reason"], "granted");

        for token in [&viewer, &admin] {
            let seen = access(&mut db, &c, token);
            no_secrets(&seen, token);
            assert_eq!(
                seen["layers"],
                json!([
                    {"layer":"ISV","editable":false,"reason":"operator_only"},
                    {"layer":"LOC","editable":false,"reason":"not_designer"},
                    {"layer":"DEV","editable":false,"reason":"not_designer"},
                    {"layer":"CUS","editable":false,"reason":"not_designer"}
                ])
            );
            assert!(!seen.to_string().contains("granted"));
            assert!(!seen.to_string().contains("no_grant"));
        }

        for env in ["UAT", "PROD"] {
            c.env = env.into();
            let seen = access(&mut db, &c, &designer);
            assert_eq!(seen["access"]["designer_edit"], false);
            assert_eq!(seen["access"]["designer_history"], true);
            assert_eq!(seen["access"]["record_write"], false);
            assert_eq!(
                seen["layers"],
                json!([
                    {"layer":"ISV","editable":false,"reason":"operator_only"},
                    {"layer":"LOC","editable":false,"reason":"read_only_env"},
                    {"layer":"DEV","editable":false,"reason":"read_only_env"},
                    {"layer":"CUS","editable":false,"reason":"read_only_env"}
                ])
            );
            assert!(!seen.to_string().contains("granted"));
            let admin_seen = access(&mut db, &c, &admin);
            assert_eq!(admin_seen["access"]["app_admin_view"], true);
            assert_eq!(admin_seen["access"]["app_admin_manage"], false);
            assert_eq!(admin_seen["access"]["record_write"], false);
            assert_eq!(admin_seen["layers"][2]["reason"], "not_designer");
        }
        assert!(events(&db) > unbound_events);
        let before = events(&db);
        c.env = "DEV".into();
        access(&mut db, &c, &designer);
        scoped(
            &mut db,
            &c,
            &designer,
            Action::MyAccess,
            Some("alice/inventory"),
            Some(999),
        )
        .unwrap();
        assert_eq!(events(&db), before);
    }

    #[test]
    fn my_access_is_read_only_and_does_not_load_the_form_body() {
        let (mut db, c, token) = setup();
        let body: String = db
            .query_row("SELECT body FROM forms WHERE app='inventory'", [], |r| {
                r.get(0)
            })
            .unwrap();
        db.execute("UPDATE forms SET body='not-json' WHERE app='inventory'", [])
            .unwrap();
        let before = events(&db);
        let reply = dispatch(&mut db, &c, &token, Action::MyAccess).unwrap();
        assert_eq!(reply["user"], "alice");
        assert_eq!(reply["layered"], false);
        assert_eq!(events(&db), before);
        assert_eq!(
            dispatch(&mut db, &c, &token, Action::Read).unwrap_err().0,
            500
        );

        db.execute("UPDATE forms SET body=? WHERE app='inventory'", [&body])
            .unwrap();
        db.execute("UPDATE sessions SET expires=unixepoch()", [])
            .unwrap();
        let before = events(&db);
        assert_eq!(
            dispatch(&mut db, &c, &token, Action::MyAccess)
                .unwrap_err()
                .0,
            401
        );
        assert_eq!(
            scoped(
                &mut db,
                &c,
                &token,
                Action::MyAccess,
                Some("bob/orders"),
                None
            )
            .unwrap_err()
            .0,
            401
        );
        assert_eq!(events(&db), before);

        let key = issue(&mut db, &c, "alice", "designer", "inventory").unwrap();
        let fresh = login(&mut db, &key).unwrap();
        let before = events(&db);
        assert_eq!(
            scoped(
                &mut db,
                &c,
                &fresh,
                Action::MyAccess,
                Some("bob/orders"),
                None
            )
            .unwrap_err()
            .0,
            412
        );
        dispatch(&mut db, &c, &fresh, Action::Logout).unwrap();
        assert_eq!(
            dispatch(&mut db, &c, &fresh, Action::MyAccess)
                .unwrap_err()
                .0,
            401
        );
        assert_eq!(events(&db), before + 1);
    }

    fn sessions_reply(reply: &Value, token: &str) {
        let text = reply.to_string();
        for key in [
            "token", "key", "digest", "cookie", "origin", "sessions", "rowid", "user", "app",
            "expires",
        ] {
            assert!(reply.get(key).is_none(), "forbidden key leaked in response");
        }
        assert!(!text.contains(token), "session token leaked");
        let mut keys = reply
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        keys.sort();
        assert_eq!(
            keys,
            ["expires_at", "expires_in_seconds", "other_active_sessions"]
        );
        assert!(reply["expires_at"].as_i64().unwrap() > 0);
        assert!(reply["expires_in_seconds"].as_i64().unwrap() >= 1);
        assert!(reply["other_active_sessions"].as_i64().unwrap() >= 0);
    }
    fn revoke_reply(reply: &Value, token: &str) {
        let text = reply.to_string();
        for key in [
            "token", "key", "digest", "cookie", "origin", "sessions", "rowid", "user", "app",
            "expires",
        ] {
            assert!(reply.get(key).is_none(), "forbidden key leaked in response");
        }
        assert!(!text.contains(token), "session token leaked");
        let mut keys = reply
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        keys.sort();
        assert_eq!(
            keys,
            [
                "expires_at",
                "expires_in_seconds",
                "ok",
                "other_active_sessions",
                "revoked"
            ]
        );
        assert_eq!(reply["ok"], true);
        assert_eq!(reply["other_active_sessions"], 0);
        assert!(reply["expires_in_seconds"].as_i64().unwrap() >= 1);
        assert!(reply["revoked"].as_i64().unwrap() >= 0);
    }
    fn confirm() -> Action {
        Action::SignOutOtherSessions(br#"{"confirm":true}"#.to_vec())
    }
    fn session_count(db: &Connection, user: &str) -> i64 {
        db.query_row("SELECT count(*) FROM sessions WHERE user=?", [user], |r| {
            r.get(0)
        })
        .unwrap()
    }
    fn login_digest(db: &Connection, user: &str) -> Vec<u8> {
        db.query_row("SELECT digest FROM principals WHERE user=?", [user], |r| {
            r.get(0)
        })
        .unwrap()
    }
    fn revoke_events(db: &Connection) -> Vec<(String, String, i64, bool, Option<String>)> {
        db.prepare(
            "SELECT app,user,revision,ok,target FROM events WHERE action='sessions.revoke_others' ORDER BY id",
        )
        .unwrap()
        .query_map([], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap()
    }

    #[test]
    fn my_sessions_counts_other_unexpired_sessions_for_every_role_and_env() {
        let (mut db, mut c, _) = setup();
        let admin_seed = session(&mut db, &c, "boss", "app-admin", "inventory");
        let designer_key = issue(&mut db, &c, "alice", "designer", "inventory").unwrap();
        let designer = login(&mut db, &designer_key).unwrap();
        let designer_other = login(&mut db, &designer_key).unwrap();
        let designer_third = login(&mut db, &designer_key).unwrap();
        let expired = login(&mut db, &designer_key).unwrap();
        db.execute(
            "UPDATE sessions SET expires=unixepoch() WHERE digest=?",
            [digest(&expired)],
        )
        .unwrap();
        let plain_key = issue(&mut db, &c, "pat", "viewer", "inventory").unwrap();
        let plain = login(&mut db, &plain_key).unwrap();
        login(&mut db, &plain_key).unwrap();
        let editor_key = issue(&mut db, &c, "bob", "viewer", "inventory").unwrap();
        dispatch(&mut db, &c, &admin_seed, grant("bob", true)).unwrap();
        let editor = login(&mut db, &editor_key).unwrap();
        login(&mut db, &editor_key).unwrap();
        let admin_key = issue(&mut db, &c, "boss", "app-admin", "inventory").unwrap();
        let admin = login(&mut db, &admin_key).unwrap();
        login(&mut db, &admin_key).unwrap();
        let before_sessions = session_count(&db, "alice")
            + session_count(&db, "pat")
            + session_count(&db, "bob")
            + session_count(&db, "boss");
        for env in ["DEV", "UAT", "PROD"] {
            c.env = env.into();
            for (token, scope, expected_others) in [
                (&designer, "alice/inventory", 2),
                (&plain, "pat/inventory", 1),
                (&editor, "bob/inventory", 1),
                (&admin, "boss/inventory", 1),
            ] {
                let before = events(&db);
                let reply = dispatch(&mut db, &c, token, Action::MySessions).unwrap();
                sessions_reply(&reply, token);
                assert_eq!(reply["other_active_sessions"], expected_others, "{env}");
                assert_eq!(events(&db), before, "GET my-sessions wrote events");
                scoped(
                    &mut db,
                    &c,
                    token,
                    Action::MySessions,
                    Some(scope),
                    Some(999),
                )
                .unwrap();
                assert_eq!(events(&db), before);
            }
        }
        assert_eq!(
            session_count(&db, "alice")
                + session_count(&db, "pat")
                + session_count(&db, "bob")
                + session_count(&db, "boss"),
            before_sessions,
            "GET my-sessions deleted session rows"
        );
        assert_eq!(
            dispatch(&mut db, &c, &designer_other, Action::MySessions).unwrap()["other_active_sessions"],
            2
        );
        assert_eq!(
            dispatch(&mut db, &c, &designer_third, Action::Read).unwrap()["user"],
            "alice"
        );
    }

    #[test]
    fn my_sessions_works_on_bound_apps_without_loading_the_form_body() {
        let (mut db, mut c, token) = setup();
        bind(&mut db, &c, "inventory");
        let body: String = db
            .query_row("SELECT body FROM forms WHERE app='inventory'", [], |r| {
                r.get(0)
            })
            .unwrap();
        db.execute("UPDATE forms SET body='not-json' WHERE app='inventory'", [])
            .unwrap();
        let before = events(&db);
        for env in ["DEV", "UAT", "PROD"] {
            c.env = env.into();
            let reply = dispatch(&mut db, &c, &token, Action::MySessions).unwrap();
            sessions_reply(&reply, &token);
            assert_eq!(reply["other_active_sessions"], 0);
        }
        assert_eq!(events(&db), before);
        db.execute("UPDATE forms SET body=? WHERE app='inventory'", [&body])
            .unwrap();
        db.execute("UPDATE sessions SET expires=unixepoch()", [])
            .unwrap();
        let before = events(&db);
        assert_eq!(
            dispatch(&mut db, &c, &token, Action::MySessions)
                .unwrap_err()
                .0,
            401
        );
        assert_eq!(
            scoped(
                &mut db,
                &c,
                &token,
                Action::MySessions,
                Some("bob/orders"),
                None
            )
            .unwrap_err()
            .0,
            401
        );
        assert_eq!(events(&db), before);
        let key = issue(&mut db, &c, "alice", "designer", "inventory").unwrap();
        let fresh = login(&mut db, &key).unwrap();
        let before = events(&db);
        assert_eq!(
            scoped(
                &mut db,
                &c,
                &fresh,
                Action::MySessions,
                Some("bob/orders"),
                None
            )
            .unwrap_err()
            .0,
            412
        );
        dispatch(&mut db, &c, &fresh, Action::Logout).unwrap();
        assert_eq!(
            dispatch(&mut db, &c, &fresh, Action::MySessions)
                .unwrap_err()
                .0,
            401
        );
        assert_eq!(events(&db), before + 1);
    }

    #[test]
    fn sign_out_other_sessions_preserves_current_session_other_users_and_login_key() {
        let (mut db, mut c, _) = setup();
        let alice_key = issue(&mut db, &c, "alice", "designer", "inventory").unwrap();
        let current = login(&mut db, &alice_key).unwrap();
        let other_a = login(&mut db, &alice_key).unwrap();
        let other_b = login(&mut db, &alice_key).unwrap();
        let expired = login(&mut db, &alice_key).unwrap();
        let bob_key = issue(&mut db, &c, "bob", "viewer", "inventory").unwrap();
        let bob = login(&mut db, &bob_key).unwrap();
        let bob_other = login(&mut db, &bob_key).unwrap();
        db.execute(
            "UPDATE sessions SET expires=unixepoch() WHERE digest=?",
            [digest(&expired)],
        )
        .unwrap();
        let key_digest = login_digest(&db, "alice");
        let before = events(&db);
        let seen = dispatch(&mut db, &c, &current, Action::MySessions).unwrap();
        sessions_reply(&seen, &current);
        assert_eq!(seen["other_active_sessions"], 2);
        assert_eq!(events(&db), before);
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM sessions WHERE digest=?",
                [digest(&expired)],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            1,
            "GET my-sessions must not delete expired rows"
        );

        for body in [
            b"{}" as &[u8],
            b"[true]",
            b"[false]",
            b"true",
            br#""true""#,
            b"null",
            b"1",
            br#"{"confirm":1}"#,
            br#"{"confirm":false}"#,
            br#"{"confirm":false,"confirm":true}"#,
            br#"{"confirm":true,"confirm":true}"#,
            br#"{"confirm":true,"user":"alice"}"#,
            br#"{"confirm":"yes"}"#,
            b"{",
            b"",
            br#"{"confirm":true,"app":"inventory"}"#,
            br#"{"confirm":true,"digest":"x"}"#,
        ] {
            let sessions_before: i64 = db
                .query_row("SELECT count(*) FROM sessions", [], |r| r.get(0))
                .unwrap();
            let refused = dispatch(
                &mut db,
                &c,
                &current,
                Action::SignOutOtherSessions(body.to_vec()),
            )
            .unwrap_err();
            assert_eq!((refused.0, refused.1), (422, "confirmation required"));
            assert_eq!(events(&db), before);
            assert_eq!(
                db.query_row("SELECT count(*) FROM sessions", [], |r| r.get::<_, i64>(0))
                    .unwrap(),
                sessions_before,
                "invalid body must leave sessions table unchanged"
            );
            assert_eq!(
                dispatch(&mut db, &c, &other_a, Action::Read).unwrap()["user"],
                "alice"
            );
        }

        let reply = dispatch(&mut db, &c, &current, confirm()).unwrap();
        revoke_reply(&reply, &current);
        assert_eq!(reply["revoked"], 2);
        assert_eq!(events(&db), before + 1);
        assert_eq!(
            revoke_events(&db),
            [("inventory".into(), "alice".into(), 1, true, None)]
        );
        assert_eq!(login_digest(&db, "alice"), key_digest);
        assert_eq!(
            dispatch(&mut db, &c, &current, Action::Read).unwrap()["user"],
            "alice"
        );
        assert_eq!(
            dispatch(&mut db, &c, &current, Action::MySessions).unwrap()["other_active_sessions"],
            0
        );
        assert_eq!(
            dispatch(&mut db, &c, &other_a, Action::Read).unwrap_err().0,
            401
        );
        assert_eq!(
            dispatch(&mut db, &c, &other_b, Action::Read).unwrap_err().0,
            401
        );
        assert_eq!(
            dispatch(&mut db, &c, &bob, Action::Read).unwrap()["user"],
            "bob"
        );
        assert_eq!(
            dispatch(&mut db, &c, &bob_other, Action::Read).unwrap()["user"],
            "bob"
        );
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM sessions WHERE digest=?",
                [digest(&expired)],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            1,
            "expired rows must stay until login cleanup"
        );
        let idle = dispatch(&mut db, &c, &current, confirm()).unwrap();
        revoke_reply(&idle, &current);
        assert_eq!(idle["revoked"], 0);
        assert_eq!(revoke_events(&db).len(), 2);
        assert_eq!(login_digest(&db, "alice"), key_digest);
        let again = login(&mut db, &alice_key).unwrap();
        assert_eq!(
            dispatch(&mut db, &c, &again, Action::Read).unwrap()["user"],
            "alice"
        );

        for env in ["UAT", "PROD"] {
            c.env = env.into();
            let extra = login(&mut db, &alice_key).unwrap();
            let reply = dispatch(&mut db, &c, &current, confirm()).unwrap();
            revoke_reply(&reply, &current);
            assert!(reply["revoked"].as_i64().unwrap() >= 1, "{env}");
            assert_eq!(
                dispatch(&mut db, &c, &extra, Action::Read).unwrap_err().0,
                401
            );
            assert_eq!(
                dispatch(&mut db, &c, &current, Action::Read).unwrap()["user"],
                "alice"
            );
        }
    }

    #[test]
    fn sign_out_other_sessions_is_open_to_every_role_on_bound_and_unbound_apps() {
        let (mut db, mut c, _) = setup();
        let admin_token = session(&mut db, &c, "boss", "app-admin", "inventory");
        for (user, role) in [
            ("alice", "designer"),
            ("pat", "viewer"),
            ("bob", "viewer"),
            ("boss", "app-admin"),
        ] {
            let key = issue(&mut db, &c, user, role, "inventory").unwrap();
            if user == "bob" {
                dispatch(&mut db, &c, &admin_token, grant("bob", true)).unwrap();
            }
            let current = login(&mut db, &key).unwrap();
            let other = login(&mut db, &key).unwrap();
            let before = events(&db);
            let reply = scoped(
                &mut db,
                &c,
                &current,
                confirm(),
                Some(&format!("{user}/inventory")),
                Some(999),
            )
            .unwrap();
            revoke_reply(&reply, &current);
            assert_eq!(reply["revoked"], 1, "{user}");
            assert_eq!(events(&db), before + 1);
            assert_eq!(
                dispatch(&mut db, &c, &other, Action::Read).unwrap_err().0,
                401,
                "{user}"
            );
            assert_eq!(
                dispatch(&mut db, &c, &current, Action::Read).unwrap()["user"],
                user
            );
        }
        bind(&mut db, &c, "inventory");
        for env in ["DEV", "UAT", "PROD"] {
            c.env = env.into();
            let key = issue(&mut db, &c, "alice", "designer", "inventory").unwrap();
            let current = login(&mut db, &key).unwrap();
            let other = login(&mut db, &key).unwrap();
            let seen = dispatch(&mut db, &c, &current, Action::MySessions).unwrap();
            sessions_reply(&seen, &current);
            assert_eq!(seen["other_active_sessions"], 1, "{env}");
            let reply = dispatch(&mut db, &c, &current, confirm()).unwrap();
            revoke_reply(&reply, &current);
            assert_eq!(reply["revoked"], 1, "{env}");
            assert_eq!(
                dispatch(&mut db, &c, &other, Action::Read).unwrap_err().0,
                401
            );
        }
        let last = revoke_events(&db);
        assert!(
            last.iter()
                .all(|(_, _, _, ok, target)| *ok && target.is_none())
        );
        let access_key = issue(&mut db, &c, "alice", "designer", "inventory").unwrap();
        let access_token = login(&mut db, &access_key).unwrap();
        let access = dispatch(&mut db, &c, &access_token, Action::MyAccess).unwrap();
        assert!(access.get("expires_at").is_none());
        assert!(access.get("other_active_sessions").is_none());
        assert!(access.get("expires").is_none());
    }
}

#[cfg(test)]
mod field_id_tests {
    use super::*;

    struct App {
        db: Connection,
        c: Context,
        t: String,
    }
    impl App {
        fn new(fields: Value) -> Self {
            let c = Context {
                env: "DEV".into(),
                origin: "https://demo.test:8443".into(),
                instance: "demo".into(),
            };
            let mut db = Connection::open_in_memory().unwrap();
            db.execute_batch(include_str!("schema.sql")).unwrap();
            migrate(&mut db).unwrap();
            let key = issue(&mut db, &c, "alice", "designer", "inventory").unwrap();
            let t = login(&mut db, &key).unwrap();
            let mut app = Self { db, c, t };
            app.save(fields).unwrap();
            app
        }
        fn run(&mut self, action: Action) -> Result<Value> {
            scoped(&mut self.db, &self.c, &self.t, action, None, None)
        }
        fn data(&mut self, request: super::super::records::Request) -> Result<Value> {
            self.run(Action::Data(request))
        }
        fn form(&self) -> Form {
            load(&self.db, "inventory").unwrap()
        }
        fn fields(&self) -> Vec<Value> {
            json!(self.form().fields).as_array().unwrap().clone()
        }
        fn ids(&self) -> Vec<String> {
            self.form()
                .fields
                .iter()
                .map(|f| f.id.clone().unwrap())
                .collect()
        }
        fn save(&mut self, fields: Value) -> Result<Value> {
            let revision = self.form().revision;
            let body = json!({"revision":revision,"title":"Inventory","fields":fields});
            self.run(Action::Save(body.to_string().into_bytes()))
        }
        fn add(&mut self, values: Value) {
            let body = json!({"op":"create","revision":self.form().revision,"values":values});
            self.data(super::super::records::Request::Change(
                body.to_string().into_bytes(),
            ))
            .unwrap();
        }
        fn rows(&mut self) -> Value {
            let list = self
                .data(super::super::records::Request::List(Default::default()))
                .unwrap();
            list["records"]
                .as_array()
                .unwrap()
                .iter()
                .rev()
                .map(|r| r["values"].clone())
                .collect()
        }
        fn view(&mut self, by: i64, filter: Value) {
            let body = json!({"op":"create","name":"v","q":"",
                "sort":{"by":by,"dir":"asc"},"filter":filter});
            self.data(super::super::records::Request::ChangeView(
                body.to_string().into_bytes(),
            ))
            .unwrap();
        }
        fn listed(&mut self) -> Value {
            self.data(super::super::records::Request::Views).unwrap()["views"][0].clone()
        }
        fn stored_bodies(&self) -> Vec<String> {
            self.db
                .prepare("SELECT body FROM records ORDER BY id")
                .unwrap()
                .query_map([], |r| r.get(0))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap()
        }
        fn restore(&mut self, source: i64) -> Result<Value> {
            let body = json!({"revision":self.form().revision,"source":source});
            self.run(Action::Restore(body.to_string().into_bytes()))
        }
    }
    fn text(label: &str) -> Value {
        json!({"label":label,"kind":"text","required":false})
    }
    fn colour() -> Value {
        json!({"label":"Colour","kind":"choice","required":false,"options":["Red","Blue"]})
    }
    fn refused(result: Result<Value>) -> (u16, &'static str) {
        let e = result.unwrap_err();
        (e.0, e.1)
    }

    #[test]
    fn replacing_every_field_in_identity_mode_never_inherits_ids() {
        let mut app = App::new(json!([text("Name")]));
        let ids = app.ids();
        let replacement =
            json!({"revision":app.form().revision,"title":"Inventory","fields":[text("Name")]});
        app.run(Action::SaveWithFieldIds(
            replacement.to_string().into_bytes(),
        ))
        .unwrap();
        assert_ne!(app.ids(), ids);

        app.add(json!(["a"]));
        let replacement =
            json!({"revision":app.form().revision,"title":"Inventory","fields":[text("Name")]});
        assert_eq!(
            refused(app.run(Action::SaveWithFieldIds(
                replacement.to_string().into_bytes()
            ))),
            (409, "fields locked while records exist")
        );
        assert_eq!(app.rows(), json!([["a"]]));
    }

    #[test]
    fn ids_are_issued_and_an_id_aware_reorder_keeps_values_and_views() {
        let mut app = App::new(json!([text("Name"), colour()]));
        let ids = app.ids();
        assert!(
            ids.iter()
                .all(|id| id.starts_with("isv.f") && id.len() == 21)
        );
        assert_ne!(ids[0], ids[1]);
        app.add(json!(["a", "Red"]));
        app.view(0, json!({"field":1,"value":"Red"}));
        let stored = app.stored_bodies();
        assert_eq!(
            serde_json::from_str::<Value>(&stored[0]).unwrap(),
            json!({ids[0].as_str():"a",ids[1].as_str():"Red"})
        );

        let f = app.fields();
        let reply = app.save(json!([text("Note"), f[1], f[0]])).unwrap();
        assert_eq!(app.ids()[1..], [ids[1].clone(), ids[0].clone()]);
        assert_eq!(reply["fields"][1]["id"], ids[1]);
        assert_eq!(app.rows(), json!([[null, "Red", "a"]]));
        assert_eq!(app.stored_bodies(), stored, "no record was rewritten");
        let view = app.listed();
        assert_eq!(view["sort"]["by"], 2);
        assert_eq!(view["filter"], json!({"field":1,"value":"Red"}));
        assert_eq!(view["valid"], true);
    }

    #[test]
    fn unknown_duplicate_and_incompatible_ids_change_nothing() {
        let mut app = App::new(json!([text("Name"), colour()]));
        app.add(json!(["a", "Red"]));
        let f = app.fields();
        let mut unknown = text("Other");
        unknown["id"] = json!("isv.f0000000000000000");
        let mut twice = text("Copy");
        twice["id"] = f[0]["id"].clone();
        let mut blank = text("Blank id");
        blank["id"] = json!("");
        for fields in [
            json!([f[0], f[1], unknown]),
            json!([f[0], f[1], twice]),
            json!([f[0], f[1], blank]),
        ] {
            assert_eq!(
                refused(app.save(fields)),
                (422, "unknown or duplicate field id")
            );
        }
        let mut kind = f[0].clone();
        kind["kind"] = json!("number");
        let mut must = text("Must");
        must["required"] = json!(true);
        for fields in [
            json!([f[0]]),
            json!([kind, f[1]]),
            json!([f[0], f[1], must]),
            // Dropping the ID of one field drops that field.
            json!([f[0], colour()]),
        ] {
            assert_eq!(
                refused(app.save(fields)),
                (409, "fields locked while records exist")
            );
        }
        assert_eq!(app.form().revision, 2);
        assert_eq!(app.rows(), json!([["a", "Red"]]));
    }

    #[test]
    fn id_free_saves_are_positional_but_refuse_detectable_shuffles() {
        let mut app = App::new(json!([text("Name"), text("Code"), colour()]));
        app.add(json!(["a", "c", "Red"]));
        let ids = app.ids();
        for fields in [
            json!([text("Code"), text("Name"), colour()]),
            // A rename that reuses a neighbour's old label is just as ambiguous.
            json!([text("Code"), text("Other"), colour()]),
            json!([text("New"), text("Name"), colour()]),
            json!([text("Name"), colour()]),
        ] {
            assert_eq!(
                refused(app.save(fields)),
                (409, "fields locked while records exist")
            );
        }
        app.save(json!([text("Title"), text("Code"), colour(), text("Note")]))
            .unwrap();
        assert_eq!(app.ids()[..3], ids[..]);
        assert_eq!(app.rows(), json!([["a", "c", "Red", null]]));
    }

    #[test]
    fn a_removed_field_is_never_replaced_under_a_saved_view() {
        let fields = json!([text("Name"), text("Code"), colour()]);
        for id_aware in [true, false] {
            let mut app = App::new(fields.clone());
            let ids = app.ids();
            app.view(1, Value::Null);
            let f = app.fields();
            let next = if id_aware {
                json!([f[0], f[2]])
            } else {
                json!([text("Name"), colour()])
            };
            app.save(next).unwrap();
            assert_eq!(app.ids(), [ids[0].clone(), ids[2].clone()]);
            assert_eq!(app.listed()["sort"]["by"], -1);
            assert_eq!(app.listed()["valid"], false);
            // A new field with the old label is still a different field.
            app.save(fields.clone()).unwrap();
            assert!(!app.ids().contains(&ids[1]));
            assert_eq!(app.listed()["valid"], false);
            // Restoring brings the same field back.
            app.restore(2).unwrap();
            assert_eq!(app.ids(), ids);
            assert_eq!(app.listed()["sort"]["by"], 1);
            assert_eq!(app.listed()["valid"], true);
        }
    }

    #[test]
    fn an_id_free_rename_without_records_never_moves_a_saved_view() {
        let mut app = App::new(json!([text("Name"), text("Code")]));
        let ids = app.ids();
        app.view(1, Value::Null);
        // Unreferenced fields are renamed in place.
        app.save(json!([text("Title"), text("Code")])).unwrap();
        assert_eq!(app.ids(), ids);
        // "Code" removed and "Price" added by an older client looks like a rename.
        app.save(json!([text("Title"), text("Price")])).unwrap();
        assert_eq!(app.ids()[0], ids[0]);
        assert!(!ids.contains(&app.ids()[1]));
        assert_eq!(app.listed()["valid"], false);
        assert_eq!(app.listed()["sort"]["by"], -1);
        // With records the values anchor a rename, and the view follows them.
        app.restore(3).unwrap();
        app.add(json!(["a", "c"]));
        app.save(json!([text("Title"), text("Sku")])).unwrap();
        assert_eq!(app.ids(), ids);
        assert_eq!(app.listed()["valid"], true);
    }

    #[test]
    fn restore_matches_by_id_while_records_exist() {
        let mut app = App::new(json!([text("Name"), colour()]));
        app.add(json!(["a", "Red"]));
        let f = app.fields();
        let ids = app.ids();
        app.save(json!([f[1], f[0]])).unwrap();
        // Revision 2 has the same fields in the other order.
        app.restore(2).unwrap();
        assert_eq!(app.ids(), ids);
        assert_eq!(app.rows(), json!([["a", "Red"]]));
        app.restore(3).unwrap();
        assert_eq!(app.rows(), json!([["Red", "a"]]));
        // Revision 1 (the starter) lacks a field that now holds data.
        assert_eq!(
            refused(app.restore(1)),
            (409, "fields locked while records exist")
        );
    }

    #[test]
    fn packages_and_csv_stay_id_free_and_positional() {
        use super::super::records::Request as Data;
        let mut app = App::new(json!([text("Name"), text("Code")]));
        app.add(json!(["a", "c"]));
        let package = app.data(Data::Export).unwrap();
        assert_eq!(package["fields"], json!([text("Name"), text("Code")]));
        assert_eq!(package["rows"][0]["values"], json!(["a", "c"]));
        let report = app.data(Data::Report(Some(Default::default()))).unwrap();
        assert_eq!(report["fields"], package["fields"]);
        let import = |app: &mut App, package: &Value, token: Option<&Value>| {
            let body = json!({"package":package,"token":token});
            app.data(Data::Import(body.to_string().into_bytes()))
        };
        // Another install's IDs differ; only the ordered definitions have to agree.
        let token = import(&mut app, &package, None).unwrap()["token"].clone();
        let mut foreign = package.clone();
        foreign["fields"][0]["id"] = json!("isv.f0000000000000000");
        import(&mut app, &foreign, None).unwrap();
        let mut swapped = package.clone();
        swapped["fields"] = json!([text("Code"), text("Name")]);
        assert_eq!(refused(import(&mut app, &swapped, None)).0, 422);

        let token_after = import(&mut app, &package, None).unwrap()["token"].clone();
        assert_ne!(token, token_after);
        let f = app.fields();
        app.save(json!([f[1], f[0]])).unwrap();
        // The reorder outdates the preview, and the old column order no longer matches.
        assert_eq!(
            refused(import(&mut app, &package, Some(&token_after))).0,
            409
        );
        assert_eq!(refused(import(&mut app, &package, None)).0, 422);
        let csv = |app: &mut App, text: &str, token: Option<&Value>| {
            let body = json!({"csv":text,"token":token});
            app.data(Data::ImportCsv(body.to_string().into_bytes()))
        };
        assert_eq!(refused(csv(&mut app, "Name,Code\nx,y\n", None)).0, 422);
        let preview = csv(&mut app, "Code,Name\ny,x\n", None).unwrap();
        csv(&mut app, "Code,Name\ny,x\n", Some(&preview["token"])).unwrap();
        assert_eq!(app.rows(), json!([["c", "a"], ["y", "x"]]));
        let exported = app.data(Data::ReportCsv(Some(Default::default()))).unwrap();
        assert!(
            exported["csv"]
                .as_str()
                .unwrap()
                .contains("\"ID\",\"Code\",\"Name\"")
        );
    }
}
