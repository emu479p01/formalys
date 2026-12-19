//! Offline checks for the 0.2 -> 0.4 and 0.3 -> 0.4 web database upgrades.
//! Synthetic data only, each test in its own temporary directory. Keys are never printed.

use rusqlite::{Connection, params};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::atomic::{AtomicUsize, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

/// The 0.2 baseline. Deliberately unchanged: the upgrade is proven against it.
const SCHEMA_0_2: &str = include_str!("../src/web/schema.sql");
const INSTANCE: &str = "demo";
const ENV: &str = "DEV";
const ORIGIN: &str = "https://demo.test:8443";
const FORM: &str = r#"{"revision":1,"title":"Inventory","fields":[{"label":"Item","kind":"text","required":true}]}"#;

static NEXT: AtomicUsize = AtomicUsize::new(0);

struct Sandbox {
    dir: PathBuf,
    db: PathBuf,
}

impl Sandbox {
    fn new(label: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "formalys-upgrade-{label}-{}-{n}-{nanos}",
            std::process::id()
        ));
        fs::create_dir(&dir).unwrap();
        let db = dir.join("web.db");
        Self { dir, db }
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn digest(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}

/// A synthetic 0.2 database: identity, one app form, one viewer, one live session, one audit event.
fn seed_0_2(path: &Path) {
    let db = Connection::open(path).unwrap();
    db.execute_batch(SCHEMA_0_2).unwrap();
    db.execute(
        "INSERT INTO web_identity VALUES(1,?,?,?)",
        params![INSTANCE, ENV, ORIGIN],
    )
    .unwrap();
    db.execute("INSERT INTO forms VALUES(?,?)", params!["inventory", FORM])
        .unwrap();
    db.execute(
        "INSERT INTO principals VALUES(?,?,?,?)",
        params![
            "viewer1",
            "viewer",
            "inventory",
            digest("synthetic-viewer-key")
        ],
    )
    .unwrap();
    db.execute(
        "INSERT INTO sessions VALUES(?,?,unixepoch()+1800)",
        params![digest("synthetic-session"), "viewer1"],
    )
    .unwrap();
    db.execute(
        "INSERT INTO events(app,user,action,revision,ok) VALUES('inventory','viewer1','login',1,1)",
        [],
    )
    .unwrap();
}

fn collect<T>(
    db: &Connection,
    sql: &str,
    f: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
) -> Vec<T> {
    let mut stmt = db.prepare(sql).unwrap();
    stmt.query_map([], f)
        .unwrap()
        .collect::<rusqlite::Result<Vec<T>>>()
        .unwrap()
}

/// Everything the upgrade must preserve, read straight from SQLite.
#[derive(Debug, PartialEq, Eq)]
struct State {
    user_version: i64,
    tables: Vec<String>,
    identity: (String, String, String),
    forms: Vec<(String, String)>,
    principals: Vec<(String, String, String, Vec<u8>)>,
    sessions: Vec<(Vec<u8>, String, i64)>,
    events: Vec<(i64, String, String, String, i64, i64)>,
}

fn state(path: &Path) -> State {
    let db = Connection::open(path).unwrap();
    State {
        user_version: db
            .query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        tables: collect(
            &db,
            "SELECT name FROM sqlite_master WHERE type='table' ORDER BY name",
            |r| r.get::<_, String>(0),
        ),
        identity: db
            .query_row("SELECT instance,env,origin FROM web_identity", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .unwrap(),
        forms: collect(&db, "SELECT app,body FROM forms ORDER BY rowid", |r| {
            Ok((r.get(0)?, r.get(1)?))
        }),
        principals: collect(
            &db,
            "SELECT user,role,app,digest FROM principals ORDER BY rowid",
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        ),
        sessions: collect(
            &db,
            "SELECT digest,user,expires FROM sessions ORDER BY rowid",
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        ),
        events: collect(
            &db,
            "SELECT id,app,user,action,revision,ok FROM events ORDER BY id",
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            },
        ),
    }
}

fn web(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_formalys-web"))
        .args(args)
        .output()
        .unwrap()
}

fn issue(db: &Path, env: &str, user: &str, role: &str, app: &str) -> Output {
    let db = db.to_str().unwrap();
    web(&["issue", db, INSTANCE, env, ORIGIN, user, role, app])
}

/// Success path: exactly one newline-terminated line of 64 lowercase hex. The key is never printed.
fn assert_key_printed(o: &Output) {
    assert!(
        o.status.success(),
        "issue failed: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    let body = o
        .stdout
        .strip_suffix(b"\n")
        .expect("issue must print a newline-terminated key");
    assert_eq!(body.len(), 64, "key must be 64 characters");
    assert!(
        body.iter()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b)),
        "key must be lowercase hex"
    );
}

/// Failure path: non-zero exit and nothing on stdout (so no key leaks). Returns stderr.
fn refused(o: &Output) -> String {
    assert!(!o.status.success(), "expected the command to be refused");
    assert!(o.stdout.is_empty(), "refused command wrote to stdout");
    String::from_utf8_lossy(&o.stderr).into_owned()
}

#[test]
fn synthetic_0_2_baseline_has_no_version_and_no_records_table() {
    let s = Sandbox::new("baseline");
    seed_0_2(&s.db);
    let st = state(&s.db);
    assert_eq!(st.user_version, 0);
    assert!(!st.tables.iter().any(|t| t == "records"));
    assert_eq!(st.principals.len(), 1);
    assert_eq!(st.sessions.len(), 1);
    assert_eq!(st.events.len(), 1);
}

#[test]
fn mismatched_env_is_refused_and_does_not_migrate() {
    let s = Sandbox::new("env");
    seed_0_2(&s.db);
    let before = state(&s.db);

    let o = issue(&s.db, "UAT", "bob", "viewer", "inventory");
    let msg = refused(&o);
    assert!(msg.contains("mismatch"), "wrong refusal: {msg}");

    assert_eq!(state(&s.db), before, "mismatched ENV changed the database");
}

#[test]
fn correct_issue_for_another_account_migrates_and_keeps_data() {
    let s = Sandbox::new("migrate");
    seed_0_2(&s.db);
    let before = state(&s.db);

    let o = issue(&s.db, ENV, "bob", "viewer", "inventory");
    assert_key_printed(&o);

    let after = state(&s.db);
    assert_eq!(after.user_version, 4, "expected PRAGMA user_version=4");
    assert!(
        after.tables.iter().any(|t| t == "records"),
        "records table missing after upgrade"
    );
    assert_eq!(after.identity, before.identity, "identity changed");
    assert_eq!(after.forms, before.forms, "form rows changed");
    assert_eq!(after.sessions, before.sessions, "existing session changed");
    assert!(
        after.events.starts_with(&before.events),
        "existing audit events were not preserved"
    );

    let n = before.principals.len();
    assert_eq!(
        after.principals.len(),
        n + 1,
        "expected exactly the new account"
    );
    assert_eq!(
        after.principals[..n],
        before.principals[..],
        "existing principal changed"
    );
    assert_eq!(after.principals[n].0, "bob");
    assert_eq!(after.principals[n].1, "viewer");
    assert_eq!(after.principals[n].2, "inventory");
}

#[test]
fn reopening_upgraded_database_is_idempotent() {
    let s = Sandbox::new("reopen");
    seed_0_2(&s.db);
    assert_key_printed(&issue(&s.db, ENV, "bob", "viewer", "inventory"));
    let first = state(&s.db);
    assert_eq!(first.user_version, 4);

    assert_key_printed(&issue(&s.db, ENV, "carol", "viewer", "inventory"));

    let second = state(&s.db);
    assert_eq!(second.user_version, 4, "version changed on reopen");
    assert_eq!(second.tables, first.tables, "schema changed on reopen");
    assert_eq!(second.identity, first.identity);
    assert_eq!(second.forms, first.forms);
    assert_eq!(second.sessions, first.sessions);
    assert!(second.events.starts_with(&first.events));
    assert!(second.principals.starts_with(&first.principals));
    assert_eq!(second.principals.len(), first.principals.len() + 1);
    assert_eq!(second.principals.last().unwrap().0, "carol");
}

#[test]
fn future_schema_version_is_rejected_without_changes() {
    for future in [5_i64, 1000] {
        let s = Sandbox::new("future");
        seed_0_2(&s.db);
        Connection::open(&s.db)
            .unwrap()
            .execute_batch(&format!("PRAGMA user_version={future}"))
            .unwrap();
        let before = state(&s.db);
        assert_eq!(before.user_version, future);

        let o = issue(&s.db, ENV, "bob", "viewer", "inventory");
        refused(&o);

        assert_eq!(state(&s.db), before, "future version {future} was modified");
    }
}

#[test]
fn failed_migration_rolls_back_completely_and_retry_succeeds() {
    let s = Sandbox::new("rollback");
    seed_0_2(&s.db);
    // A pre-existing records table makes the upgrade's CREATE TABLE records fail.
    {
        let db = Connection::open(&s.db).unwrap();
        db.execute_batch("CREATE TABLE records(sentinel TEXT NOT NULL)")
            .unwrap();
        db.execute("INSERT INTO records VALUES('keep')", [])
            .unwrap();
    }
    let before = state(&s.db);

    let o = issue(&s.db, ENV, "bob", "viewer", "inventory");
    refused(&o);

    let after = state(&s.db);
    assert_eq!(after, before, "failed migration left partial changes");
    assert_eq!(after.user_version, 0, "version advanced after failure");
    assert!(!after.principals.iter().any(|p| p.0 == "bob"));

    let sentinel: String = Connection::open(&s.db)
        .unwrap()
        .query_row("SELECT sentinel FROM records", [], |r| r.get(0))
        .unwrap();
    assert_eq!(sentinel, "keep", "pre-existing records data was altered");

    // Once the conflict is removed, the same command upgrades cleanly: no residue from the failure.
    Connection::open(&s.db)
        .unwrap()
        .execute_batch("DROP TABLE records")
        .unwrap();
    assert_key_printed(&issue(&s.db, ENV, "bob", "viewer", "inventory"));
    assert_eq!(state(&s.db).user_version, 4);
}

const MIGRATION_0_3: &str = include_str!("../src/web/migration_003.sql");

/// A synthetic 0.3 database: the 0.2 seed upgraded, plus one record.
fn seed_0_3(path: &Path) {
    seed_0_2(path);
    let db = Connection::open(path).unwrap();
    db.execute_batch(MIGRATION_0_3).unwrap();
    db.execute(
        "INSERT INTO records(app,version,form_revision,body) VALUES('inventory',2,1,'[\"kept\"]')",
        [],
    )
    .unwrap();
}

fn records(path: &Path) -> Vec<(i64, String, i64, i64, String)> {
    collect(
        &Connection::open(path).unwrap(),
        "SELECT id,app,version,form_revision,body FROM records ORDER BY id",
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
    )
}

#[test]
fn upgrade_from_0_3_keeps_records_and_adds_tables() {
    let s = Sandbox::new("from3");
    seed_0_3(&s.db);
    let before = state(&s.db);
    let kept = records(&s.db);
    assert_eq!(before.user_version, 3);

    assert_key_printed(&issue(&s.db, ENV, "bob", "viewer", "inventory"));

    let after = state(&s.db);
    assert_eq!(after.user_version, 4);
    for table in ["catalogs", "import_previews"] {
        assert!(after.tables.iter().any(|t| t == table), "{table} missing");
    }
    assert_eq!(records(&s.db), kept, "records changed");
    assert_eq!(after.forms, before.forms);
    assert_eq!(after.sessions, before.sessions);
    assert!(after.principals.starts_with(&before.principals));
    assert!(after.events.starts_with(&before.events));
}

#[test]
fn failed_0_4_step_rolls_back_the_whole_upgrade() {
    for (label, seed, version) in [
        ("fail-from2", seed_0_2 as fn(&Path), 0),
        ("fail-from3", seed_0_3 as fn(&Path), 3),
    ] {
        let s = Sandbox::new(label);
        seed(&s.db);
        // A conflicting table makes the second new table fail after the first one exists.
        Connection::open(&s.db)
            .unwrap()
            .execute_batch("CREATE TABLE import_previews(sentinel TEXT)")
            .unwrap();
        let before = state(&s.db);

        refused(&issue(&s.db, ENV, "bob", "viewer", "inventory"));

        assert_eq!(state(&s.db), before, "{label} left partial changes");
        assert_eq!(state(&s.db).user_version, version);
    }
}
