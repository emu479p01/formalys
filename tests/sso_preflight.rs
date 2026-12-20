//! Black-box integration tests for `formalys-web sso-preflight`.
//! Synthetic data only; each case uses its own temporary directory. Keys are never printed.

use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

const PLAN_FORMAT: &str = "formalys.sso-mapping-plan.v1";
const REPORT_FORMAT: &str = "formalys.sso-preflight-report.v1";
const NEXT_STEP: &str = "Read only. Preflight only checks existing accounts; no SSO login, linking or database changes were performed.";
const MAX_PLAN_BYTES: usize = 256 * 1024;
const MAX_MAPPINGS: usize = 1000;

const SENTINEL_ISSUER: &str = "https://secret-idp.test/realms/hidden";
const SENTINEL_SUBJECT: &str = "subject-SECRET-999";
const SENTINEL_TOKEN: &str = "secret-sentinel-token-42";
const SENTINEL_EMAIL: &str = "alice@sentinel.example.test";

#[derive(Clone, Copy)]
struct Ctx<'a> {
    env: &'a str,
    instance: &'a str,
    origin: &'a str,
}

const DEV: Ctx<'static> = Ctx {
    env: "DEV",
    instance: "demo",
    origin: "https://demo.test:8443",
};
const UAT: Ctx<'static> = Ctx { env: "UAT", ..DEV };
const PROD: Ctx<'static> = Ctx { env: "PROD", ..DEV };

static NEXT: AtomicUsize = AtomicUsize::new(0);

struct Sandbox {
    dir: PathBuf,
    db: String,
}

impl Sandbox {
    fn new(label: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "formalys-sso-{label}-{}-{n}-{nanos}",
            std::process::id()
        ));
        fs::create_dir(&dir).unwrap();
        let db = dir.join("web.db").to_str().unwrap().to_owned();
        Self { dir, db }
    }

    fn path(&self) -> PathBuf {
        PathBuf::from(&self.db)
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn web(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_formalys-web"))
        .args(args)
        .output()
        .unwrap()
}

fn init(db: &str, c: Ctx) -> Output {
    web(&["init", db, c.instance, c.env, c.origin])
}

fn issue(db: &str, c: Ctx, user: &str, role: &str, app: &str) -> Output {
    web(&["issue", db, c.instance, c.env, c.origin, user, role, app])
}

fn fresh(label: &str, c: Ctx) -> Sandbox {
    let s = Sandbox::new(label);
    let o = init(&s.db, c);
    assert!(o.status.success(), "init failed: {}", stderr(&o));
    s
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn plan(rows: &[Value]) -> Vec<u8> {
    json!({ "format": PLAN_FORMAT, "mappings": rows })
        .to_string()
        .into_bytes()
}

fn row(issuer: &str, subject: &str, user: &str, app: &str, role: &str) -> Value {
    json!({
        "issuer": issuer,
        "subject": subject,
        "user": user,
        "app": app,
        "expected_role": role,
    })
}

fn preflight(db: &str, c: Ctx, plan_bytes: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_formalys-web"))
        .args(["sso-preflight", db, c.instance, c.env, c.origin])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.as_mut().unwrap().write_all(plan_bytes).unwrap();
    child.wait_with_output().unwrap()
}

fn seed_inventory(db: &str, c: Ctx) {
    for (user, role) in [
        ("alice", "designer"),
        ("bob", "viewer"),
        ("erin", "viewer"),
        ("boss", "app-admin"),
        ("dana", "viewer"),
        ("cara", "viewer"),
        ("carl", "viewer"),
        ("ida", "viewer"),
        ("idb", "viewer"),
    ] {
        assert!(issue(db, c, user, role, "inventory").status.success());
    }
    let conn = Connection::open(db).unwrap();
    conn.execute("UPDATE principals SET editor=1 WHERE user='erin'", [])
        .unwrap();
}

fn seed_dev(db: &str) {
    seed_inventory(db, DEV);
    assert!(
        issue(db, DEV, "owen", "designer", "orders")
            .status
            .success()
    );
}

fn codes(report: &Value, index: usize) -> Vec<String> {
    report["rows"][index]["issues"]
        .as_array()
        .unwrap()
        .iter()
        .map(|issue| issue["code"].as_str().unwrap().to_string())
        .collect()
}

fn report_stdout(o: &Output) -> Value {
    assert!(
        o.status.success() || !o.stdout.is_empty(),
        "expected JSON on stdout when rows were evaluated"
    );
    serde_json::from_slice(&o.stdout).expect("stdout must be valid JSON")
}

fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

fn events(path: &Path) -> i64 {
    Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .unwrap()
        .query_row("SELECT count(*) FROM events", [], |r| r.get(0))
        .unwrap()
}

fn assert_redacted(combined: &str, needles: &[&str]) {
    for needle in needles {
        assert!(
            !combined.contains(needle),
            "output leaked redacted value {:?}",
            needle
        );
    }
}

fn sentinel_leaks() -> [&'static str; 6] {
    [
        SENTINEL_ISSUER,
        SENTINEL_SUBJECT,
        SENTINEL_TOKEN,
        SENTINEL_EMAIL,
        "secret-idp",
        "realms/hidden",
    ]
}

#[test]
fn valid_plan_covers_four_roles_and_multiple_apps() {
    let s = fresh("valid-dev", DEV);
    seed_dev(&s.db);
    let bytes = plan(&[
        row(SENTINEL_ISSUER, "s-alice", "alice", "inventory", "designer"),
        row(SENTINEL_ISSUER, "s-bob", "bob", "inventory", "viewer"),
        row(SENTINEL_ISSUER, "s-erin", "erin", "inventory", "editor"),
        row(SENTINEL_ISSUER, "s-boss", "boss", "inventory", "app-admin"),
        row(SENTINEL_ISSUER, "s-owen", "owen", "orders", "designer"),
    ]);
    let o = preflight(&s.db, DEV, &bytes);
    assert!(o.status.success(), "stderr: {}", stderr(&o));
    assert!(stderr(&o).is_empty(), "success must not write stderr");
    let report = report_stdout(&o);
    assert_eq!(report["ok"], true);
    assert_eq!(report["format"], REPORT_FORMAT);
    assert_eq!(report["read_only"], true);
    assert_eq!(report["instance"], "demo");
    assert_eq!(report["env"], "DEV");
    assert_eq!(report["rows_total"], 5);
    assert_eq!(report["counts"], json!({ "ready": 5, "failed": 0 }));
    assert_eq!(report["issue_counts"], json!({}));
    assert_eq!(report["next_step"], NEXT_STEP);
    for i in 0..5 {
        assert_eq!(report["rows"][i]["row"], i);
        assert_eq!(report["rows"][i]["status"], "ready");
        assert_eq!(report["rows"][i]["issues"], json!([]));
    }
    assert_redacted(&stdout(&o), &sentinel_leaks());
}

#[test]
fn uat_and_prod_accept_matching_plans() {
    for c in [UAT, PROD] {
        let s = fresh("valid-env", c);
        seed_inventory(&s.db, c);
        let bytes = plan(&[
            row(SENTINEL_ISSUER, "s-alice", "alice", "inventory", "designer"),
            row(SENTINEL_ISSUER, "s-bob", "bob", "inventory", "viewer"),
            row(SENTINEL_ISSUER, "s-erin", "erin", "inventory", "editor"),
            row(SENTINEL_ISSUER, "s-boss", "boss", "inventory", "app-admin"),
        ]);
        let o = preflight(&s.db, c, &bytes);
        assert!(o.status.success(), "{} stderr: {}", c.env, stderr(&o));
        assert!(stderr(&o).is_empty());
        let report = report_stdout(&o);
        assert_eq!(report["ok"], true);
        assert_eq!(report["env"], c.env);
        assert_eq!(report["counts"]["ready"], 4);
    }
}

#[test]
fn viewer_editor_and_app_admin_role_mismatches() {
    let s = fresh("role-mismatch", DEV);
    seed_dev(&s.db);
    let bytes = plan(&[
        row(SENTINEL_ISSUER, "s-bob", "bob", "inventory", "editor"),
        row(SENTINEL_ISSUER, "s-erin", "erin", "inventory", "viewer"),
        row(SENTINEL_ISSUER, "s-boss", "boss", "inventory", "viewer"),
        row(SENTINEL_ISSUER, "s-boss2", "boss", "inventory", "editor"),
    ]);
    let o = preflight(&s.db, DEV, &bytes);
    assert!(!o.status.success());
    assert_eq!(stderr(&o).trim(), "sso preflight failed");
    let report = report_stdout(&o);
    assert_eq!(report["ok"], false);
    assert_eq!(codes(&report, 0), ["role_mismatch"]);
    assert_eq!(codes(&report, 1), ["role_mismatch"]);
    assert_eq!(codes(&report, 2), ["duplicate_target", "role_mismatch"]);
    assert_eq!(codes(&report, 3), ["duplicate_target", "role_mismatch"]);
    assert_redacted(&(stdout(&o) + &stderr(&o)), &sentinel_leaks());
}

#[test]
fn row_failures_emit_full_deterministic_report_and_static_stderr() {
    let s = fresh("row-fail", DEV);
    seed_dev(&s.db);
    let bytes = plan(&[
        row("http://idp.test", "s-a", "alice", "inventory", "designer"),
        row(SENTINEL_ISSUER, " bad", "bob", "inventory", "viewer"),
        row(SENTINEL_ISSUER, "s-c", "Alice", "inventory", "designer"),
        row(SENTINEL_ISSUER, "s-d", "cara", "system", "viewer"),
        row(SENTINEL_ISSUER, "s-e", "carl", "inventory", "admin"),
        row(SENTINEL_ISSUER, "dup", "ida", "inventory", "viewer"),
        row(SENTINEL_ISSUER, "dup", "idb", "inventory", "viewer"),
        row(SENTINEL_ISSUER, "s-h", "erin", "inventory", "editor"),
        row(SENTINEL_ISSUER, "s-i", "erin", "inventory", "editor"),
        row(SENTINEL_ISSUER, "s-j", "nobody", "missing", "viewer"),
        row(SENTINEL_ISSUER, "s-k", "owen", "inventory", "viewer"),
        row(SENTINEL_ISSUER, "s-l", "boss", "inventory", "viewer"),
        row("not a url", "", "BAD", "SYSTEM", "nope"),
    ]);
    let o = preflight(&s.db, DEV, &bytes);
    assert!(!o.status.success());
    assert_eq!(stderr(&o).trim(), "sso preflight failed");
    let report = report_stdout(&o);
    assert_eq!(report["ok"], false);
    assert_eq!(codes(&report, 0), ["invalid_issuer"]);
    assert_eq!(codes(&report, 1), ["invalid_subject"]);
    assert_eq!(codes(&report, 2), ["invalid_user"]);
    assert_eq!(codes(&report, 3), ["invalid_app"]);
    assert_eq!(codes(&report, 4), ["invalid_expected_role"]);
    assert_eq!(codes(&report, 5), ["duplicate_identity"]);
    assert_eq!(codes(&report, 6), ["duplicate_identity"]);
    assert_eq!(codes(&report, 7), ["duplicate_target"]);
    assert_eq!(codes(&report, 8), ["duplicate_target"]);
    assert_eq!(codes(&report, 9), ["unknown_app", "unknown_user"]);
    assert_eq!(codes(&report, 10), ["app_mismatch"]);
    assert_eq!(codes(&report, 11), ["role_mismatch"]);
    assert_eq!(
        codes(&report, 12),
        [
            "invalid_issuer",
            "invalid_subject",
            "invalid_user",
            "invalid_app",
            "invalid_expected_role"
        ]
    );
    let counts = report["issue_counts"].as_object().unwrap();
    let keys: Vec<_> = counts.keys().cloned().collect();
    let mut sorted = keys.clone();
    sorted.sort();
    assert_eq!(keys, sorted);
    assert_eq!(counts["duplicate_identity"], 2);
    assert_eq!(counts["duplicate_target"], 2);
    assert!(!stdout(&o).contains("orders"));
    assert_redacted(
        &(stdout(&o) + &stderr(&o)),
        &[
            SENTINEL_ISSUER,
            "http://idp",
            "Alice",
            "BAD",
            "SYSTEM",
            "nobody",
            "missing",
        ],
    );
}

#[test]
fn app_mismatch_does_not_emit_role_mismatch() {
    let s = fresh("app-mismatch", DEV);
    seed_dev(&s.db);
    let bytes = plan(&[row(
        SENTINEL_ISSUER,
        "s-owen",
        "owen",
        "inventory",
        "viewer",
    )]);
    let o = preflight(&s.db, DEV, &bytes);
    assert!(!o.status.success());
    let report = report_stdout(&o);
    assert_eq!(codes(&report, 0), ["app_mismatch"]);
    assert_redacted(&(stdout(&o) + &stderr(&o)), &sentinel_leaks());
}

#[test]
fn strict_plan_rejections_leave_stdout_empty_with_static_stderr() {
    let s = fresh("strict-json", DEV);
    seed_dev(&s.db);
    let valid_row = row(SENTINEL_ISSUER, "s-alice", "alice", "inventory", "designer");
    let dup_top = format!(
        r#"{{"format":"{PLAN_FORMAT}","format":"{PLAN_FORMAT}","mappings":[{}]}}"#,
        valid_row
    );
    let dup_row = format!(
        r#"{{"format":"{PLAN_FORMAT}","mappings":[{{"issuer":"{SENTINEL_ISSUER}","subject":"s","user":"alice","app":"inventory","expected_role":"designer","issuer":"{SENTINEL_ISSUER}"}}]}}"#
    );
    let token_field = format!(
        r#"{{"format":"{PLAN_FORMAT}","mappings":[{}],"token":"{SENTINEL_TOKEN}"}}"#,
        valid_row
    );
    let email_field = format!(
        r#"{{"format":"{PLAN_FORMAT}","mappings":[{{"issuer":"{SENTINEL_ISSUER}","subject":"s","user":"alice","app":"inventory","expected_role":"designer","email":"{SENTINEL_EMAIL}"}}]}}"#
    );
    let trailing = format!(
        r#"{{"format":"{PLAN_FORMAT}","mappings":[{}]}} trailing"#,
        valid_row
    );
    let empty_mappings = format!(r#"{{"format":"{PLAN_FORMAT}","mappings":[]}}"#);
    let mut over_rows = Vec::new();
    for i in 0..=MAX_MAPPINGS {
        over_rows.push(row(
            "https://a.test",
            &format!("subject-{i}"),
            "alice",
            "inventory",
            "designer",
        ));
    }
    let over_limit = plan(&over_rows);

    let cases: &[(&[u8], &str)] = &[
        (b"[]", "invalid mapping plan"),
        (b"null", "invalid mapping plan"),
        (dup_top.as_bytes(), "invalid mapping plan"),
        (dup_row.as_bytes(), "invalid mapping plan"),
        (token_field.as_bytes(), "invalid mapping plan"),
        (email_field.as_bytes(), "invalid mapping plan"),
        (trailing.as_bytes(), "invalid mapping plan"),
        (
            empty_mappings.as_bytes(),
            "mapping plan must contain at least one mapping",
        ),
        (
            &vec![b'x'; MAX_PLAN_BYTES + 1],
            "mapping plan exceeds 256 KiB limit",
        ),
        (&over_limit, "mapping plan exceeds 1000 mappings limit"),
        (b"", "empty mapping plan"),
    ];
    for (bytes, message) in cases {
        let o = preflight(&s.db, DEV, bytes);
        assert!(!o.status.success(), "expected refusal for {message}");
        assert!(o.stdout.is_empty(), "stdout must be empty for {message}");
        assert_eq!(stderr(&o).trim(), *message, "wrong stderr for {message}");
        assert_redacted(
            &(stdout(&o) + &stderr(&o)),
            &[SENTINEL_TOKEN, SENTINEL_EMAIL],
        );
    }
}

#[test]
fn missing_database_and_identity_errors_are_redacted() {
    let s = Sandbox::new("no-db");
    let bytes = plan(&[row(
        SENTINEL_ISSUER,
        "s-a",
        "alice",
        "inventory",
        "designer",
    )]);
    let o = preflight(&s.db, DEV, &bytes);
    assert!(!o.status.success());
    assert!(o.stdout.is_empty());
    assert_eq!(stderr(&o).trim(), "expected regular database file");

    let s = fresh("identity", DEV);
    seed_dev(&s.db);
    let wrong = preflight(
        &s.db,
        Ctx {
            instance: "other",
            ..DEV
        },
        &bytes,
    );
    assert!(!wrong.status.success());
    assert!(wrong.stdout.is_empty());
    assert_eq!(stderr(&wrong).trim(), "web database identity mismatch");

    #[cfg(unix)]
    {
        let link = s.dir.join("link.db");
        std::os::unix::fs::symlink(s.path(), &link).unwrap();
        let link_db = link.to_str().unwrap();
        let o = preflight(link_db, DEV, &bytes);
        assert!(!o.status.success());
        assert!(o.stdout.is_empty());
        assert_eq!(stderr(&o).trim(), "expected regular database file");
    }
}

#[test]
fn refuses_database_with_recovery_files_or_unsupported_format() {
    let s = fresh("unsupported-db", DEV);
    seed_dev(&s.db);
    let path = s.path();
    let bytes = plan(&[row(
        SENTINEL_ISSUER,
        "s-a",
        "alice",
        "inventory",
        "designer",
    )]);

    let before = fs::read(&path).unwrap();
    let journal = sidecar(&path, "-journal");
    fs::write(&journal, b"synthetic journal").unwrap();
    let output = preflight(&s.db, DEV, &bytes);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert_eq!(
        stderr(&output).trim(),
        "expected database without SQLite sidecars"
    );
    assert_eq!(fs::read(&journal).unwrap(), b"synthetic journal");
    assert_eq!(fs::read(&path).unwrap(), before);
    fs::remove_file(journal).unwrap();

    let db = Connection::open(&path).unwrap();
    db.pragma_update(None, "user_version", 11).unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let output = preflight(&s.db, DEV, &bytes);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert_eq!(stderr(&output).trim(), "unsupported web schema version");
    assert_eq!(fs::read(&path).unwrap(), before);

    let db = Connection::open(&path).unwrap();
    db.pragma_update(None, "user_version", 9).unwrap();
    let mode: String = db
        .query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))
        .unwrap();
    assert_eq!(mode, "wal");
    drop(db);
    let before = fs::read(&path).unwrap();
    let output = preflight(&s.db, DEV, &bytes);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert_eq!(
        stderr(&output).trim(),
        "expected offline rollback-journal database"
    );
    assert_eq!(fs::read(&path).unwrap(), before);
    assert!(!sidecar(&path, "-wal").exists());
    assert!(!sidecar(&path, "-shm").exists());
}

#[cfg(unix)]
#[test]
fn readonly_database_stays_byte_identical_without_sqlite_sidecars() {
    use std::os::unix::fs::PermissionsExt;

    let s = fresh("readonly", DEV);
    seed_dev(&s.db);
    let path = s.path();
    let before_events = events(&path);
    let before = fs::read(&path).unwrap();

    let mut perms = fs::metadata(&path).unwrap().permissions();
    perms.set_mode(0o444);
    fs::set_permissions(&path, perms).unwrap();

    let bytes = plan(&[row(
        SENTINEL_ISSUER,
        "s-alice",
        "alice",
        "inventory",
        "designer",
    )]);
    let o = preflight(&s.db, DEV, &bytes);
    assert!(o.status.success(), "stderr: {}", stderr(&o));
    assert!(stderr(&o).is_empty());

    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(events(&path), before_events);
    assert!(!sidecar(&path, "-wal").exists());
    assert!(!sidecar(&path, "-shm").exists());
    assert!(!sidecar(&path, "-journal").exists());

    let mut perms = fs::metadata(&path).unwrap().permissions();
    perms.set_mode(0o644);
    fs::set_permissions(&path, perms).unwrap();
}
