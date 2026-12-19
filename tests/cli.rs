//! Black-box checks of the local DEV sandbox CLI, as described in CONTRACT.md and README.md.
//! Synthetic data only, each test in its own temporary directory, JSON assertions use serde_json.

use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::atomic::{AtomicUsize, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

const INSTANCE: &str = "demo";
const URL: &str = "https://demo.test";
static NEXT: AtomicUsize = AtomicUsize::new(0);

struct Sandbox {
    dir: PathBuf,
}

impl Sandbox {
    fn new(label: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "formalys-cli-{label}-{}-{n}-{nanos}",
            std::process::id()
        ));
        fs::create_dir(&dir).unwrap();
        Self { dir }
    }

    fn db(&self) -> PathBuf {
        self.dir.join("state.db")
    }

    fn file(&self, name: &str, body: &str) -> PathBuf {
        let path = self.dir.join(name);
        fs::write(&path, body).unwrap();
        path
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn run(db: &Path, actor: &str, rest: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_formalys"))
        .arg(db)
        .arg(INSTANCE)
        .arg(URL)
        .arg(actor)
        .args(rest)
        .output()
        .expect("spawn formalys")
}

fn s(path: &Path) -> &str {
    path.to_str().expect("synthetic temp path is UTF-8")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn ok(out: &Output) -> String {
    assert!(
        out.status.success(),
        "expected success, stderr: {}",
        text(&out.stderr)
    );
    text(&out.stdout)
}

fn fail(out: &Output) -> String {
    assert!(
        !out.status.success(),
        "expected failure, stdout: {}",
        text(&out.stdout)
    );
    let err = text(&out.stderr);
    assert!(
        err.contains("DEV") && err.contains(INSTANCE) && err.contains("demo.test"),
        "error must show DEV, instance and domain: {err}"
    );
    err
}

fn package(version: u32, title: &str) -> String {
    format!(r#"{{"schema":1,"app":"inventory","version":{version},"title":"{title}"}}"#)
}

fn bootstrap(sb: &Sandbox) -> PathBuf {
    let db = sb.db();
    ok(&run(&db, "operator", &["init", "system"]));
    ok(&run(&db, "operator", &["create", "inventory", "alice"]));
    ok(&run(&db, "alice", &["grant", "inventory", "bob"]));
    db
}

fn preview(db: &Path, file: &Path) -> String {
    let stdout = ok(&run(db, "deployer", &["preview", "inventory", s(file)]));
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 1, "preview must print only the token");
    assert!(!lines[0].is_empty(), "preview token must not be empty");
    lines[0].to_owned()
}

fn apply(db: &Path, file: &Path, token: &str) -> Output {
    run(db, "deployer", &["apply", "inventory", s(file), token])
}

fn rollback(db: &Path, expected: &str) -> Output {
    run(db, "deployer", &["rollback", "inventory", expected])
}

fn audit(db: &Path) -> String {
    ok(&run(db, "auditor", &["audit", "inventory"]))
}

fn has_event(log: &str, expected: Value) -> bool {
    let events: Vec<Value> = log
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    events.iter().any(|event| {
        expected
            .as_object()
            .unwrap()
            .iter()
            .all(|(key, value)| event.get(key) == Some(value))
    })
}

#[test]
fn success_flow_keeps_rollback_revision_separate_from_version() {
    let sb = Sandbox::new("success");
    let db = bootstrap(&sb);
    assert!(
        ok(&run(&db, "bob", &["access", "inventory"])).contains("role=member revision=0 version=0")
    );

    let v1 = sb.file("v1.json", &package(1, "Synthetic Alpha"));
    let v2 = sb.file("v2.json", &package(2, "Synthetic Beta"));
    let t1 = preview(&db, &v1);
    assert!(ok(&apply(&db, &v1, &t1)).contains("applied revision 1"));
    let t2 = preview(&db, &v2);
    assert!(ok(&apply(&db, &v2, &t2)).contains("applied revision 2"));

    assert!(ok(&rollback(&db, "2")).contains("rolled back as revision 3"));
    // Revision moves forward to 3, but the package is version 1 again.
    assert!(
        ok(&run(&db, "bob", &["access", "inventory"])).contains("role=member revision=3 version=1")
    );

    // Versions still increase strictly after rollback: version 2 is refused.
    let v2_again = sb.file("v2-again.json", &package(2, "Synthetic Beta"));
    fail(&run(
        &db,
        "deployer",
        &["preview", "inventory", s(&v2_again)],
    ));

    let v3 = sb.file("v3.json", &package(3, "Synthetic Gamma"));
    let t3 = preview(&db, &v3);
    assert!(ok(&apply(&db, &v3, &t3)).contains("applied revision 4"));
    assert!(
        ok(&run(&db, "bob", &["access", "inventory"])).contains("role=member revision=4 version=3")
    );

    let log = audit(&db);
    assert!(has_event(
        &log,
        json!({"action":"rollback","ok":true,"before":2,"after":3})
    ));
    assert!(has_event(&log, json!({"action":"apply","ok":true})));
    assert!(has_event(&log, json!({"action":"grant","ok":true})));
}

#[test]
fn stale_preview_and_altered_body_are_refused() {
    let sb = Sandbox::new("stale");
    let db = bootstrap(&sb);

    // Altered body after preview: same version, different bytes.
    let a = sb.file("a.json", &package(1, "Synthetic Alpha"));
    let token_a = preview(&db, &a);
    fs::write(&a, package(1, "Synthetic Altered")).unwrap();
    let err = fail(&apply(&db, &a, &token_a));
    assert!(err.contains("preview again"), "unexpected error: {err}");
    assert!(ok(&run(&db, "bob", &["access", "inventory"])).contains("revision=0"));

    // Revision changed after preview: the token was issued at revision 0.
    let v2 = sb.file("v2.json", &package(2, "Synthetic Beta"));
    let token_v2 = preview(&db, &v2);
    let b = sb.file("b.json", &package(1, "Synthetic Bravo"));
    let token_b = preview(&db, &b);
    assert!(ok(&apply(&db, &b, &token_b)).contains("applied revision 1"));
    let err = fail(&apply(&db, &v2, &token_v2));
    assert!(err.contains("preview again"), "unexpected error: {err}");
    assert!(
        ok(&run(&db, "bob", &["access", "inventory"])).contains("role=member revision=1 version=1")
    );

    // A token that was never issued for this package is refused.
    let forged = "0".repeat(64);
    fail(&apply(&db, &v2, &forged));
    assert!(ok(&run(&db, "bob", &["access", "inventory"])).contains("revision=1"));
}

#[test]
fn bad_commands_identifiers_and_roles_are_refused_and_audited() {
    let sb = Sandbox::new("roles");
    let db = bootstrap(&sb);
    let v1 = sb.file("v1.json", &package(1, "Synthetic Alpha"));

    fail(&run(&db, "alice", &["frobnicate", "inventory"]));
    fail(&run(&db, "Alice", &["access", "inventory"]));
    fail(&run(&db, "alice", &["access", "Inventory"]));
    fail(&run(&db, "alice", &["access", "inventory", "extra"]));
    fail(&run(&db, "eve", &["access", "inventory"]));
    fail(&run(&db, "bob", &["grant", "inventory", "eve"]));
    fail(&run(&db, "alice", &["grant", "inventory", "alice"]));
    fail(&run(&db, "alice", &["grant", "inventory", "deployer"]));
    fail(&run(&db, "operator", &["grant", "inventory", "carol"]));
    fail(&run(&db, "bob", &["preview", "inventory", s(&v1)]));
    fail(&run(&db, "deployer", &["rollback", "inventory", "0"]));
    fail(&run(&db, "operator", &["init", "system"]));
    fail(&run(&db, "operator", &["create", "inventory2", "operator"]));

    // Refused grant is still in the audit, and the membership was not created.
    let log = audit(&db);
    assert!(has_event(
        &log,
        json!({"actor":"bob","action":"grant","ok":false})
    ));
    assert!(has_event(
        &log,
        json!({"actor":"alice","action":"unknown","ok":false})
    ));
    assert!(!log.contains("frobnicate"));
    fail(&run(&db, "eve", &["access", "inventory"]));
}

#[test]
fn missing_arguments_and_uninitialised_database_are_refused() {
    let sb = Sandbox::new("usage");
    let db = sb.db();

    let none = Command::new(env!("CARGO_BIN_EXE_formalys"))
        .output()
        .expect("spawn formalys");
    assert!(!none.status.success());

    let partial = Command::new(env!("CARGO_BIN_EXE_formalys"))
        .arg(&db)
        .arg(INSTANCE)
        .output()
        .expect("spawn formalys");
    assert!(!partial.status.success());

    // Without an init, no command may create the database file.
    fail(&run(&db, "alice", &["access", "inventory"]));
    assert!(
        !db.exists(),
        "a non-init command must not create the database"
    );
}

#[test]
fn oversize_and_invalid_packages_are_refused() {
    let sb = Sandbox::new("packages");
    let db = bootstrap(&sb);

    let padded = package(1, "Synthetic Alpha");
    let big = sb.file(
        "big.json",
        &format!("{padded}{}", " ".repeat(16385 - padded.len())),
    );
    fail(&run(&db, "deployer", &["preview", "inventory", s(&big)]));

    let long_title = "T".repeat(81);
    let cases = [
        r#"{"schema":1,"app":"inventory","version":1,"title":"A","owner":"x"}"#.to_owned(),
        r#"{"schema":2,"app":"inventory","version":1,"title":"A"}"#.to_owned(),
        r#"{"schema":1,"app":"other","version":1,"title":"A"}"#.to_owned(),
        r#"{"schema":1,"app":"inventory","version":0,"title":"A"}"#.to_owned(),
        r#"{"schema":1,"app":"inventory","version":2147483648,"title":"A"}"#.to_owned(),
        r#"{"schema":1,"app":"inventory","version":1,"title":"   "}"#.to_owned(),
        r#"{"schema":1,"app":"inventory","version":1,"title":"A\u0007B"}"#.to_owned(),
        package(1, &long_title),
        "not json".to_owned(),
    ];
    for (i, body) in cases.iter().enumerate() {
        let file = sb.file(&format!("bad-{i}.json"), body);
        fail(&run(&db, "deployer", &["preview", "inventory", s(&file)]));
    }

    // Nothing was deployed.
    assert!(ok(&run(&db, "bob", &["access", "inventory"])).contains("revision=0"));
}

#[test]
fn logs_and_errors_hide_paths_tokens_and_package_bodies() {
    let sb = Sandbox::new("secrets");
    let db = bootstrap(&sb);
    let marker = "SYNTH-MARKER-5e1f";
    let file = sb.file("secret-name.json", &package(1, marker));
    let path = s(&file).to_owned();
    let token = preview(&db, &file);

    let wrong = "1".repeat(64);
    let err = fail(&apply(&db, &file, &wrong));
    for needle in [path.as_str(), marker, wrong.as_str(), "secret-name"] {
        assert!(!err.contains(needle), "stderr leaked {needle}: {err}");
    }

    let out = apply(&db, &file, &token);
    let stdout = ok(&out);
    let stderr = text(&out.stderr);
    for needle in [path.as_str(), marker, token.as_str(), "secret-name"] {
        assert!(!stdout.contains(needle), "stdout leaked {needle}");
        assert!(!stderr.contains(needle), "stderr leaked {needle}");
    }

    let log = audit(&db);
    for needle in [
        path.as_str(),
        marker,
        token.as_str(),
        wrong.as_str(),
        "secret-name",
    ] {
        assert!(!log.contains(needle), "audit leaked {needle}");
    }
    for ok in [true, false] {
        assert!(has_event(&log, json!({"action":"apply","ok":ok})));
    }
}
