#![allow(dead_code)]
use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use formalys::{auth::http, http::app, server};
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
use tower::ServiceExt;

pub const ORIGIN: &str = "https://forms.example.test";
pub const HOST: &str = "forms.example.test";
pub const OWNER: &str = "owner@example.test";
pub const PASSWORD: &str = "correct-horse-battery";

pub struct Dir(pub PathBuf);
impl Dir {
    pub fn new(label: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("formalys-auth-{label}-{nanos}"));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    pub fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub fn run_cmd(args: &[&str]) -> Result<String, String> {
    let owned: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
    server::command(&owned).map_err(|e| e.1)
}

/// Writes a password fixture with owner-only mode, as the server requires of
/// secret files (`read_secret_file` refuses any group or world bits).
#[cfg(unix)]
pub fn write_secret(path: &Path, value: &str) {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .unwrap();
    file.write_all(format!("{value}\n").as_bytes()).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(
        fs::metadata(path).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

#[cfg(not(unix))]
pub fn write_secret(path: &Path, value: &str) {
    fs::write(path, format!("{value}\n")).unwrap();
}

pub fn init_local_password(dir: &Path) {
    let pw = dir.with_extension("password");
    write_secret(&pw, PASSWORD);
    run_cmd(&[
        "init",
        "--state-dir",
        dir.to_str().unwrap(),
        "--instance",
        "test",
        "--env",
        "DEV",
        "--origin",
        ORIGIN,
        "--owner-email",
        OWNER,
        "--password-file",
        pw.to_str().unwrap(),
    ])
    .unwrap_or_else(|e| panic!("init failed: {e}"));
}

pub fn init_local_code(dir: &Path) -> String {
    run_cmd(&[
        "init",
        "--state-dir",
        dir.to_str().unwrap(),
        "--instance",
        "test",
        "--env",
        "DEV",
        "--origin",
        ORIGIN,
        "--owner-email",
        OWNER,
        "--setup-code",
    ])
    .unwrap_or_else(|e| panic!("init failed: {e}"))
}

pub fn init_access(dir: &Path, issuer: &str, aud: &str) {
    init_local_password(dir);
    install_loopback_client(dir);
    let _ = (issuer, aud);
}

pub fn init_oidc(dir: &Path, issuer: &str) {
    init_local_password(dir);
    install_loopback_client(dir);
    let _ = issuer;
}

pub fn app(dir: &Path) -> axum::Router {
    let state = server::load_app(dir).unwrap();
    app::build(state)
}

pub struct Reply {
    pub status: StatusCode,
    pub headers: axum::http::HeaderMap,
    pub body: Vec<u8>,
}
impl Reply {
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(json!({}))
    }
    pub fn cookie(&self) -> Option<String> {
        self.headers
            .get_all(header::SET_COOKIE)
            .iter()
            .find_map(|v| {
                let text = v.to_str().ok()?;
                let pair = text.split(';').next()?;
                let (name, value) = pair.split_once('=')?;
                (name == "__Host-formalys" && !value.is_empty()).then(|| value.to_string())
            })
    }
    pub fn cleared_session(&self) -> bool {
        self.headers.get_all(header::SET_COOKIE).iter().any(|v| {
            v.to_str().ok().is_some_and(|text| {
                text.starts_with("__Host-formalys=;") && text.contains("Max-Age=0")
            })
        })
    }
    pub fn oidc_cookie(&self) -> Option<String> {
        self.headers
            .get_all(header::SET_COOKIE)
            .iter()
            .find_map(|v| {
                let text = v.to_str().ok()?;
                let pair = text.split(';').next()?;
                let (name, value) = pair.split_once('=')?;
                (name == "__Host-formalys-oidc" && !value.is_empty()).then(|| value.to_string())
            })
    }
}

pub async fn send(
    app: &axum::Router,
    method: &str,
    path: &str,
    body: Option<Value>,
    cookie: Option<&str>,
    assertion: Option<&str>,
) -> Reply {
    send_from(app, method, path, body, cookie, assertion, None).await
}

pub async fn send_from(
    app: &axum::Router,
    method: &str,
    path: &str,
    body: Option<Value>,
    cookie: Option<&str>,
    assertion: Option<&str>,
    source: Option<&str>,
) -> Reply {
    let mut builder = Request::builder()
        .method(method)
        .uri(path)
        .header("host", HOST);
    if method != "GET" {
        builder = builder.header("origin", ORIGIN);
    }
    if let Some(cookie) = cookie {
        builder = builder.header("cookie", format!("__Host-formalys={cookie}"));
    }
    if let Some(assertion) = assertion {
        builder = builder.header("cf-access-jwt-assertion", assertion);
    }
    let mut request = if let Some(body) = body {
        builder = builder.header("content-type", "application/json");
        builder.body(Body::from(body.to_string())).unwrap()
    } else if method != "GET" {
        builder = builder.header("content-type", "application/json");
        builder.body(Body::from("{}")).unwrap()
    } else {
        builder.body(Body::empty()).unwrap()
    };
    // Tests share one process, and hashing is limited per source.
    let source = source.map_or_else(test_source, str::to_string);
    {
        let addr: std::net::SocketAddr = format!("{source}:40000").parse().unwrap();
        request
            .extensions_mut()
            .insert(axum::extract::ConnectInfo(addr));
    }
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let body = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap()
        .to_vec();
    Reply {
        status,
        headers,
        body,
    }
}

/// One address per test thread, so parallel tests are separate sources.
fn test_source() -> String {
    use std::sync::atomic::{AtomicU16, Ordering};
    static NEXT: AtomicU16 = AtomicU16::new(1);
    thread_local! {
        static SOURCE: u16 = NEXT.fetch_add(1, Ordering::SeqCst);
    }
    SOURCE.with(|n| format!("10.1.{}.{}", n / 256, n % 256))
}

pub async fn send_cookies(
    app: &axum::Router,
    method: &str,
    path: &str,
    cookie_header: &str,
) -> Reply {
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header("host", HOST)
        .header("cookie", cookie_header)
        .body(Body::empty())
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let body = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap()
        .to_vec();
    Reply {
        status,
        headers,
        body,
    }
}

pub struct Loopback {
    pub issuer: String,
    child: Child,
}
impl Loopback {
    pub fn start() -> Self {
        let script =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/common/loopback_issuer.py");
        let mut child = Command::new("python3")
            .arg(script)
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.as_mut().unwrap())
            .read_line(&mut line)
            .unwrap();
        let info: Value = serde_json::from_str(&line).unwrap();
        Self {
            issuer: info["issuer"].as_str().unwrap().to_string(),
            child,
        }
    }
    pub fn post(&self, path: &str, body: &Value) -> Value {
        ureq_json("POST", &format!("{}{path}", self.issuer), Some(body))
    }
    pub fn issue(&self, claims: Value) -> String {
        self.post("/test/issue", &claims)["token"]
            .as_str()
            .unwrap()
            .to_string()
    }
}
impl Drop for Loopback {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn ureq_json(method: &str, url: &str, body: Option<&Value>) -> Value {
    let rest = url.strip_prefix("http://").unwrap();
    let (hostport, path) = rest.split_once('/').unwrap();
    let (host, port) = hostport.split_once(':').unwrap();
    let port: u16 = port.parse().unwrap();
    let path = format!("/{path}");
    let payload = body.map(|v| v.to_string()).unwrap_or_default();
    let mut stream = TcpStream::connect((host, port)).unwrap();
    let req = if method == "POST" {
        format!(
            "POST {path} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
            payload.len()
        )
    } else {
        format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n")
    };
    stream.write_all(req.as_bytes()).unwrap();
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).unwrap();
    let text = String::from_utf8_lossy(&buf);
    let json = text.split("\r\n\r\n").nth(1).unwrap_or("{}");
    serde_json::from_str(json).unwrap_or(json!({}))
}

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

pub fn access_claims(issuer: &str, aud: &str, email: &str, sub: &str) -> Value {
    let now = now();
    json!({
        "iss": issuer,
        "aud": [aud],
        "email": email,
        "sub": sub,
        "iat": now,
        "exp": now + 300,
        "type": "app"
    })
}

pub fn install_loopback_client(dir: &Path) {
    http::install(dir, Arc::new(http::LoopbackClient::new()));
}

pub async fn login_owner(app: &axum::Router) -> String {
    let ok = send(
        app,
        "POST",
        "/api/login",
        Some(json!({"email": OWNER, "password": PASSWORD})),
        None,
        None,
    )
    .await;
    assert_eq!(
        ok.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&ok.body)
    );
    ok.cookie().expect("owner session")
}

pub async fn enable_access(app: &axum::Router, cookie: &str, issuer: &str, aud: &str) {
    let saved = send(
        app,
        "PUT",
        "/api/system/sign-in-policy",
        Some(json!({"access": {"issuer": issuer, "aud": aud, "enabled": false}})),
        Some(cookie),
        None,
    )
    .await;
    assert_eq!(
        saved.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&saved.body)
    );
    let tested = send(
        app,
        "POST",
        "/api/system/sign-in-policy/test",
        Some(json!({"provider": "access"})),
        Some(cookie),
        None,
    )
    .await;
    assert_eq!(
        tested.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&tested.body)
    );
    let enabled = send(
        app,
        "PUT",
        "/api/system/sign-in-policy",
        Some(json!({"access": {"enabled": true}})),
        Some(cookie),
        None,
    )
    .await;
    assert_eq!(
        enabled.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&enabled.body)
    );
}

pub async fn enable_oidc(app: &axum::Router, cookie: &str, issuer: &str) {
    let saved = send(
        app,
        "PUT",
        "/api/system/sign-in-policy",
        Some(json!({"oidc": {"issuer": issuer, "clientId": "formalys-parity-client", "clientSecret": "oidc-client-secret", "enabled": false}})),
        Some(cookie),
        None,
    )
    .await;
    assert_eq!(
        saved.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&saved.body)
    );
    let tested = send(
        app,
        "POST",
        "/api/system/sign-in-policy/test",
        Some(json!({"provider": "oidc"})),
        Some(cookie),
        None,
    )
    .await;
    assert_eq!(
        tested.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&tested.body)
    );
    let enabled = send(
        app,
        "PUT",
        "/api/system/sign-in-policy",
        Some(json!({"oidc": {"enabled": true}})),
        Some(cookie),
        None,
    )
    .await;
    assert_eq!(
        enabled.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&enabled.body)
    );
}

pub async fn link_provider(app: &axum::Router, cookie: &str, provider: &str) {
    let started = send(
        app,
        "POST",
        "/api/account/identities/link",
        Some(json!({"password": PASSWORD, "provider": provider})),
        Some(cookie),
        None,
    )
    .await;
    assert_eq!(
        started.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&started.body)
    );
}
