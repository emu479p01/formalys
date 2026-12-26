//! The Home and Compose runner starts the server from a sealed memfd, so the
//! server has no executable file of its own. Everything the server does by
//! starting itself again must still work: script workers and the AI launcher.
#[path = "common/auth.rs"]
mod auth;
#[path = "common/js.rs"]
mod js;

use auth::*;
use js::base_artifacts;
use serde_json::{Value, json};
use std::{
    fs::File,
    io::Write,
    net::TcpListener,
    os::fd::{AsRawFd, FromRawFd},
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

/// The built server in a sealed memfd, as `sealed_executable` in
/// deploy/home/formalys-runner.py makes it.
fn sealed_server() -> File {
    let fd = unsafe {
        libc::memfd_create(
            c"formalys-web".as_ptr(),
            libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING,
        )
    };
    assert!(fd >= 0, "memfd_create failed");
    let mut file = unsafe { File::from_raw_fd(fd) };
    file.write_all(&std::fs::read(js::WORKER_BINARY).unwrap())
        .unwrap();
    assert_eq!(unsafe { libc::fchmod(file.as_raw_fd(), 0o500) }, 0);
    let seals = libc::F_SEAL_WRITE | libc::F_SEAL_SHRINK | libc::F_SEAL_GROW | libc::F_SEAL_SEAL;
    assert_eq!(
        unsafe { libc::fcntl(file.as_raw_fd(), libc::F_ADD_SEALS, seals) },
        0
    );
    file
}

struct Server {
    child: Child,
    base: String,
    agent: ureq::Agent,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Server {
    fn start(state: &Path, files: &Path) -> Self {
        // A root-owned program, so that the CLI status check reaches its
        // self-test, which runs through the launcher, on any machine.
        Self::start_with(state, files, Path::new("/bin/true"))
    }

    fn start_with(state: &Path, files: &Path, claude: &Path) -> Self {
        let (cert, key) = (files.join("server.crt"), files.join("server.key"));
        let made = Command::new("openssl")
            .args([
                "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
            ])
            .args(["-subj", "/CN=forms.example.test", "-keyout"])
            .arg(&key)
            .arg("-out")
            .arg(&cert)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .expect("openssl");
        assert!(made.success(), "openssl could not make a certificate");
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let image = sealed_server();
        let child = Command::new(format!("/proc/self/fd/{}", image.as_raw_fd()))
            .args(["instance", "serve", "--state-dir"])
            .arg(state)
            .args(["--listen", &format!("127.0.0.1:{port}"), "--tls-cert"])
            .arg(&cert)
            .arg("--tls-key")
            .arg(&key)
            .env("FORMALYS_CLAUDE_BIN", claude)
            .env_remove("FORMALYS_ACTIVATION_FD")
            .env_remove("FORMALYS_UPDATE_SOCKET")
            .stdout(Stdio::null())
            .spawn()
            .expect("start the server from the memfd");
        // The certificate is made for this run only, so it is not verified.
        let tls = ureq::tls::TlsConfig::builder()
            .disable_verification(true)
            .build();
        let agent = ureq::Agent::config_builder()
            .tls_config(tls)
            .proxy(None)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(90)))
            .build()
            .new_agent();
        let server = Self {
            child,
            base: format!("https://127.0.0.1:{port}"),
            agent,
        };
        let started = Instant::now();
        while server
            .agent
            .get(format!("{}/api/context", server.base))
            .header("host", HOST)
            .call()
            .is_err()
        {
            assert!(
                started.elapsed() < Duration::from_secs(30),
                "server did not start"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        server
    }

    /// Returns the status, the body and the session cookie, if one was set.
    fn send(&self, path: &str, body: Option<Value>, cookie: &str) -> (u16, Vec<u8>, String) {
        let url = format!("{}{path}", self.base);
        let mut reply = match body {
            Some(body) => self
                .agent
                .post(url)
                .header("host", HOST)
                .header("origin", ORIGIN)
                .header("cookie", cookie)
                .send_json(body),
            None => self
                .agent
                .get(url)
                .header("host", HOST)
                .header("cookie", cookie)
                .call(),
        }
        .expect("request");
        let session = reply
            .headers()
            .get("set-cookie")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split(';').next())
            .unwrap_or_default()
            .to_string();
        let status = reply.status().as_u16();
        (status, reply.body_mut().read_to_vec().unwrap(), session)
    }

    fn expect(&self, status: u16, path: &str, body: Option<Value>, cookie: &str) -> Value {
        let (got, bytes, _) = self.send(path, body, cookie);
        assert_eq!(got, status, "{path}: {}", String::from_utf8_lossy(&bytes));
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    }
}

fn artifact(kind: &str, name: &str, rest: Value) -> Value {
    let mut all = json!({"kind":kind,"name":name,"app":"sales","model":"Base","layer":"DEV"});
    all.as_object_mut()
        .unwrap()
        .extend(rest.as_object().unwrap().clone());
    all
}

#[test]
fn a_server_started_from_a_memfd_can_start_itself_again() {
    let state = Dir::new("memfd-state");
    let files = Dir::new("memfd-files");
    init_local_password(state.path());
    let server = Server::start(state.path(), files.path());

    let exe = std::fs::read_link(format!("/proc/{}/exe", server.child.id())).unwrap();
    assert!(
        exe.to_string_lossy().starts_with("/memfd:formalys-web"),
        "{}",
        exe.display()
    );

    let (status, _, owner) = server.send(
        "/api/login",
        Some(json!({"email": OWNER, "password": PASSWORD})),
        "",
    );
    assert_eq!(status, 200, "owner login");
    let publish = |body: Value| {
        server.expect(201, "/api/designer/artifacts", Some(body), &owner);
    };
    base_artifacts().into_iter().for_each(publish);
    publish(artifact(
        "script",
        "SALES_Rules",
        json!({"code":"kernel.hooks.register('SALES_Customer', { initValue(record) { record.set('creditMax', 7); } });"}),
    ));
    for (name, mode) in [("SALES_Add", "transactional"), ("SALES_Later", "async")] {
        publish(artifact(
            "function",
            name,
            json!({"label":name,"executionMode":mode,
                "code":"const r = ctx.newRecord('SALES_Customer', { name: args.name }).insert(); return { id: r.id };"}),
        ));
    }
    publish(artifact(
        "report",
        "SALES_List",
        json!({"label":"Customers","dataSource":"SALES_Customer","bands":[
            {"kind":"detail","height":16,"elements":[
                {"id":"name","type":"field","x":0,"y":0,"width":200,"height":16,"field":"name"}]}]}),
    ));

    // Hook.
    server.expect(
        201,
        "/api/data/SALES_Customer",
        Some(json!({"name": "hooked"})),
        &owner,
    );
    let list = server.expect(200, "/api/data/SALES_Customer", None, &owner);
    assert_eq!(list["data"][0]["creditMax"].as_f64(), Some(7.0), "{list}");

    // Transaction and async functions.
    for name in ["SALES_Add", "SALES_Later"] {
        let made = server.expect(
            200,
            &format!("/api/action/{name}"),
            Some(json!({"name": name})),
            &owner,
        );
        assert!(made["id"].is_i64(), "{name}: {made}");
    }

    // Report export.
    let (status, pdf, _) = server.send("/api/report/SALES_List/pdf", None, &owner);
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&pdf));
    assert!(pdf.starts_with(b"%PDF-"));

    // The AI launcher: the self-test runs the server's own image as `ai-launch`.
    // It needs the walls the boundary tests need.
    let abi = unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            std::ptr::null::<u8>(),
            0usize,
            1u32,
        )
    };
    if abi < 6 {
        eprintln!("AI launcher not checked: this kernel has no Landlock ABI 6");
        return;
    }
    server.expect(
        201,
        "/api/ai/connections",
        Some(json!({"scope":"organization","provider":"claude_cli","name":"cli","model":"test"})),
        &owner,
    );
    let cli = server.expect(200, "/api/ai/cli-status", None, &owner);
    let self_test = cli["claude"]["checks"]
        .as_array()
        .and_then(|checks| checks.iter().find(|check| check["id"] == "self_test"))
        .unwrap_or_else(|| panic!("no self-test: {cli}"));
    assert_eq!(self_test["ok"], true, "{cli}");
}

/// Nothing has checked the command-line tool in a server that just started. The first request
/// that needs it, a new conversation, must check it rather than answer "not available".
#[test]
fn a_command_line_conversation_can_be_created_right_after_a_start() {
    let abi = unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            std::ptr::null::<u8>(),
            0usize,
            1u32,
        )
    };
    if abi < 6 {
        eprintln!("skipped: this kernel has no Landlock ABI 6");
        return;
    }
    let state = Dir::new("warm-state");
    let files = Dir::new("warm-files");
    init_local_password(state.path());
    // Stands in for the signed-in tool: readiness asks only for its version. It sits under the
    // target directory because the server refuses a program in a world-writable one.
    let bin = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("claude-{}", std::process::id()));
    std::fs::create_dir_all(&bin).unwrap();
    let claude = bin.join("claude");
    // A compiled program: the walls do not let a script start its interpreter.
    let source = bin.join("claude.rs");
    std::fs::write(
        &source,
        "fn main() { println!(\"2.1.300 (Claude Code)\"); }\n",
    )
    .unwrap();
    let compiled = Command::new("rustc")
        .arg(&source)
        .arg("-o")
        .arg(&claude)
        .status()
        .expect("rustc");
    assert!(compiled.success());
    for path in [&bin, &claude] {
        std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
    }
    let login = |server: &Server| {
        let (status, _, owner) = server.send(
            "/api/login",
            Some(json!({"email": OWNER, "password": PASSWORD})),
            "",
        );
        assert_eq!(status, 200, "owner login");
        owner
    };
    let connection = {
        let server = Server::start_with(state.path(), files.path(), &claude);
        let owner = login(&server);
        base_artifacts().into_iter().for_each(|body| {
            server.expect(201, "/api/designer/artifacts", Some(body), &owner);
        });
        let status = server.expect(200, "/api/ai/cli-status", None, &owner);
        if status["claude"]["ready"] != true {
            eprintln!("skipped: the command-line boundary is not available here: {status}");
            return;
        }
        server.expect(
            201,
            "/api/ai/connections",
            Some(
                json!({"scope":"organization","provider":"claude_cli","name":"cli",
                        "model":"test","acknowledgeWarning":true,"enabled":true}),
            ),
            &owner,
        )["id"]
            .clone()
    };
    let server = Server::start_with(state.path(), files.path(), &claude);
    let owner = login(&server);
    server.expect(
        201,
        "/api/ai/conversations",
        Some(json!({"app":"sales","connectionId":connection})),
        &owner,
    );
    let _ = std::fs::remove_dir_all(bin);
}
