//! Black-box checks of the offline formalys-web commands (init, issue) as described in docs/web-contract.md.
//! Std only, synthetic data, each test in its own fresh temporary directory. Keys are never printed.

use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
    sync::atomic::{AtomicUsize, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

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
            "formalys-web-{label}-{}-{n}-{nanos}",
            std::process::id()
        ));
        fs::create_dir(&dir).unwrap();
        let db = dir.join("web.db").to_str().unwrap().to_owned();
        Self { dir, db }
    }

    fn path(&self) -> PathBuf {
        PathBuf::from(&self.db)
    }

    fn sub(&self, name: &str) -> String {
        self.dir.join(name).to_str().unwrap().to_owned()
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

fn legacy(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_formalys"))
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

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn fresh(label: &str, c: Ctx) -> Sandbox {
    let s = Sandbox::new(label);
    let o = init(&s.db, c);
    assert!(o.status.success(), "init failed: {}", stderr(&o));
    s
}

/// Success path: exactly one line of 64 lowercase hex on stdout. Returns the bytes, never prints them.
fn key(o: &Output) -> Vec<u8> {
    assert!(o.status.success(), "issue failed: {}", stderr(o));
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
    body.to_vec()
}

/// Failure path: non-zero exit, nothing on stdout (so no key leaks). Returns stderr.
fn refused(o: &Output) -> String {
    assert!(!o.status.success(), "expected the command to be refused");
    assert!(o.stdout.is_empty(), "refused command wrote to stdout");
    stderr(o)
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

#[test]
fn init_creates_one_sqlite_file_and_refuses_reuse() {
    let s = Sandbox::new("init");
    let o = init(&s.db, DEV);
    assert!(o.status.success(), "init failed: {}", stderr(&o));
    assert!(o.stdout.is_empty(), "init must print nothing");
    let bytes = fs::read(s.path()).unwrap();
    assert!(
        bytes.starts_with(b"SQLite format 3\0"),
        "database is not SQLite"
    );
    let msg = refused(&init(&s.db, DEV));
    assert!(msg.contains("fresh database path"), "wrong refusal: {msg}");
}

#[cfg(unix)]
#[test]
fn init_database_is_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let s = fresh("mode", DEV);
    let mode = fs::metadata(s.path()).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "database must be 0600");
}

#[test]
fn environment_must_be_exact_dev_uat_or_prod() {
    for env in ["dev", "Dev", "TEST", "DEV ", ""] {
        let s = Sandbox::new("env");
        let c = Ctx { env, ..DEV };
        refused(&init(&s.db, c));
        assert!(!s.path().exists(), "rejected env created a database");
    }
    for c in [DEV, UAT, PROD] {
        let s = Sandbox::new("env-ok");
        let o = init(&s.db, c);
        assert!(o.status.success(), "valid env refused: {}", stderr(&o));
    }
}

#[test]
fn instance_must_be_a_valid_identifier() {
    let long = "a".repeat(49);
    let max = "a".repeat(48);
    for instance in ["", "Demo", "2bad", "de mo", "demo/x", long.as_str()] {
        let s = Sandbox::new("instance");
        refused(&init(&s.db, Ctx { instance, ..DEV }));
        assert!(!s.path().exists(), "rejected instance created a database");
    }
    let s = Sandbox::new("instance-max");
    let o = init(
        &s.db,
        Ctx {
            instance: &max,
            ..DEV
        },
    );
    assert!(o.status.success(), "48-character instance refused");
}

#[test]
fn origin_must_be_exact_https_test_host_with_unprivileged_port() {
    let bad = [
        "http://demo.test:8443",
        "https://demo.test",
        "https://demo.test:443",
        "https://demo.test:80",
        "https://demo.test:1023",
        "https://demo.test:08443",
        "https://demo.test:0",
        "https://demo.test:65536",
        "https://demo.test:8443/",
        "https://demo.test:8443 ",
        "https://user@demo.test:8443",
        "https://demo.example:8443",
        "https://demo.test.example:8443",
        "https://127.0.0.1:8443",
        "demo.test:8443",
        "",
    ];
    for origin in bad {
        let s = Sandbox::new("origin");
        refused(&init(&s.db, Ctx { origin, ..DEV }));
        assert!(!s.path().exists(), "rejected origin created a database");
    }
}

#[test]
fn wrong_argument_count_is_a_usage_error() {
    let s = Sandbox::new("usage");
    refused(&web(&[]));
    refused(&web(&[
        "frobnicate",
        &s.db,
        "demo",
        "DEV",
        "https://demo.test:8443",
    ]));
    refused(&web(&["init", &s.db, "demo", "DEV"]));
    refused(&web(&[
        "init",
        &s.db,
        "demo",
        "DEV",
        "https://demo.test:8443",
        "extra",
    ]));
    assert!(!s.path().exists(), "usage error created a database");

    let db = fresh("usage-issue", DEV);
    refused(&web(&[
        "issue",
        &db.db,
        "demo",
        "DEV",
        "https://demo.test:8443",
        "alice",
        "designer",
    ]));
    refused(&web(&[
        "serve",
        &db.db,
        "demo",
        "DEV",
        "https://demo.test:8443",
    ]));
}

#[test]
fn issue_rejects_unknown_roles_and_identifiers() {
    let s = fresh("roles", DEV);
    for role in ["admin", "Designer", "owner", "designer ", ""] {
        let msg = refused(&issue(&s.db, DEV, "alice", role, "inventory"));
        assert!(msg.contains("invalid role"), "wrong refusal: {msg}");
    }
    let long = "a".repeat(49);
    let max = "a".repeat(48);
    for user in ["Alice", "", "bob smith", "alice/x", long.as_str()] {
        refused(&issue(&s.db, DEV, user, "viewer", "inventory"));
    }
    for app in ["system", "Inventory", "2app", "", "inv/x"] {
        refused(&issue(&s.db, DEV, "alice", "designer", app));
    }
    // The 48-character user name is the boundary and must be accepted.
    key(&issue(&s.db, DEV, &max, "designer", "inventory"));
}

#[test]
fn dev_designer_provisions_starter_form_but_other_roles_and_envs_do_not() {
    let s = fresh("provision", DEV);
    // Viewer for a not-yet-provisioned app has no form to show, so it is refused.
    let msg = refused(&issue(&s.db, DEV, "carol", "viewer", "orders"));
    assert!(msg.contains("unknown app"), "wrong refusal: {msg}");

    key(&issue(&s.db, DEV, "dan", "designer", "orders"));
    key(&issue(&s.db, DEV, "carol", "viewer", "orders"));

    let p = fresh("provision-prod", PROD);
    refused(&issue(&p.db, PROD, "dan", "designer", "orders"));
    key(&issue(&p.db, PROD, "dan", "designer", "inventory"));
}

#[test]
fn reissue_replaces_the_key_each_time() {
    let s = fresh("reissue", DEV);
    let first = key(&issue(&s.db, DEV, "alice", "designer", "inventory"));
    let second = key(&issue(&s.db, DEV, "alice", "designer", "inventory"));
    assert_ne!(first, second, "reissue returned the same key");
    let third = key(&issue(&s.db, DEV, "bob", "viewer", "inventory"));
    assert_ne!(first, third, "distinct users got the same key");
    assert_ne!(second, third, "distinct users got the same key");
}

#[test]
fn issue_refuses_when_identity_differs_from_the_database() {
    let s = fresh("identity", DEV);
    let other_instance = Ctx {
        instance: "other",
        ..DEV
    };
    let other_env = Ctx { env: "UAT", ..DEV };
    let other_origin = Ctx {
        origin: "https://demo.test:9443",
        ..DEV
    };
    let other_host = Ctx {
        origin: "https://other.test:8443",
        ..DEV
    };
    for c in [other_instance, other_env, other_origin, other_host] {
        let msg = refused(&issue(&s.db, c, "alice", "designer", "inventory"));
        assert!(msg.contains("identity mismatch"), "wrong refusal: {msg}");
    }
    // Matching identity still works after the refused attempts.
    key(&issue(&s.db, DEV, "alice", "designer", "inventory"));
}

#[test]
fn missing_or_non_file_database_paths_are_refused() {
    let s = Sandbox::new("paths");
    refused(&issue(&s.db, DEV, "alice", "designer", "inventory"));
    assert!(!s.path().exists(), "issue created a database");

    fs::create_dir(s.sub("dirdb")).unwrap();
    refused(&init(&s.sub("dirdb"), DEV));

    fs::write(s.sub("empty.db"), b"").unwrap();
    let msg = refused(&issue(
        &s.sub("empty.db"),
        DEV,
        "alice",
        "designer",
        "inventory",
    ));
    assert!(msg.contains("storage unavailable"), "wrong refusal: {msg}");
}

#[cfg(unix)]
#[test]
fn symlinked_database_is_refused() {
    let real = fresh("symlink", DEV);
    let link = real.sub("link.db");
    std::os::unix::fs::symlink(real.path(), &link).unwrap();
    let msg = refused(&issue(&link, DEV, "alice", "designer", "inventory"));
    assert!(
        msg.contains("expected regular database file"),
        "wrong refusal: {msg}"
    );
    refused(&init(&link, DEV));
}

#[test]
fn legacy_formalys_database_is_not_opened_and_web_db_is_not_read_by_cli() {
    let s = Sandbox::new("legacy");
    let legacy_db = s.sub("legacy.db");
    let o = legacy(&[
        &legacy_db,
        "demo",
        "https://demo.test",
        "operator",
        "init",
        "system",
    ]);
    assert!(
        o.status.success(),
        "legacy init failed: {}",
        String::from_utf8_lossy(&o.stderr)
    );

    let msg = refused(&issue(&legacy_db, DEV, "alice", "designer", "inventory"));
    assert!(msg.contains("storage unavailable"), "wrong refusal: {msg}");
    refused(&init(&legacy_db, DEV));

    let web_db = fresh("reverse", DEV);
    let o = legacy(&[
        &web_db.db,
        "demo",
        "https://demo.test",
        "auditor",
        "audit",
        "inventory",
    ]);
    assert!(!o.status.success(), "CLI opened a web database");
    assert!(o.stdout.is_empty(), "CLI printed data from a web database");
}

#[test]
fn serve_needs_an_existing_database_and_readable_tls_files() {
    let s = Sandbox::new("serve");
    let o = web(&[
        "serve",
        &s.db,
        "demo",
        "DEV",
        "https://demo.test:8443",
        &s.sub("c.pem"),
        &s.sub("k.pem"),
    ]);
    refused(&o);
    assert!(!s.path().exists(), "serve created a database");

    let db = fresh("serve-tls", DEV);
    let msg = refused(&web(&[
        "serve",
        &db.db,
        "demo",
        "DEV",
        "https://demo.test:8443",
        &db.sub("missing-cert.pem"),
        &db.sub("missing-key.pem"),
    ]));
    assert!(msg.contains("could not load TLS"), "wrong refusal: {msg}");
}

#[test]
fn no_plaintext_keys_in_the_database() {
    let s = fresh("secrets", DEV);
    let k1 = key(&issue(&s.db, DEV, "alice", "designer", "inventory"));
    let k2 = key(&issue(&s.db, DEV, "bob", "viewer", "inventory"));
    let k3 = key(&issue(&s.db, DEV, "alice", "viewer", "inventory"));
    let bytes = fs::read(s.path()).unwrap();
    assert!(bytes.starts_with(b"SQLite format 3\0"), "not SQLite");
    for (name, k) in [("first", &k1), ("second", &k2), ("reissued", &k3)] {
        assert!(
            !contains(&bytes, k),
            "plaintext {name} key stored in database"
        );
    }
}

#[test]
fn operator_publishes_previews_applies_and_grants_a_shared_core() {
    let s = fresh("core", DEV);
    key(&issue(&s.db, DEV, "alice", "designer", "inventory"));
    key(&issue(&s.db, DEV, "olga", "designer", "orders"));
    let file = s.sub("asset.json");
    fs::write(
        &file,
        r#"{"core":"asset","version":1,"title":"Asset","fields":[{"key":"serial","label":"Serial","kind":"text","required":false}]}"#,
    )
    .unwrap();
    let run = |c: Ctx, command: &str, rest: &[&str]| {
        let mut args = vec![command, s.db.as_str(), c.instance, c.env, c.origin];
        args.extend_from_slice(rest);
        web(&args)
    };
    let ok = |command: &str, rest: &[&str]| {
        let o = run(DEV, command, rest);
        assert!(o.status.success(), "{command} failed: {}", stderr(&o));
        String::from_utf8(o.stdout).unwrap()
    };

    assert_eq!(
        ok("core-publish", &[&file]),
        "{\"core\":\"asset\",\"ok\":true,\"version\":1}\n"
    );
    refused(&run(DEV, "core-publish", &[&file]));
    refused(&run(DEV, "core-publish", &[&s.sub("missing.json")]));
    let preview = ok("core-preview", &["inventory", "asset", "1"]);
    for part in [
        r#""from_version":0"#,
        r#""app_revision":1"#,
        "isv.asset.serial",
    ] {
        assert!(preview.contains(part), "{preview}");
    }
    // A preview changes nothing, and apply needs both preconditions.
    assert!(!ok("core-list", &[]).contains("inventory"));
    refused(&run(DEV, "core-apply", &["inventory", "asset", "1"]));
    let stale = ["inventory", "asset", "1", "0", "2"];
    let msg = refused(&run(DEV, "core-apply", &stale));
    assert!(msg.contains("preview again"), "wrong refusal: {msg}");
    let applied = ok("core-apply", &["inventory", "asset", "1", "0", "1"]);
    assert!(applied.contains(r#""revision":2"#), "{applied}");
    ok("core-apply", &["orders", "asset", "1", "0", "1"]);
    assert_eq!(
        ok("core-list", &[]),
        "{\"cores\":[{\"apps\":[\"inventory\",\"orders\"],\"core\":\"asset\",\"version\":1}]}\n"
    );

    ok("layer-grant", &["alice", "inventory", "LOC"]);
    ok("layer-revoke", &["alice", "inventory", "LOC"]);
    for bad in [
        ["alice", "orders", "LOC"],
        ["alice", "inventory", "DEV"],
        ["nobody", "inventory", "CUS"],
    ] {
        refused(&run(DEV, "layer-grant", &bad));
    }

    // Another environment's identity does not open this database.
    let msg = refused(&run(UAT, "layer-grant", &["alice", "inventory", "CUS"]));
    assert!(msg.contains("identity mismatch"), "wrong refusal: {msg}");
    let p = fresh("core-prod", PROD);
    let msg = refused(&web(&[
        "core-publish",
        &p.db,
        PROD.instance,
        PROD.env,
        PROD.origin,
        &file,
    ]));
    assert!(msg.contains("DEV only"), "wrong refusal: {msg}");
}
