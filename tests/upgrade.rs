//! Offline checks for web database upgrades up to schema 8.
//! Synthetic data only, each test in its own temporary directory. Keys are never printed.

use rusqlite::{Connection, params, types::Value};
use serde_json::Value as Json;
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

/// A stored form without field IDs, in one canonical spelling.
fn unidentified(body: &str) -> String {
    let mut form: Json = serde_json::from_str(body).unwrap();
    if let Some(fields) = form["fields"].as_array_mut() {
        for field in fields {
            field.as_object_mut().unwrap().remove("id");
        }
    }
    form.to_string()
}

/// A record body as the positional array it was before schema 7.
fn positional(db: &Connection, app: &str, body: &str) -> String {
    let stored: Json = serde_json::from_str(body).unwrap();
    if stored.is_array() {
        return body.to_string();
    }
    let form: String = db
        .query_row("SELECT body FROM forms WHERE app=?", [app], |r| r.get(0))
        .unwrap();
    let form: Json = serde_json::from_str(&form).unwrap();
    let fields = form["fields"].as_array().unwrap();
    assert_eq!(
        stored.as_object().unwrap().len(),
        fields.len(),
        "record keys do not match the form's field IDs"
    );
    fields
        .iter()
        .map(|f| stored[f["id"].as_str().unwrap()].clone())
        .collect::<Json>()
        .to_string()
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
            Ok((r.get(0)?, unidentified(&r.get::<_, String>(1)?)))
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
    assert_eq!(after.user_version, 8, "expected PRAGMA user_version=8");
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
    assert_eq!(first.user_version, 8);

    assert_key_printed(&issue(&s.db, ENV, "carol", "viewer", "inventory"));

    let second = state(&s.db);
    assert_eq!(second.user_version, 8, "version changed on reopen");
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
    for future in [8_i64, 1000] {
        let s = Sandbox::new("future");
        seed_0_2(&s.db);
        Connection::open(&s.db)
            .unwrap()
            .execute_batch(&format!("PRAGMA user_version={future}"))
            .unwrap();
        let before = state(&s.db);
        assert_eq!(before.user_version, future);

        let o = issue(&s.db, ENV, "bob", "viewer", "inventory");
        let msg = refused(&o);
        assert!(
            msg.contains("unsupported"),
            "future version {future} was not refused as unsupported: {msg}"
        );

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
    assert_eq!(state(&s.db).user_version, 8);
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
    let db = Connection::open(path).unwrap();
    collect(
        &db,
        "SELECT id,app,version,form_revision,body FROM records ORDER BY id",
        |r| {
            let app: String = r.get(1)?;
            let body = positional(&db, &app, &r.get::<_, String>(4)?);
            Ok((r.get(0)?, app, r.get(2)?, r.get(3)?, body))
        },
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
    assert_eq!(after.user_version, 8);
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

const MIGRATION_0_4: &str = include_str!("../src/web/migration_004.sql");
const FORM_ORDERS: &str = r#"{"revision":1,"title":"Orders","fields":[{"label":"Order","kind":"text","required":false}]}"#;

/// A synthetic real 0.4 database: the shipped 0.3 and 0.4 migrations, a second app, and rows in every 0.4 table.
fn seed_0_4(path: &Path) {
    seed_0_3(path);
    let db = Connection::open(path).unwrap();
    db.execute_batch(MIGRATION_0_4).unwrap();
    db.execute(
        "INSERT INTO forms VALUES(?,?)",
        params!["orders", FORM_ORDERS],
    )
    .unwrap();
    db.execute(
        "INSERT INTO catalogs VALUES('inventory','{\"synthetic\":true}')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO import_previews VALUES('viewer1',X'0102','inventory',X'0304',1,unixepoch()+600)",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO records(app,version,form_revision,body) VALUES('orders',1,1,'[\"kept-order\"]')",
        [],
    )
    .unwrap();
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

/// Every row of a table, read without assuming its columns.
fn all_rows(db: &Connection, table: &str) -> Vec<Vec<Value>> {
    let mut stmt = db
        .prepare(&format!("SELECT * FROM \"{table}\" ORDER BY rowid"))
        .unwrap();
    let width = stmt.column_count();
    stmt.query_map([], |r| {
        (0..width)
            .map(|i| r.get::<_, Value>(i))
            .collect::<rusqlite::Result<Vec<Value>>>()
    })
    .unwrap()
    .collect::<rusqlite::Result<Vec<_>>>()
    .unwrap()
}

/// Rows with form and record bodies in their pre-schema-7 meaning.
fn comparable_rows(db: &Connection, table: &str) -> Vec<Vec<Value>> {
    let mut rows = all_rows(db, table);
    let text = |v: &Value| match v {
        Value::Text(t) => t.clone(),
        other => panic!("expected text, got {other:?}"),
    };
    for row in &mut rows {
        match table {
            "forms" => row[1] = Value::Text(unidentified(&text(&row[1]))),
            // A sentinel table under the same name has other columns.
            "form_history" if row.len() > 2 => row[2] = Value::Text(unidentified(&text(&row[2]))),
            "records" if row.len() == 5 => {
                row[4] = Value::Text(positional(db, &text(&row[1]), &text(&row[4])))
            }
            _ => {}
        }
    }
    rows
}

/// Every user table with all of its rows, in table-name order.
fn dump(path: &Path) -> Vec<(String, Vec<Vec<Value>>)> {
    let db = Connection::open(path).unwrap();
    let names = collect(
        &db,
        "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
        |r| r.get::<_, String>(0),
    );
    names
        .into_iter()
        .map(|t| {
            let rows = comparable_rows(&db, &t);
            (t, rows)
        })
        .collect()
}

/// Every table that existed before must still hold its old rows in order. Upgrades may only append.
fn assert_rows_kept(before: &[(String, Vec<Vec<Value>>)], after: &[(String, Vec<Vec<Value>>)]) {
    for (table, rows) in before {
        let kept = after
            .iter()
            .find(|(t, _)| t == table)
            .map(|(_, r)| r)
            .unwrap_or_else(|| panic!("table {table} disappeared"));
        // Schema 3 appends columns to existing events and principals.
        assert!(
            kept.len() >= rows.len()
                && kept.iter().zip(rows).all(|(new, old)| new.starts_with(old)),
            "rows of {table} changed"
        );
    }
}

/// The one table schema 5 adds, found by diffing sqlite_master. Its name is never assumed.
fn history_table(before: &State, after: &State) -> String {
    let added: Vec<&String> = after
        .tables
        .iter()
        .filter(|t| {
            !before.tables.contains(t)
                && !matches!(
                    t.as_str(),
                    "records" | "sqlite_sequence" | "catalogs" | "import_previews" | "saved_views"
                )
        })
        .collect();
    assert_eq!(
        added.len(),
        1,
        "schema 5 must add exactly one history table, found {added:?}"
    );
    added[0].clone()
}

/// The upgrade seeds one snapshot per existing app: its current form, revision 1, no actor,
/// no restore source, stamped at migration time. Returns the history table's name.
fn assert_seeded_history(path: &Path, before: &State, started: i64, ended: i64) -> String {
    let after = state(path);
    assert_eq!(after.user_version, 8, "expected PRAGMA user_version=8");
    let table = history_table(before, &after);

    let db = Connection::open(path).unwrap();
    let cols = collect(
        &db,
        &format!("SELECT name FROM pragma_table_info('{table}')"),
        |r| r.get::<_, String>(0),
    );
    let col = |name: &str| {
        cols.iter()
            .position(|c| c == name)
            .unwrap_or_else(|| panic!("{table} has no {name} column"))
    };
    let (app_col, rev_col, actor_col, at_col, restored_col) = (
        col("app"),
        col("revision"),
        col("user"),
        col("at"),
        col("restored_from"),
    );

    let rows = comparable_rows(&db, &table);
    assert_eq!(
        rows.len(),
        before.forms.len(),
        "expected exactly one seeded snapshot per app"
    );
    for (app, body) in &before.forms {
        let hits: Vec<&Vec<Value>> = rows
            .iter()
            .filter(|r| {
                r[app_col] == Value::Text(app.clone()) && r.contains(&Value::Text(body.clone()))
            })
            .collect();
        assert_eq!(
            hits.len(),
            1,
            "app {app} needs exactly one snapshot holding its current form"
        );
        let r = hits[0];
        assert_eq!(r[rev_col], Value::Integer(1), "seeded revision of {app}");
        assert_eq!(
            r[actor_col],
            Value::Null,
            "seed actor of {app} must be null"
        );
        assert_eq!(
            r[restored_col],
            Value::Null,
            "seed restored_from of {app} must be null"
        );
        match r[at_col] {
            Value::Integer(t) => assert!(
                started <= t && t <= ended,
                "seed time {t} of {app} is outside the migration window"
            ),
            ref other => panic!("seed at of {app} is not unix seconds: {other:?}"),
        }
    }
    table
}

#[test]
fn upgrades_from_0_2_0_3_and_0_4_seed_history_for_every_app() {
    for (label, seed, version) in [
        ("hist-from2", seed_0_2 as fn(&Path), 0),
        ("hist-from3", seed_0_3 as fn(&Path), 3),
        ("hist-from4", seed_0_4 as fn(&Path), 4),
    ] {
        let s = Sandbox::new(label);
        seed(&s.db);
        let before = state(&s.db);
        assert_eq!(before.user_version, version, "{label} seed version");
        let kept = dump(&s.db);

        let started = now();
        assert_key_printed(&issue(&s.db, ENV, "bob", "viewer", "inventory"));
        let ended = now();

        assert_seeded_history(&s.db, &before, started, ended);
        assert_rows_kept(&kept, &dump(&s.db));
    }
}

#[test]
fn upgrade_from_0_4_keeps_every_schema_4_row() {
    let s = Sandbox::new("from4-rows");
    seed_0_4(&s.db);
    let before = state(&s.db);
    assert_eq!(before.user_version, 4);
    let kept = dump(&s.db);
    assert_eq!(records(&s.db).len(), 2, "synthetic records missing");

    assert_key_printed(&issue(&s.db, ENV, "bob", "viewer", "inventory"));

    let after = state(&s.db);
    assert_eq!(after.user_version, 8);
    assert_eq!(after.identity, before.identity, "identity changed");
    assert_eq!(after.forms, before.forms, "form rows changed");
    assert_eq!(after.sessions, before.sessions, "existing session changed");
    assert!(after.principals.starts_with(&before.principals));
    assert!(after.events.starts_with(&before.events));
    assert_eq!(records(&s.db).len(), 2, "records changed");
    assert_rows_kept(&kept, &dump(&s.db));
}

#[test]
fn schema_5_history_rows_are_immutable() {
    let s = Sandbox::new("immutable");
    seed_0_4(&s.db);
    let before = state(&s.db);
    assert_key_printed(&issue(&s.db, ENV, "bob", "viewer", "inventory"));
    let table = history_table(&before, &state(&s.db));

    let db = Connection::open(&s.db).unwrap();
    let rows = all_rows(&db, &table);
    assert_eq!(rows.len(), 2, "expected one seeded snapshot per app");
    assert!(
        db.execute(&format!("DELETE FROM \"{table}\""), []).is_err(),
        "history rows can be deleted"
    );
    assert!(
        db.execute(&format!("UPDATE \"{table}\" SET revision=revision+1"), [])
            .is_err(),
        "history rows can be updated"
    );
    assert_eq!(all_rows(&db, &table), rows, "history rows changed");
}

#[test]
fn reopening_upgraded_database_keeps_history_unchanged() {
    let s = Sandbox::new("hist-reopen");
    seed_0_4(&s.db);
    let before = state(&s.db);
    assert_key_printed(&issue(&s.db, ENV, "bob", "viewer", "inventory"));
    let table = history_table(&before, &state(&s.db));
    let first = all_rows(&Connection::open(&s.db).unwrap(), &table);

    assert_key_printed(&issue(&s.db, ENV, "carol", "viewer", "inventory"));

    assert_eq!(
        all_rows(&Connection::open(&s.db).unwrap(), &table),
        first,
        "reopening changed the history"
    );
}

/// The history table's name, learned by running the shipped upgrade once on a scratch copy.
fn discover_history_table() -> String {
    let s = Sandbox::new("discover");
    seed_0_4(&s.db);
    let before = state(&s.db);
    assert_key_printed(&issue(&s.db, ENV, "bob", "viewer", "inventory"));
    history_table(&before, &state(&s.db))
}

#[test]
fn failed_schema_5_step_from_0_4_rolls_back_and_retry_succeeds() {
    let table = discover_history_table();

    let s = Sandbox::new("fail5");
    seed_0_4(&s.db);
    // A conflicting table under the history name makes the upgrade's CREATE fail.
    Connection::open(&s.db)
        .unwrap()
        .execute_batch(&format!(
            "CREATE TABLE \"{table}\"(sentinel TEXT NOT NULL); INSERT INTO \"{table}\" VALUES('keep');"
        ))
        .unwrap();
    let before = state(&s.db);
    let kept = dump(&s.db);

    refused(&issue(&s.db, ENV, "bob", "viewer", "inventory"));

    assert_eq!(
        state(&s.db),
        before,
        "failed schema 5 step left partial changes"
    );
    assert_eq!(dump(&s.db), kept, "failed schema 5 step changed data");
    assert_eq!(
        state(&s.db).user_version,
        4,
        "version advanced after failure"
    );
    assert!(!state(&s.db).principals.iter().any(|p| p.0 == "bob"));
    let sentinel: String = Connection::open(&s.db)
        .unwrap()
        .query_row(&format!("SELECT sentinel FROM \"{table}\""), [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(sentinel, "keep", "pre-existing table data was altered");

    // Remove the conflict: the same command upgrades cleanly, with no residue from the failure.
    Connection::open(&s.db)
        .unwrap()
        .execute_batch(&format!("DROP TABLE \"{table}\""))
        .unwrap();
    let base = state(&s.db);
    let started = now();
    assert_key_printed(&issue(&s.db, ENV, "bob", "viewer", "inventory"));
    let ended = now();
    assert_eq!(assert_seeded_history(&s.db, &base, started, ended), table);
}

const MIGRATION_0_5: &str = include_str!("../src/web/migration_005.sql");

/// A synthetic real 0.5 database: the shipped 0.3–0.5 migrations and every schema-5 row.
fn seed_0_5(path: &Path) {
    seed_0_4(path);
    Connection::open(path)
        .unwrap()
        .execute_batch(MIGRATION_0_5)
        .unwrap();
}

#[test]
fn upgrade_from_0_5_keeps_every_schema_5_row() {
    let s = Sandbox::new("from5-rows");
    seed_0_5(&s.db);
    let before = state(&s.db);
    assert_eq!(before.user_version, 5);
    assert!(
        before.tables.iter().any(|t| t == "form_history"),
        "schema 5 seed is missing form history"
    );
    assert!(
        !before.tables.iter().any(|t| t == "saved_views"),
        "schema 5 seed already has saved_views"
    );
    let kept = dump(&s.db);
    assert_eq!(records(&s.db).len(), 2, "synthetic records missing");

    assert_key_printed(&issue(&s.db, ENV, "bob", "viewer", "inventory"));

    let after = state(&s.db);
    assert_eq!(after.user_version, 8);
    assert!(
        after.tables.iter().any(|t| t == "saved_views"),
        "saved_views missing after upgrade"
    );
    assert_eq!(after.identity, before.identity, "identity changed");
    assert_eq!(after.forms, before.forms, "form rows changed");
    assert_eq!(after.sessions, before.sessions, "existing session changed");
    assert!(after.principals.starts_with(&before.principals));
    assert!(after.events.starts_with(&before.events));
    assert_eq!(records(&s.db).len(), 2, "records changed");
    assert_rows_kept(&kept, &dump(&s.db));
    let views: i64 = Connection::open(&s.db)
        .unwrap()
        .query_row("SELECT count(*) FROM saved_views", [], |r| r.get(0))
        .unwrap();
    assert_eq!(views, 0, "upgrade invented saved views");
}

#[test]
fn failed_schema_6_step_from_0_5_rolls_back_and_retry_succeeds() {
    let s = Sandbox::new("fail6");
    seed_0_5(&s.db);
    // A conflicting table under the saved_views name makes the upgrade's CREATE fail.
    Connection::open(&s.db)
        .unwrap()
        .execute_batch(
            "CREATE TABLE saved_views(sentinel TEXT NOT NULL); INSERT INTO saved_views VALUES('keep');",
        )
        .unwrap();
    let before = state(&s.db);
    let kept = dump(&s.db);

    refused(&issue(&s.db, ENV, "bob", "viewer", "inventory"));

    assert_eq!(
        state(&s.db),
        before,
        "failed schema 6 step left partial changes"
    );
    assert_eq!(dump(&s.db), kept, "failed schema 6 step changed data");
    assert_eq!(
        state(&s.db).user_version,
        5,
        "version advanced after failure"
    );
    assert!(!state(&s.db).principals.iter().any(|p| p.0 == "bob"));
    let sentinel: String = Connection::open(&s.db)
        .unwrap()
        .query_row("SELECT sentinel FROM saved_views", [], |r| r.get(0))
        .unwrap();
    assert_eq!(sentinel, "keep", "pre-existing table data was altered");

    // Remove the conflict: the same command upgrades cleanly, with no residue from the failure.
    Connection::open(&s.db)
        .unwrap()
        .execute_batch("DROP TABLE saved_views")
        .unwrap();
    let base = dump(&s.db);
    assert_key_printed(&issue(&s.db, ENV, "bob", "viewer", "inventory"));
    assert_eq!(state(&s.db).user_version, 8);
    assert_rows_kept(&base, &dump(&s.db));
    let views: i64 = Connection::open(&s.db)
        .unwrap()
        .query_row("SELECT count(*) FROM saved_views", [], |r| r.get(0))
        .unwrap();
    assert_eq!(views, 0, "retry invented saved views");
}

const MIGRATION_0_6: &str = include_str!("../src/web/migration_006.sql");

/// A synthetic real 0.16 database: schema 6 with a padded record and a saved view.
fn seed_0_16(path: &Path) {
    seed_0_5(path);
    let db = Connection::open(path).unwrap();
    db.execute_batch(MIGRATION_0_6).unwrap();
    db.execute(
        "INSERT INTO saved_views(app,name,query,revision,user) VALUES('inventory','mine',?,1,'viewer1')",
        [r#"{"q":"","sort":{"by":0,"dir":"asc"},"filter":null}"#],
    )
    .unwrap();
}

#[test]
fn upgrade_from_schema_6_issues_ids_and_keeps_every_row() {
    let s = Sandbox::new("from6");
    seed_0_16(&s.db);
    let kept = dump(&s.db);
    let before = records(&s.db);

    assert_key_printed(&issue(&s.db, ENV, "bob", "viewer", "inventory"));

    assert_eq!(state(&s.db).user_version, 8);
    assert_eq!(records(&s.db), before, "record meaning or identity changed");
    let db = Connection::open(&s.db).unwrap();
    let text = |sql: &str| db.query_row(sql, [], |r| r.get::<_, String>(0)).unwrap();
    let form: Json =
        serde_json::from_str(&text("SELECT body FROM forms WHERE app='inventory'")).unwrap();
    let id = form["fields"][0]["id"].as_str().unwrap();
    assert!(id.starts_with("isv."));
    let history: Json = serde_json::from_str(&text(
        "SELECT body FROM form_history WHERE app='inventory' AND revision=1",
    ))
    .unwrap();
    assert_eq!(history["fields"][0]["id"], id);
    let record: Json =
        serde_json::from_str(&text("SELECT body FROM records WHERE app='inventory'")).unwrap();
    assert_eq!(record, serde_json::json!({ id: "kept" }));
    let view: Json = serde_json::from_str(&text("SELECT query FROM saved_views")).unwrap();
    assert_eq!(view["sort"]["by"], id);
    for (table, rows) in &kept {
        if table != "saved_views" {
            let after = comparable_rows(&db, table);
            assert!(
                after.len() >= rows.len() && after.iter().zip(rows).all(|(n, o)| n == o),
                "rows of {table} changed"
            );
        }
    }
}

#[test]
fn failed_schema_7_step_rolls_back_and_retry_succeeds() {
    let s = Sandbox::new("fail7");
    seed_0_16(&s.db);
    let db = Connection::open(&s.db).unwrap();
    // Wider than its form: converting it would drop a value, so the upgrade stops
    // after history and the first app are already rewritten.
    db.execute_batch("UPDATE records SET body='[\"kept-order\",\"extra\"]' WHERE app='orders'")
        .unwrap();
    let tables = [
        "forms",
        "form_history",
        "records",
        "saved_views",
        "principals",
    ];
    let raw = || tables.map(|t| all_rows(&db, t));
    let before = raw();

    refused(&issue(&s.db, ENV, "bob", "viewer", "inventory"));

    assert_eq!(raw(), before, "failed schema 7 step changed data");
    assert_eq!(state(&s.db).user_version, 6);
    assert!(
        db.execute("UPDATE form_history SET user='x'", []).is_err(),
        "history lost its protection"
    );

    db.execute_batch("UPDATE records SET body='[\"kept-order\"]' WHERE app='orders'")
        .unwrap();
    assert_key_printed(&issue(&s.db, ENV, "bob", "viewer", "inventory"));
    assert_eq!(state(&s.db).user_version, 8);
}
