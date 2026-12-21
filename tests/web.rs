//! Black-box checks of the formalys-web CLI and HTTP API.
//! Tests use synthetic data and separate temporary directories. Keys are never printed.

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
fn origin_must_be_https_dns_name_with_optional_valid_port() {
    let bad = [
        "http://demo.test:8443",
        "https://demo.test:443",
        "https://demo.test:08443",
        "https://demo.test:0",
        "https://demo.test:65536",
        "https://demo.test:8443/",
        "https://demo.test:8443 ",
        "https://user@demo.test:8443",
        "https://Demo.example:8443",
        "https://demo.example.:8443",
        "https://localhost:8443",
        "https://127.0.0.1:8443",
        "https://127.0.0.1",
        "https://-demo.test:8443",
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
fn origin_accepts_real_domains_with_or_without_port() {
    for origin in [
        "https://demo.test:8443",
        "https://demo.test",
        "https://demo.test:80",
        "https://forms.example.com",
        "https://forms.example.com:9443",
    ] {
        let s = Sandbox::new("origin-ok");
        let o = init(&s.db, Ctx { origin, ..DEV });
        assert!(o.status.success(), "{origin} refused: {}", stderr(&o));
        let ctx = Ctx { origin, ..DEV };
        key(&issue(&s.db, ctx, "alice", "designer", "inventory"));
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

// ---- 0.29 public origin, proxy mode and origin-move ----

use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    process::{Child, Stdio},
    time::Duration,
};

const REAL: Ctx<'static> = Ctx {
    env: "DEV",
    instance: "demo",
    origin: "https://forms.example.com",
};

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

struct Proxy(Child);

impl Drop for Proxy {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn serve_proxy(db: &str, c: Ctx, port: u16) -> Proxy {
    serve_proxy_with_socket(db, c, port, None)
}

fn serve_proxy_with_socket(db: &str, c: Ctx, port: u16, socket: Option<&std::path::Path>) -> Proxy {
    let listen = format!("127.0.0.1:{port}");
    let mut command = Command::new(env!("CARGO_BIN_EXE_formalys-web"));
    if let Some(socket) = socket {
        command.env("FORMALYS_UPDATE_SOCKET", socket);
    } else {
        command.env_remove("FORMALYS_UPDATE_SOCKET");
    }
    let child = command
        .args([
            "serve-proxy",
            db,
            c.instance,
            c.env,
            c.origin,
            "--listen",
            &listen,
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let proxy = Proxy(child);
    for _ in 0..100 {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return proxy;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("serve-proxy did not start");
}

/// One plain HTTP/1.1 request; returns (status, header block, body).
fn http(
    port: u16,
    method: &str,
    path: &str,
    host: &str,
    origin: Option<&str>,
    extra: &[(&str, &str)],
    body: &str,
) -> (u16, String, String) {
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n");
    if let Some(o) = origin {
        req += &format!("Origin: {o}\r\n");
    }
    for (k, v) in extra {
        req += &format!("{k}: {v}\r\n");
    }
    if method == "POST" {
        req += &format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            body.len()
        );
    }
    req += "\r\n";
    req += body;
    let mut stream = connect_http(port);
    stream.write_all(req.as_bytes()).unwrap();
    read_http(stream).expect("server closed without responding")
}

fn connect_http(port: u16) -> TcpStream {
    let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    stream
}

fn read_http(mut stream: TcpStream) -> Option<(u16, String, String)> {
    let mut raw = String::new();
    stream.read_to_string(&mut raw).unwrap();
    if raw.is_empty() {
        return None;
    }
    let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    Some((status, head.to_owned(), body.to_owned()))
}

fn login(port: u16, host: &str, origin: Option<&str>, key: &str) -> (u16, String, String) {
    http(
        port,
        "POST",
        "/api/login",
        host,
        origin,
        &[],
        &format!("{{\"key\":\"{key}\"}}"),
    )
}

#[test]
fn about_reports_version_schema_and_gate() {
    let out = Command::new(env!("CARGO_BIN_EXE_formalys-web"))
        .arg("--about")
        .output()
        .unwrap();
    assert!(out.status.success());
    let about: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(about["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(about["schema"], formalys::schema::VERSION);
    assert_eq!(about["gate"], 1);
}

#[test]
fn update_protocol_flag_is_exact_and_does_not_need_a_database() {
    let out = web(&["--update-protocol"]);
    assert!(out.status.success());
    assert_eq!(out.stdout, b"{\"v\":1}\n");
    assert!(out.stderr.is_empty());
}

#[test]
fn proxy_activation_gate_allows_context_then_activates() {
    let s = fresh("gate", REAL);
    let port = free_port();
    let listen = format!("127.0.0.1:{port}");
    let mut child = Command::new(env!("CARGO_BIN_EXE_formalys-web"))
        .args([
            "serve-proxy",
            &s.db,
            REAL.instance,
            REAL.env,
            REAL.origin,
            "--listen",
            &listen,
        ])
        .env("FORMALYS_ACTIVATION_FD", "0")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    for _ in 0..100 {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(
        http(
            port,
            "GET",
            "/api/context",
            "forms.example.com",
            None,
            &[],
            ""
        )
        .0,
        200
    );
    assert_eq!(
        http(
            port,
            "POST",
            "/api/login",
            "forms.example.com",
            Some(REAL.origin),
            &[],
            "{}"
        )
        .0,
        503
    );
    let status = http(
        port,
        "GET",
        "/api/updates",
        "forms.example.com",
        None,
        &[],
        "",
    );
    assert_eq!(status.0, 503);
    assert_eq!(status.2, r#"{"error":"starting"}"#);
    input.write_all(b"A").unwrap();
    // The server reads the byte asynchronously; allow it a moment to open.
    let mut status = 503;
    for _ in 0..50 {
        status = http(
            port,
            "POST",
            "/api/login",
            "forms.example.com",
            Some(REAL.origin),
            &[],
            "{}",
        )
        .0;
        if status != 503 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_ne!(status, 503);
    drop(input);
    let _ = child.kill();
    let _ = child.wait();
}

#[test]
fn activation_invalid_fd_exits_two_and_eof_exits_three() {
    let bad = Command::new(env!("CARGO_BIN_EXE_formalys-web"))
        .args([
            "serve-proxy",
            "/unused",
            "demo",
            "DEV",
            "https://forms.example.com",
        ])
        .env("FORMALYS_ACTIVATION_FD", "abc")
        .output()
        .unwrap();
    assert_eq!(bad.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&bad.stderr).contains("non-negative integer"));

    let s = fresh("gate-eof", REAL);
    let port = free_port();
    let listen = format!("127.0.0.1:{port}");
    let mut child = Command::new(env!("CARGO_BIN_EXE_formalys-web"))
        .args([
            "serve-proxy",
            &s.db,
            REAL.instance,
            REAL.env,
            REAL.origin,
            "--listen",
            &listen,
        ])
        .env("FORMALYS_ACTIVATION_FD", "0")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    drop(child.stdin.take());
    assert_eq!(child.wait().unwrap().code(), Some(3));
}

#[test]
fn proxy_mode_serves_a_real_domain_over_plain_http() {
    let s = fresh("proxy", REAL);
    let k = String::from_utf8(key(&issue(&s.db, REAL, "alice", "designer", "inventory"))).unwrap();
    let port = free_port();
    let _server = serve_proxy(&s.db, REAL, port);
    let host = "forms.example.com";
    let origin = "https://forms.example.com";

    let (status, _, body) = http(port, "GET", "/api/context", host, None, &[], "");
    assert_eq!(status, 200);
    assert!(body.contains(origin), "context lacks origin: {body}");

    let (status, head, _) = login(port, host, Some(origin), &k);
    assert_eq!(status, 200, "login refused: {head}");
    let lower = head.to_lowercase();
    assert!(lower.contains("set-cookie: __host-formalys="));
    assert!(lower.contains("secure"));
    assert!(lower.contains("httponly"));

    // Wrong Host, wrong Origin, port-laden variants and trusted-forwarded-header attempts are all refused.
    for bad_host in [
        "evil.example.com",
        "forms.example.com:443",
        "forms.example.com:8443",
        "127.0.0.1",
        "forms.example.com.",
        "FORMS.example.com",
    ] {
        let (status, _, _) = http(port, "GET", "/api/context", bad_host, None, &[], "");
        assert_eq!(status, 403, "host {bad_host} accepted");
        let (status, _, _) = login(port, bad_host, Some(origin), &k);
        assert_eq!(status, 403, "login with host {bad_host} accepted");
    }
    for bad_origin in [
        "https://evil.example.com",
        "http://forms.example.com",
        "https://forms.example.com:443",
        "https://forms.example.com/",
        "null",
    ] {
        let (status, _, _) = login(port, host, Some(bad_origin), &k);
        assert_eq!(status, 403, "origin {bad_origin} accepted");
    }
    let (status, _, _) = login(port, host, None, &k);
    assert_eq!(status, 403, "POST without Origin accepted");
    let (status, _, _) = http(
        port,
        "GET",
        "/api/context",
        "evil.example.com",
        None,
        &[
            ("X-Forwarded-Host", host),
            ("X-Forwarded-Proto", "https"),
            ("Forwarded", "host=forms.example.com;proto=https"),
        ],
        "",
    );
    assert_eq!(status, 403, "X-Forwarded-* was trusted");
    let (status, _, _) = http(
        port,
        "GET",
        "/api/context",
        host,
        Some("https://evil.example.com"),
        &[],
        "",
    );
    assert_eq!(status, 403, "foreign Origin on GET accepted");
}

#[test]
fn proxy_mode_listen_rules() {
    let s = fresh("proxy-listen", REAL);
    for listen in [
        "0.0.0.0:18555",
        "192.168.1.5:18555",
        "[::]:18555",
        "[2001:db8::1]:18555",
    ] {
        let msg = refused(&web(&[
            "serve-proxy",
            &s.db,
            REAL.instance,
            REAL.env,
            REAL.origin,
            "--listen",
            listen,
        ]));
        assert!(msg.contains("loopback only"), "{listen}: {msg}");
    }
    for listen in [
        "127.0.0.1:80",
        "127.0.0.1:1023",
        "127.0.0.1",
        "localhost:18555",
    ] {
        refused(&web(&[
            "serve-proxy",
            &s.db,
            REAL.instance,
            REAL.env,
            REAL.origin,
            "--listen",
            listen,
        ]));
    }
    // A portless origin has no default listen address.
    let msg = refused(&web(&[
        "serve-proxy",
        &s.db,
        REAL.instance,
        REAL.env,
        REAL.origin,
    ]));
    assert!(msg.contains("--listen"), "no hint: {msg}");
    refused(&web(&[
        "serve-proxy",
        &s.db,
        REAL.instance,
        REAL.env,
        REAL.origin,
        "--listen",
    ]));
    refused(&web(&[
        "serve-proxy",
        &s.db,
        REAL.instance,
        REAL.env,
        REAL.origin,
        "extra",
    ]));
}

#[test]
fn proxy_mode_defaults_to_the_origin_port_on_loopback() {
    let port = free_port();
    let origin = format!("https://forms.example.com:{port}");
    let c = Ctx {
        origin: &origin,
        ..REAL
    };
    let s = fresh("proxy-default", c);
    let _server = {
        let child = Command::new(env!("CARGO_BIN_EXE_formalys-web"))
            .args(["serve-proxy", &s.db, c.instance, c.env, c.origin])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        Proxy(child)
    };
    let host = format!("forms.example.com:{port}");
    for _ in 0..100 {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let (status, _, _) = http(port, "GET", "/api/context", &host, None, &[], "");
    assert_eq!(status, 200);
    let (status, _, _) = http(
        port,
        "GET",
        "/api/context",
        "forms.example.com",
        None,
        &[],
        "",
    );
    assert_eq!(status, 403, "port-less Host accepted for a port origin");
}

#[test]
fn tls_serve_listen_rules() {
    let s = fresh("tls-listen", REAL);
    // Portless origin needs --listen; the refusal comes before any TLS file is read.
    let msg = refused(&web(&[
        "serve",
        &s.db,
        REAL.instance,
        REAL.env,
        REAL.origin,
        &s.sub("c.pem"),
        &s.sub("k.pem"),
    ]));
    assert!(msg.contains("--listen"), "{msg}");
    let msg = refused(&web(&[
        "serve",
        &s.db,
        REAL.instance,
        REAL.env,
        REAL.origin,
        &s.sub("c.pem"),
        &s.sub("k.pem"),
        "--listen",
        "0.0.0.0:18556",
    ]));
    assert!(
        msg.contains("could not load TLS"),
        "non-loopback TLS: {msg}"
    );
}

fn origin_move(db: &str, c: Ctx, new: &str) -> Output {
    web(&["origin-move", db, c.instance, c.env, c.origin, new])
}

#[test]
fn origin_move_rebinds_and_signs_everyone_out() {
    let s = fresh("move", REAL);
    let k = String::from_utf8(key(&issue(&s.db, REAL, "alice", "designer", "inventory"))).unwrap();
    let port = free_port();
    {
        let _server = serve_proxy(&s.db, REAL, port);
        let (status, _, _) = login(
            port,
            "forms.example.com",
            Some("https://forms.example.com"),
            &k,
        );
        assert_eq!(status, 200);
        let (status, _, _) = login(
            port,
            "forms.example.com",
            Some("https://forms.example.com"),
            &k,
        );
        assert_eq!(status, 200);
    }
    let count = |db: &str| -> i64 {
        rusqlite::Connection::open(db)
            .unwrap()
            .query_row("SELECT count(*) FROM sessions", [], |r| r.get(0))
            .unwrap()
    };
    assert_eq!(count(&s.db), 2);

    // Same origin, malformed origin and wrong identity are refused and change nothing.
    refused(&origin_move(&s.db, REAL, REAL.origin));
    refused(&origin_move(&s.db, REAL, "https://Forms.example.com"));
    refused(&origin_move(&s.db, REAL, "http://forms2.example.com"));
    refused(&origin_move(
        &s.db,
        Ctx {
            origin: "https://other.example.com",
            ..REAL
        },
        "https://forms2.example.com",
    ));
    assert_eq!(count(&s.db), 2);

    let new = "https://forms2.example.org:9443";
    let o = origin_move(&s.db, REAL, new);
    assert!(o.status.success(), "move failed: {}", stderr(&o));
    let out = String::from_utf8(o.stdout).unwrap();
    assert_eq!(
        out.trim(),
        format!(
            r#"{{"origin_from":"https://forms.example.com","origin_to":"{new}","sessions_revoked":2}}"#
        )
    );
    assert_eq!(count(&s.db), 0);

    // The old origin no longer opens the database; the new one does and the key still works.
    refused(&issue(&s.db, REAL, "bob", "viewer", "inventory"));
    let moved = Ctx {
        origin: new,
        ..REAL
    };
    key(&issue(&s.db, moved, "bob", "viewer", "inventory"));
    let port = free_port();
    let _server = serve_proxy(&s.db, moved, port);
    let host = "forms2.example.org:9443";
    let (status, _, _) = login(port, host, Some(new), &k);
    assert_eq!(status, 200, "old key must still work after the move");
    let (status, _, _) = login(
        port,
        "forms.example.com",
        Some("https://forms.example.com"),
        &k,
    );
    assert_eq!(status, 403);
}

#[test]
fn proxy_mode_closes_a_connection_that_never_finishes_its_first_request() {
    let s = fresh("proxy-timeout", REAL);
    let port = free_port();
    let _server = serve_proxy(&s.db, REAL, port);
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(15)))
        .unwrap();
    stream
        .write_all(b"GET /api/context HTTP/1.1\r\nHost: forms.exam")
        .unwrap();
    let started = std::time::Instant::now();
    let mut buf = [0u8; 256];
    let closed = matches!(stream.read(&mut buf), Ok(0) | Err(_));
    assert!(closed || started.elapsed() < Duration::from_secs(15));
    assert!(
        started.elapsed() < Duration::from_secs(14),
        "half-sent request stayed open for {:?}",
        started.elapsed()
    );
}

#[test]
fn login_cap_only_throttles_failed_attempts() {
    let s = fresh("login-cap", REAL);
    let k = String::from_utf8(key(&issue(&s.db, REAL, "alice", "designer", "inventory"))).unwrap();
    let port = free_port();
    let _server = serve_proxy(&s.db, REAL, port);
    let host = "forms.example.com";
    let origin = "https://forms.example.com";
    let wrong = "0".repeat(64);
    for i in 0..20 {
        let (status, _, _) = login(port, host, Some(origin), &wrong);
        assert_eq!(status, 401, "failure {i}");
    }
    let (status, _, _) = login(port, host, Some(origin), &wrong);
    assert_eq!(status, 429, "wrong key over the cap");
    let (status, head, _) = login(port, host, Some(origin), &k);
    assert_eq!(status, 200, "correct key must still sign in: {head}");
    let (status, _, _) = login(port, host, Some(origin), &wrong);
    assert_eq!(status, 429, "still capped for wrong keys");
}

mod updates {
    use super::*;
    use serde_json::{Value, json};
    use std::{
        io::{BufRead, BufReader},
        net::Shutdown,
        os::unix::{
            fs::PermissionsExt,
            net::{UnixListener, UnixStream},
        },
        path::Path,
        sync::mpsc,
        thread,
        time::Instant,
    };

    const HOST: &str = "forms.example.com";
    const SCOPE: (&str, &str) = ("X-Formalys-Scope", "alice/inventory");
    const ID_HEADER: &str = "X-Formalys-Update-Id";

    struct Web {
        port: u16,
        cookie: String,
        _proxy: Proxy,
    }

    impl Web {
        fn start(s: &Sandbox, socket: Option<&Path>) -> Self {
            let issued = key(&issue(&s.db, REAL, "alice", "designer", "inventory"));
            let port = free_port();
            let proxy = serve_proxy_with_socket(&s.db, REAL, port, socket);
            let (status, headers, _) = login(
                port,
                HOST,
                Some(REAL.origin),
                std::str::from_utf8(&issued).unwrap(),
            );
            assert_eq!(status, 200);
            let cookie = headers
                .lines()
                .find_map(|line| line.strip_prefix("set-cookie: "))
                .unwrap()
                .split(';')
                .next()
                .unwrap()
                .to_owned();
            Self {
                port,
                cookie,
                _proxy: proxy,
            }
        }

        fn request(
            &self,
            method: &str,
            path: &str,
            origin: Option<&str>,
            extra: &[(&str, &str)],
            body: &str,
        ) -> (u16, Value) {
            let mut headers = vec![("Cookie", self.cookie.as_str())];
            headers.extend_from_slice(extra);
            response(http(self.port, method, path, HOST, origin, &headers, body))
        }

        fn post(&self, op: &str, id: &str, body: &str) -> (u16, Value) {
            self.request(
                "POST",
                op,
                Some(REAL.origin),
                &[SCOPE, (ID_HEADER, id)],
                body,
            )
        }

        fn upload_headers(&self, id: &str, media: &str, length: &str) -> String {
            format!(
                "POST /api/updates/upload HTTP/1.1\r\nHost: {HOST}\r\nOrigin: {}\r\n\
                 Cookie: {}\r\n{}: {}\r\n{ID_HEADER}: {id}\r\nContent-Type: {media}\r\n\
                 {length}Connection: close\r\n\r\n",
                REAL.origin, self.cookie, SCOPE.0, SCOPE.1,
            )
        }
    }

    fn response((status, headers, body): (u16, String, String)) -> (u16, Value) {
        assert!(
            headers
                .lines()
                .any(|line| line == "cache-control: no-store")
        );
        (status, serde_json::from_str(&body).unwrap())
    }

    fn error(status: u16, code: &str) -> (u16, Value) {
        (status, json!({"error": code}))
    }

    fn id(n: u64) -> String {
        let seconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        format!("{seconds}-{n:032x}")
    }

    fn supervisor(s: &Sandbox) -> (PathBuf, UnixListener) {
        let dir = s.dir.join("run");
        fs::create_dir(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        let path = dir.join("update.sock");
        let listener = UnixListener::bind(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        listener.set_nonblocking(true).unwrap();
        (path, listener)
    }

    fn receive(listener: &UnixListener) -> (Value, BufReader<UnixStream>) {
        let until = Instant::now() + Duration::from_secs(6);
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break BufReader::new(stream),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < until => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(e) => panic!("fake supervisor did not accept a request: {e}"),
            }
        };
        stream
            .get_ref()
            .set_read_timeout(Some(Duration::from_secs(6)))
            .unwrap();
        let mut request = String::new();
        stream.read_line(&mut request).unwrap();
        assert!(request.ends_with('\n'));
        (serde_json::from_str(&request).unwrap(), stream)
    }

    fn expected(id: &Value, op: &str, args: Value) -> Value {
        json!({"v": 1, "id": id, "op": op, "actor": {"user": "alice", "app": "inventory"}, "args": args})
    }

    fn success(stream: &mut BufReader<UnixStream>, id: &Value, result: &Value) {
        writeln!(
            stream.get_mut(),
            "{}",
            json!({"v": 1, "id": id, "ok": true, "result": result, "error": null})
        )
        .unwrap();
    }

    fn receipt(id: &str, op: &str) -> Value {
        json!({
            "id": id, "op": op, "state": "queued", "phase": "queued", "from": "0.32.0",
            "target": null, "txid": null, "at": "2026-12-20T10:00:00Z",
            "error": null, "active_version": null
        })
    }

    #[test]
    fn update_api_requires_session_scope_origin_and_strict_requests() {
        let s = fresh("update-guard", REAL);
        let web = Web::start(&s, None);
        let check = "/api/updates/check";
        let request_id = id(1);
        let post = |origin, headers: &[(&str, &str)], body: &str| {
            web.request("POST", check, origin, headers, body)
        };
        let authenticated = &[SCOPE, (ID_HEADER, request_id.as_str())];

        assert_eq!(
            response(http(web.port, "GET", "/api/updates", HOST, None, &[], "")),
            error(401, "unauthenticated")
        );
        assert_eq!(
            response(http(
                web.port,
                "POST",
                check,
                HOST,
                Some(REAL.origin),
                authenticated,
                "{}"
            )),
            error(401, "unauthenticated")
        );
        assert_eq!(
            post(Some(REAL.origin), &[(ID_HEADER, &request_id)], "{}"),
            error(400, "bad_request")
        );
        assert_eq!(
            post(
                Some(REAL.origin),
                &[(SCOPE.0, "bob/inventory"), (ID_HEADER, &request_id)],
                "{}"
            ),
            error(412, "scope_mismatch")
        );
        assert_eq!(
            post(
                Some(REAL.origin),
                &[SCOPE, SCOPE, (ID_HEADER, &request_id)],
                "{}"
            ),
            error(400, "bad_request")
        );
        assert_eq!(post(None, authenticated, "{}"), error(403, "forbidden"));
        assert_eq!(
            post(Some("https://other.example.com"), authenticated, "{}"),
            error(403, "forbidden")
        );
        assert_eq!(
            response(http(
                web.port,
                "GET",
                "/api/updates",
                "other.example.com",
                None,
                authenticated,
                ""
            )),
            error(403, "forbidden")
        );
        assert_eq!(
            post(Some(REAL.origin), &[SCOPE], "{}"),
            error(400, "bad_request")
        );
        assert_eq!(
            post(Some(REAL.origin), &[SCOPE, (ID_HEADER, "invalid")], "{}"),
            error(400, "bad_request")
        );
        assert_eq!(
            post(
                Some(REAL.origin),
                &[SCOPE, (ID_HEADER, &request_id), (ID_HEADER, &request_id)],
                "{}"
            ),
            error(400, "bad_request")
        );
        for body in [
            r#"{"actor":{"user":"bob","app":"inventory"}}"#,
            "[]",
            "null",
            "{",
        ] {
            assert_eq!(
                post(Some(REAL.origin), authenticated, body),
                error(400, "bad_request")
            );
        }
        assert_eq!(
            post(Some(REAL.origin), authenticated, &" ".repeat(32 * 1024 + 1)),
            error(413, "too_large")
        );
        for body in [
            r#"{"version":"0.32.1","version":"0.32.1","if_current":"0.32.0","confirm":true}"#,
            r#"{"version":"0.32.1","if_current":"0.32.0","confirm":false}"#,
            r#"{"version":"0.32","if_current":"0.32.0","confirm":true}"#,
        ] {
            assert_eq!(
                web.post("/api/updates/apply", &request_id, body),
                error(400, "bad_request")
            );
        }
        for path in [
            "/api/updates?",
            "/api/updates?unexpected=x",
            "/api/updates?id=wrong",
        ] {
            assert_eq!(
                web.request("GET", path, None, &[SCOPE], ""),
                error(400, "bad_request")
            );
        }
        let repeated = format!("/api/updates?id={request_id}&id={request_id}");
        assert_eq!(
            web.request("GET", &repeated, None, &[SCOPE], ""),
            error(400, "bad_request")
        );
        assert_eq!(
            web.request(
                "GET",
                "/api/updates",
                None,
                &[SCOPE, ("Content-Length", "1")],
                "x"
            ),
            error(400, "bad_request")
        );
        assert_eq!(
            web.request(
                "POST",
                "/api/updates/check?",
                Some(REAL.origin),
                authenticated,
                "{}"
            ),
            error(400, "bad_request")
        );
        assert_eq!(
            web.request("GET", check, None, &[SCOPE], ""),
            error(405, "bad_request")
        );
        let (status, headers, body) = http(web.port, "HEAD", "/api/updates", HOST, None, &[], "");
        assert_eq!(status, 405);
        assert!(headers.contains("allow: GET"));
        assert!(body.is_empty());
        assert_eq!(
            web.request("GET", "/api/updates", None, &[SCOPE], ""),
            error(503, "unavailable")
        );
        assert_eq!(
            post(Some(REAL.origin), authenticated, "{}"),
            error(503, "unavailable")
        );
        rusqlite::Connection::open(&s.db)
            .unwrap()
            .execute("UPDATE sessions SET expires=unixepoch()", [])
            .unwrap();
        assert_eq!(
            web.request("GET", "/api/updates", None, &[SCOPE], ""),
            error(401, "unauthenticated")
        );
    }

    #[test]
    fn update_api_forwards_status_and_control_job_args() {
        let s = fresh("update-forward", REAL);
        let (path, listener) = supervisor(&s);
        let web = Web::start(&s, Some(&path));
        let check_id = id(1);
        let selected = receipt(&check_id, "check");
        let status = json!({
            "runner": "0.32.0", "current": "0.32.0", "previous": null,
            "highest_healthy": "0.32.0", "latest": null,
            "staged": [{"version": "0.32.1", "source": "signed", "eligible": true}],
            "last_switch": null, "job": selected, "now": 1797760800u64
        });
        let status_reply = status.clone();
        let switch = json!({"version": "0.32.1", "if_current": "0.32.0", "confirm": true});
        let script = [
            ("check", check_id.clone(), json!({})),
            ("fetch", id(2), json!({"version": "0.32.1"})),
            ("apply", id(3), switch.clone()),
            ("rollback", id(4), switch),
        ];
        let requests = script.clone();
        let target = check_id.clone();
        let peer = thread::spawn(move || {
            for requested in [None, Some(target)] {
                let (got, mut stream) = receive(&listener);
                let req_id = got["id"].as_str().unwrap();
                let (seconds, random) = req_id.split_once('-').unwrap();
                assert!(seconds.parse::<u64>().is_ok());
                assert_eq!(random.len(), 32);
                assert!(
                    random
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                );
                assert_eq!(
                    got,
                    expected(&got["id"], "status", json!({"id": requested}))
                );
                success(&mut stream, &got["id"], &status_reply);
            }
            for (op, id, args) in requests {
                let (got, mut stream) = receive(&listener);
                assert_eq!(got, expected(&json!(id), op, args));
                success(&mut stream, &got["id"], &receipt(&id, op));
            }
        });
        for route in [
            "/api/updates".to_owned(),
            format!("/api/updates?id={check_id}"),
        ] {
            assert_eq!(
                web.request("GET", &route, None, &[SCOPE], ""),
                (200, status.clone())
            );
        }
        for (op, id, args) in script {
            assert_eq!(
                web.post(&format!("/api/updates/{op}"), &id, &args.to_string()),
                (202, receipt(&id, op))
            );
        }
        peer.join().unwrap();
    }

    #[test]
    fn update_api_maps_socket_failures_and_rejects_malformed_replies() {
        let s = fresh("update-errors", REAL);
        let (path, listener) = supervisor(&s);
        let web = Web::start(&s, Some(&path));
        let errors = [
            (409, "busy"),
            (403, "forbidden"),
            (404, "not_found"),
            (413, "too_large"),
            (415, "unsupported_media"),
            (400, "bad_request"),
            (400, "id_expired"),
            (409, "id_conflict"),
            (409, "stale_selection"),
            (408, "timeout"),
            (503, "unavailable"),
            (503, "unsupported_protocol"),
            (503, "storage"),
        ];
        let peer = thread::spawn(move || {
            for (_, code) in errors {
                let (request, mut stream) = receive(&listener);
                writeln!(stream.get_mut(), "{}", json!({
                    "v": 1, "id": request["id"], "ok": false, "result": null, "error": {"code": code}
                })).unwrap();
            }
            for malformed in [
                "{\"v\":1,\"id\":null,\"ok\":false,\"result\":null,\"error\":{\"code\":\"busy\",\"code\":\"forbidden\"}}\n".to_owned(),
                "{\"v\":1,\"ok\":false,\"id\":null,\"error\":{\"code\":\"busy\"}}\n".to_owned(),
                "{\"v\":1,\"ok\":false,\"id\":null,\"result\":null,\"error\":{\"code\":\"busy\"},\"extra\":true}\n".to_owned(),
                "{\"v\":1,\"ok\":false,\"id\":null,\"result\":null,\"error\":{\"code\":\"busy\"}}".to_owned(),
                format!("{}\n", " ".repeat(16 * 1024)),
            ] {
                let (_, mut stream) = receive(&listener);
                stream.get_mut().write_all(malformed.as_bytes()).unwrap();
            }
        });
        for (n, (status, code)) in errors.iter().enumerate() {
            assert_eq!(
                web.post("/api/updates/check", &id(n as u64), "{}"),
                error(*status, code)
            );
        }
        for n in 100..105 {
            assert_eq!(
                web.post("/api/updates/check", &id(n), "{}"),
                error(503, "unavailable")
            );
        }
        peer.join().unwrap();
    }

    #[test]
    fn update_api_refuses_unsafe_socket_permissions() {
        let s = fresh("update-perms", REAL);
        let (path, listener) = supervisor(&s);
        let web = Web::start(&s, Some(&path));
        let call = || web.request("GET", "/api/updates", None, &[SCOPE], "");

        fs::set_permissions(&path, fs::Permissions::from_mode(0o660)).unwrap();
        assert_eq!(call(), error(503, "unavailable"));
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        fs::set_permissions(path.parent().unwrap(), fs::Permissions::from_mode(0o750)).unwrap();
        assert_eq!(call(), error(503, "unavailable"));
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }

    #[test]
    fn update_socket_setup_refuses_overlong_encoded_path() {
        let output = Command::new(env!("CARGO_BIN_EXE_formalys-web"))
            .args([
                "serve-proxy",
                "/unused",
                REAL.instance,
                REAL.env,
                REAL.origin,
            ])
            .env("FORMALYS_UPDATE_SOCKET", format!("/{}", "é".repeat(54)))
            .output()
            .unwrap();
        assert!(refused(&output).contains("FORMALYS_UPDATE_SOCKET exceeds the 107-byte"));
    }

    #[test]
    fn update_api_upload_streams_after_admission_with_its_own_slot() {
        let s = fresh("update-stream", REAL);
        let (path, listener) = supervisor(&s);
        let web = Web::start(&s, Some(&path));
        let request_id = id(1);
        let payload: Vec<_> = (0..=255u8).cycle().take(72 * 1024).collect();
        let expected_bytes = payload.clone();
        let expected_id = request_id.clone();
        let (ready, wait_ready) = mpsc::channel();
        let peer = thread::spawn(move || {
            let (got, mut stream) = receive(&listener);
            assert_eq!(
                got,
                expected(
                    &json!(expected_id),
                    "upload",
                    json!({"size": expected_bytes.len()})
                )
            );
            assert!(
                stream.buffer().is_empty(),
                "body reached the socket before admission"
            );
            writeln!(
                stream.get_mut(),
                "{}",
                json!({"v": 1, "id": expected_id, "ok": true, "result": {"ready": true}, "error": null})
            )
            .unwrap();
            ready.send(()).unwrap();
            let mut bytes = Vec::new();
            stream.read_to_end(&mut bytes).unwrap();
            assert_eq!(bytes, expected_bytes);
            success(&mut stream, &got["id"], &receipt(&expected_id, "upload"));
        });
        let mut upload = connect_http(web.port);
        upload
            .write_all(
                web.upload_headers(
                    &request_id,
                    "application/octet-stream",
                    &format!("Content-Length: {}\r\n", payload.len()),
                )
                .as_bytes(),
            )
            .unwrap();
        wait_ready.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(
            web.request("GET", "/api/my-sessions", None, &[SCOPE], "").0,
            200
        );
        let mut second = connect_http(web.port);
        second
            .write_all(
                web.upload_headers(&id(2), "application/octet-stream", "Content-Length: 0\r\n")
                    .as_bytes(),
            )
            .unwrap();
        assert_eq!(response(read_http(second).unwrap()), error(409, "busy"));
        upload.write_all(&payload).unwrap();
        assert_eq!(
            response(read_http(upload).unwrap()),
            (202, receipt(&request_id, "upload"))
        );
        peer.join().unwrap();
    }

    #[test]
    fn update_api_rejects_missing_oversize_and_truncated_uploads() {
        let s = fresh("update-truncation", REAL);
        let (path, listener) = supervisor(&s);
        let web = Web::start(&s, Some(&path));
        for (media, length, refusal) in [
            ("application/octet-stream", "", error(400, "bad_request")),
            (
                "application/octet-stream",
                "Content-Length: 83886081\r\n",
                error(413, "too_large"),
            ),
            (
                "application/json",
                "Content-Length: 0\r\n",
                error(415, "unsupported_media"),
            ),
        ] {
            let mut request = connect_http(web.port);
            request
                .write_all(web.upload_headers(&id(1), media, length).as_bytes())
                .unwrap();
            assert_eq!(response(read_http(request).unwrap()), refusal);
        }

        let request_id = id(2);
        let expected_id = request_id.clone();
        let (ready, wait_ready) = mpsc::channel();
        let peer = thread::spawn(move || {
            let (got, mut stream) = receive(&listener);
            assert_eq!(
                got,
                expected(&json!(expected_id), "upload", json!({"size": 10}))
            );
            writeln!(
                stream.get_mut(),
                "{}",
                json!({"v": 1, "id": expected_id, "ok": true, "result": {"ready": true}, "error": null})
            )
            .unwrap();
            ready.send(()).unwrap();
            let mut bytes = Vec::new();
            stream.read_to_end(&mut bytes).unwrap();
            assert!(b"short".starts_with(&bytes));
            assert!(bytes.len() < 10);
        });
        let mut upload = connect_http(web.port);
        upload
            .write_all(
                web.upload_headers(
                    &request_id,
                    "application/octet-stream",
                    "Content-Length: 10\r\n",
                )
                .as_bytes(),
            )
            .unwrap();
        wait_ready.recv_timeout(Duration::from_secs(5)).unwrap();
        upload.write_all(b"short").unwrap();
        upload.shutdown(Shutdown::Write).unwrap();
        if let Some(reply) = read_http(upload) {
            assert_eq!(response(reply), error(400, "bad_request"));
        }
        peer.join().unwrap();
    }
}
