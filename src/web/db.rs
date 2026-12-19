use super::{Context, form::Form};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs::OpenOptions, path::Path};
pub type Result<T> = std::result::Result<T, Error>;
#[derive(Debug)]
pub struct Error(pub u16, pub &'static str);
impl From<rusqlite::Error> for Error {
    fn from(_: rusqlite::Error) -> Self {
        Self(500, "storage unavailable")
    }
}
fn random() -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| Error(500, "entropy unavailable"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}
fn digest(token: &str) -> Vec<u8> {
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
fn migrate(db: &mut Connection) -> Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    match tx.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? {
        0 => tx.execute_batch(include_str!("migration_003.sql"))?,
        3 => {}
        _ => return Err(Error(400, "unsupported web schema version")),
    }
    tx.commit()?;
    Ok(())
}
fn seed(db: &Connection, app: &str) -> Result<()> {
    let mut form = Form::starter(app);
    if app == "inventory" {
        form.title = "Inventory".into();
    }
    db.execute(
        "INSERT OR IGNORE INTO forms VALUES(?,?)",
        params![app, json!(form).to_string()],
    )?;
    Ok(())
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
    if c.env == "DEV" && role == "designer" {
        seed(&tx, app)?;
    }
    let revision = load(&tx, app)?.revision;
    let key = random()?;
    tx.execute("DELETE FROM sessions WHERE user=?", [user])?;
    let admin = role == "app-admin";
    let base = if admin { "viewer" } else { role };
    tx.execute(
        "INSERT INTO principals(user,role,app,digest,app_admin) VALUES(?,?,?,?,?)
        ON CONFLICT(user) DO UPDATE SET role=excluded.role,app=excluded.app,digest=excluded.digest,
        app_admin=excluded.app_admin,editor=0",
        params![user, base, app, digest(&key), admin],
    )?;
    event(&tx, app, user, "issue", revision, true)?;
    tx.commit()?;
    Ok(key)
}
fn event(db: &Connection, app: &str, user: &str, action: &str, rev: i64, ok: bool) -> Result<()> {
    db.execute(
        "INSERT INTO events(app,user,action,revision,ok) VALUES(?,?,?,?,?)",
        params![app, user, action, rev, ok],
    )?;
    Ok(())
}
fn load(db: &Connection, app: &str) -> Result<Form> {
    let body: String = db
        .query_row("SELECT body FROM forms WHERE app=?", [app], |r| r.get(0))
        .optional()?
        .ok_or(Error(404, "unknown app"))?;
    serde_json::from_str(&body).map_err(|_| Error(500, "invalid stored form"))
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
    Audit,
    Logout,
}
#[cfg(test)]
fn dispatch(db: &mut Connection, c: &Context, token: &str, action: Action) -> Result<Value> {
    scoped(db, c, token, action, None)
}
pub fn scoped(
    db: &mut Connection,
    c: &Context,
    token: &str,
    action: Action,
    expected: Option<&str>,
) -> Result<Value> {
    // Lock before resolving membership so key rotation and saves are serialized.
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let (user, role, app, admin, editor): (String, String, String, bool, bool) = tx
        .query_row(
            "SELECT p.user,p.role,p.app,p.app_admin,p.editor FROM principals p JOIN sessions s
         ON p.user=s.user WHERE s.digest=? AND s.expires>unixepoch()",
            [digest(token)],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?
        .ok_or(DENIED)?;
    if expected.is_some_and(|scope| scope != format!("{user}/{app}")) {
        return Err(Error(412, "session changed"));
    }
    let editable = role == "designer" && c.env == "DEV";
    let dev = c.env == "DEV";
    let write = dev && !admin && (editable || editor);
    let mut form = load(&tx, &app)?;
    let reply = match action {
        Action::Data(request) => {
            let access = super::records::Access {
                app: &app,
                user: &user,
                dev,
                admin,
                write,
            };
            let result = access.run(&tx, &form, request);
            if !matches!(&result, Err(Error(500.., _))) {
                tx.commit()?;
            }
            return result;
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
        Action::Read | Action::Save(_) => {
            if let Action::Save(bytes) = action {
                let proposed = serde_json::from_slice::<Form>(&bytes);
                let accepted = match proposed {
                    _ if !editable => Err(Error(403, "read-only form")),
                    Ok(f) if f.valid() && f.revision == form.revision => {
                        if f.fields != form.fields
                            && tx.query_row(
                                "SELECT EXISTS(SELECT 1 FROM records WHERE app=?)",
                                [&app],
                                |r| r.get::<_, bool>(0),
                            )?
                        {
                            Err(Error(409, "fields locked while records exist"))
                        } else {
                            Ok(f)
                        }
                    }
                    Ok(f) if f.valid() => Err(Error(409, "form changed, reload before saving")),
                    _ => Err(Error(422, "check title, labels and field types")),
                };
                match accepted {
                    Ok(mut f) => {
                        f.revision += 1;
                        tx.execute(
                            "UPDATE forms SET body=? WHERE app=?",
                            params![json!(f).to_string(), app],
                        )?;
                        form = f;
                        event(&tx, &app, &user, "save", form.revision, true)?;
                    }
                    Err(e) => {
                        event(&tx, &app, &user, "save", form.revision, false)?;
                        tx.commit()?;
                        return Err(e);
                    }
                }
            }
            let mut v = json!(form);
            v["app"] = json!(app);
            v["user"] = json!(user);
            v["editable"] = json!(editable);
            v["is_admin"] = json!(admin);
            v["can_write"] = json!(write);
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
            scoped(&mut db, &c, &latest, Action::Read, Some("bob/orders"))
                .unwrap_err()
                .0,
            412
        );
        assert!(scoped(&mut db, &c, &latest, Action::Read, Some("alice/inventory")).is_ok());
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
}
