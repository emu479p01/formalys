mod catalog;
mod change;
mod csv_import;
mod db;
mod fields;
mod form;
mod history;
#[cfg(test)]
mod impact_summary_tests;
#[cfg(test)]
mod impact_tests;
#[cfg(test)]
mod layer_tests;
mod layers;
mod members;
mod operator;
use formalys::origin;
mod portable;
#[cfg(test)]
mod portable_tests;
mod provenance;
#[cfg(test)]
mod provenance_tests;
mod records;
mod sso_links;
mod sso_preflight;
mod transfer;
mod updates;
mod upgrade;
mod validation;
mod views;
use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Request, State},
    http::{HeaderMap, Method, StatusCode, header},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use db::{Action, Error, Result};
use layers::Layer;
use records::Request as Data;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    io::Read,
    net::SocketAddr,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Serialize)]
struct Context {
    instance: String,
    env: String,
    origin: String,
}
struct Runtime {
    context: Context,
    db: Mutex<rusqlite::Connection>,
    attempts: Mutex<Vec<Instant>>,
    slots: tokio::sync::Semaphore,
    active: Arc<AtomicBool>,
    update_client: Option<updates::Client>,
}
type Shared = Arc<Runtime>;
const COOKIE: &str = "__Host-formalys";
const MAX_BODY: usize = 32 * 1024;
pub const WEB_SCHEMA_VERSION: u32 = 10;
pub fn about_json() -> String {
    format!(
        r#"{{"version":"{}","schema":{},"gate":1}}"#,
        env!("CARGO_PKG_VERSION"),
        WEB_SCHEMA_VERSION
    )
}
const USAGE: &str = "formalys-web COMMAND DB INSTANCE DEV|UAT|PROD https://HOST[:PORT] [ARGS...]
  init
  issue USER designer|viewer|app-admin APP
  serve CERT KEY [--listen ADDR:PORT]
  serve-proxy [--listen ADDR:PORT]   (plain HTTP behind a proxy on this host; loopback only)
  origin-move NEW_ORIGIN             (run ONLY with the instance stopped: a running server is not detected; signs everyone out)
  core-publish FILE
  core-list
  core-preview APP CORE VERSION
  core-apply APP CORE VERSION FROM_VERSION APP_REVISION
  core-export CORE VERSION
  core-import FILE
  core-change-preview APP CORE VERSION
  core-change-apply TOKEN
  core-change-impact CORE VERSION
  layer-grant USER APP LOC|CUS
  layer-revoke USER APP LOC|CUS
  sso-preflight
  sso-link-apply   (plan on stdin)
  sso-link-list
  sso-link-revoke USER";
/// A small regular file holding one core version or a core package.
fn bounded_file(path: &Path, max: usize, bad: &'static str) -> Result<Vec<u8>> {
    let bad = || Error(400, bad);
    if !path.metadata().is_ok_and(|m| m.is_file()) {
        return Err(bad());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(max as u64 + 1).read_to_end(&mut bytes))
        .map_err(|_| bad())?;
    if bytes.len() > max {
        return Err(bad());
    }
    Ok(bytes)
}
fn number(text: &str) -> Result<i64> {
    text.parse::<i64>()
        .ok()
        .filter(|n| *n >= 0)
        .ok_or(Error(400, "expected a version or revision number"))
}
impl IntoResponse for Error {
    fn into_response(self) -> Response {
        (
            StatusCode::from_u16(self.0).unwrap(),
            Json(json!({"error":self.1})),
        )
            .into_response()
    }
}
impl Context {
    /// Validate env, instance and origin; returns the origin's port when it has one.
    fn check(&self) -> Result<Option<u16>> {
        let bad = || {
            Error(
                400,
                "expected DEV, UAT or PROD and https://HOST[:PORT] with a lowercase DNS name",
            )
        };
        if !matches!(self.env.as_str(), "DEV" | "UAT" | "PROD") {
            return Err(bad());
        }
        formalys::validate_identifier(&self.instance).map_err(|_| bad())?;
        origin::parse_origin(&self.origin)
            .map(|o| o.port)
            .ok_or_else(bad)
    }
}
/// `[--listen ADDR:PORT]` or nothing; the address defaults to loopback on the origin's port.
fn listen_addr(origin_port: Option<u16>, args: &[String], proxy: bool) -> Result<SocketAddr> {
    let addr = match args {
        [] => match origin_port {
            Some(p) if p >= 1024 => SocketAddr::from(([127, 0, 0, 1], p)),
            Some(_) => {
                return Err(Error(
                    400,
                    "origin port is below 1024: pass --listen ADDR:PORT",
                ));
            }
            None => return Err(Error(400, "origin has no port: pass --listen ADDR:PORT")),
        },
        [flag, value] if flag == "--listen" => origin::parse_listen(value).ok_or(Error(
            400,
            "expected --listen ADDR:PORT with an IP literal and a port of 1024 or more",
        ))?,
        _ => return Err(Error(400, USAGE)),
    };
    if proxy && !origin::is_loopback(&addr) {
        return Err(Error(400, "proxy mode listens on loopback only"));
    }
    Ok(addr)
}
pub async fn run(args: &[String]) -> Result<()> {
    let [cmd, path, instance, env, origin, extra @ ..] = args else {
        return Err(Error(400, USAGE));
    };
    let c = Context {
        instance: instance.clone(),
        env: env.clone(),
        origin: origin.clone(),
    };
    let port = c.check()?;
    let path = Path::new(path);
    match (cmd.as_str(), extra) {
        ("init", []) => {
            db::open(path, &c, true)?;
        }
        ("issue", [user, role, app]) => {
            let mut conn = db::open(path, &c, false)?;
            println!("{}", db::issue(&mut conn, &c, user, role, app)?);
        }
        ("core-publish", [file]) => {
            let bytes = bounded_file(
                Path::new(file),
                layers::MAX_CORE_BYTES,
                "expected a regular core file of at most 32 KiB",
            )?;
            let mut conn = db::open(path, &c, false)?;
            println!("{}", operator::publish(&mut conn, &c, &bytes)?);
        }
        ("core-list", []) => {
            let mut conn = db::open(path, &c, false)?;
            println!("{}", operator::list(&mut conn)?);
        }
        ("core-preview", [app, core, version]) => {
            let version = number(version)?;
            let mut conn = db::open(path, &c, false)?;
            println!("{}", operator::preview(&mut conn, app, core, version)?);
        }
        ("core-apply", [app, core, version, from, revision]) => {
            let (version, from, revision) = (number(version)?, number(from)?, number(revision)?);
            let mut conn = db::open(path, &c, false)?;
            let applied = operator::apply(&mut conn, &c, app, core, version, from, revision)?;
            println!("{applied}");
        }
        ("core-export", [core, version]) => {
            let version = number(version)?;
            let mut conn = db::open(path, &c, false)?;
            println!("{}", portable::export(&mut conn, &c, core, version)?);
        }
        ("core-import", [file]) => {
            let bytes = bounded_file(
                Path::new(file),
                portable::MAX_BYTES,
                "expected a regular core package of at most 4 MiB",
            )?;
            let mut conn = db::open(path, &c, false)?;
            println!("{}", portable::import(&mut conn, &c, &bytes)?);
        }
        ("core-change-preview", [app, core, version]) => {
            let version = number(version)?;
            let mut conn = db::open(path, &c, false)?;
            println!(
                "{}",
                operator::change_preview(&mut conn, &c, app, core, version)?
            );
        }
        ("core-change-apply", [token]) => {
            let mut conn = db::open(path, &c, false)?;
            println!("{}", operator::change_apply(&mut conn, &c, token)?);
        }
        ("core-change-impact", [core, version]) => {
            let version = number(version)?;
            let mut conn = db::open(path, &c, false)?;
            println!("{}", operator::change_impact(&mut conn, &c, core, version)?);
        }
        (command @ ("layer-grant" | "layer-revoke"), [user, app, layer]) => {
            let mut conn = db::open(path, &c, false)?;
            let allowed = command == "layer-grant";
            let done = operator::grant(&mut conn, &c, user, app, layer, allowed)?;
            println!("{done}");
        }
        ("sso-preflight", []) => {
            use std::io::{self, Write};

            let bytes = sso_preflight::read_bounded(io::stdin().lock())?;
            let mut conn = db::open_readonly(path, &c)?;
            let (ok, report) = sso_preflight::evaluate(&mut conn, &c, &bytes)?;
            let mut stdout = io::stdout().lock();
            writeln!(stdout, "{report}")
                .and_then(|()| stdout.flush())
                .map_err(|_| Error(500, "could not write preflight report"))?;
            if !ok {
                return Err(Error(422, "sso preflight failed"));
            }
        }
        ("sso-link-apply", []) => {
            use std::io::{self, Write};

            let bytes = sso_preflight::read_bounded(io::stdin().lock())?;
            let mappings = sso_preflight::parse_plan(&bytes)?;
            let mut conn = db::open(path, &c, false)?;
            let (ok, report) = sso_links::apply(&mut conn, &c, &mappings)?;
            let mut stdout = io::stdout().lock();
            writeln!(stdout, "{report}")
                .and_then(|()| stdout.flush())
                .map_err(|_| Error(500, "could not write link report"))?;
            if !ok {
                return Err(Error(422, "sso link apply failed"));
            }
        }
        ("sso-link-list", []) => {
            let conn = db::open(path, &c, false)?;
            println!("{}", sso_links::list(&conn)?);
        }
        ("sso-link-revoke", [user]) => {
            let mut conn = db::open(path, &c, false)?;
            println!("{}", sso_links::revoke(&mut conn, user)?);
        }
        ("origin-move", [new]) => {
            if origin::parse_origin(new).is_none() {
                return Err(Error(400, "expected a new https://HOST[:PORT] origin"));
            }
            let mut conn = db::open(path, &c, false)?;
            println!("{}", db::origin_move(&mut conn, &c, new)?);
        }
        ("serve", [cert, key, listen @ ..]) => {
            let active = activation_gate()?;
            let update_client = updates::Client::from_env()?;
            let addr = listen_addr(port, listen, false)?;
            let conn = db::open(path, &c, false)?;
            let config = axum_server::tls_rustls::RustlsConfig::from_pem_file(cert, key)
                .await
                .map_err(|_| Error(400, "could not load TLS certificate and key"))?;
            let runtime = runtime(c, conn, active, update_client);
            eprintln!("Formalys {env} | {instance} | {origin} | listen {addr} (tls)");
            axum_server::tls_rustls::bind_rustls(addr, config)
                .first_request_timeout(Duration::from_secs(10))
                .serve(routes(runtime).into_make_service())
                .await
                .map_err(|_| Error(500, "HTTPS server failed"))?;
        }
        ("serve-proxy", listen) => {
            let active = activation_gate()?;
            let update_client = updates::Client::from_env()?;
            let addr = listen_addr(port, listen, true)?;
            let conn = db::open(path, &c, false)?;
            let runtime = runtime(c, conn, active, update_client);
            let listener = std::net::TcpListener::bind(addr)
                .map_err(|_| Error(500, "could not listen on the address"))?;
            listener
                .set_nonblocking(true)
                .map_err(|_| Error(500, "could not listen on the address"))?;
            eprintln!("Formalys {env} | {instance} | {origin} | listen {addr} (proxy)");
            axum_server::from_tcp(listener)
                .map_err(|_| Error(500, "could not listen on the address"))?
                .first_request_timeout(Duration::from_secs(10))
                .serve(routes(runtime).into_make_service())
                .await
                .map_err(|_| Error(500, "HTTP server failed"))?;
        }
        _ => return Err(Error(400, USAGE)),
    }
    Ok(())
}
fn activation_gate() -> Result<Arc<AtomicBool>> {
    use std::{fs::File, os::fd::FromRawFd};
    let Some(value) = std::env::var_os("FORMALYS_ACTIVATION_FD") else {
        return Ok(Arc::new(std::sync::atomic::AtomicBool::new(true)));
    };
    let Some(fd) = value
        .to_str()
        .and_then(|v| v.parse::<i32>().ok())
        .filter(|v| *v >= 0)
    else {
        return Err(Error(
            400,
            "FORMALYS_ACTIVATION_FD must be a non-negative integer",
        ));
    };
    let active = Arc::new(AtomicBool::new(false));
    let signal = Arc::clone(&active);
    // The caller explicitly transfers ownership of the configured descriptor.
    let mut file = unsafe { File::from_raw_fd(fd) };
    std::thread::spawn(move || {
        let mut byte = [0u8; 1];
        if file.read_exact(&mut byte).is_ok() && byte[0] == b'A' {
            signal.store(true, Ordering::Release);
        } else {
            std::process::exit(3);
        }
    });
    Ok(active)
}
fn runtime(
    context: Context,
    conn: rusqlite::Connection,
    active: Arc<AtomicBool>,
    update_client: Option<updates::Client>,
) -> Shared {
    Arc::new(Runtime {
        context,
        db: Mutex::new(conn),
        attempts: Mutex::new(Vec::new()),
        slots: tokio::sync::Semaphore::new(16),
        active,
        update_client,
    })
}
fn routes(state: Shared) -> Router {
    Router::new()
        .route(
            "/",
            get(|| async { Html(include_str!("../../web/index.html")) }),
        )
        .route(
            "/app.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../../web/app.js"),
                )
            }),
        )
        .route(
            "/style.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("../../web/style.css"),
                )
            }),
        )
        .route(
            "/api/context",
            get(|State(s): State<Shared>| async move { Json(json!(s.context)) }),
        )
        .route(
            "/records.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("../../web/records.css"),
                )
            }),
        )
        .route(
            "/catalog.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("../../web/catalog.css"),
                )
            }),
        )
        .route("/api/catalog", get(api).post(api))
        .route("/api/export", get(api))
        .route("/api/import", post(api))
        .route("/api/import-csv", post(api))
        .route("/api/login", post(api))
        .route("/api/logout", post(api))
        .route("/api/form", get(api).post(api))
        .route("/api/audit", get(api))
        .route("/api/history", get(api))
        .route("/api/restore", post(api))
        .route("/api/core-review", post(api))
        .route("/api/field-provenance", get(api))
        .route("/api/layer-label-overrides", get(api))
        .route("/api/my-access", axum::routing::any(api))
        .route("/api/my-sessions", axum::routing::any(api))
        .route("/api/my-sessions/sign-out-others", axum::routing::any(api))
        .route("/api/records", get(api).post(api))
        .route("/api/views", get(api).post(api))
        .route("/api/members", get(api).post(api))
        .route("/api/members/manage", post(api))
        .route("/api/report", get(api))
        .route("/api/report.csv", get(api))
        .route("/api/report/summary", get(api))
        .merge(updates::routes())
        .fallback(|| async { Error(404, "not found") })
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .layer(middleware::from_fn_with_state(state.clone(), guard))
        .with_state(state)
}
fn single(h: &HeaderMap, name: header::HeaderName) -> Option<&str> {
    let mut values = h.get_all(name).iter();
    let first = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(first)
}
fn valid_scope(scope: &str) -> bool {
    scope.split_once('/').is_some_and(|(user, app)| {
        formalys::validate_identifier(user).is_ok() && formalys::validate_identifier(app).is_ok()
    })
}
fn method_not_allowed_get() -> Response {
    (
        StatusCode::METHOD_NOT_ALLOWED,
        [(header::ALLOW, "GET")],
        Json(json!({"error": "method not allowed"})),
    )
        .into_response()
}
fn method_not_allowed_post() -> Response {
    (
        StatusCode::METHOD_NOT_ALLOWED,
        [(header::ALLOW, "POST")],
        Json(json!({"error": "method not allowed"})),
    )
        .into_response()
}
async fn guard(State(s): State<Shared>, req: Request, next: Next) -> Response {
    let h = req.headers();
    let origin = &s.context.origin;
    let host = origin.strip_prefix("https://").unwrap();
    let authority = req.uri().authority().map(|a| a.as_str());
    let update = updates::operation(req.uri().path());
    let forbidden = |message| {
        Error(
            403,
            if update.is_some() {
                "forbidden"
            } else {
                message
            },
        )
    };
    let mut res = if (h.contains_key(header::HOST) && single(h, header::HOST) != Some(host))
        || authority.or_else(|| single(h, header::HOST)) != Some(host)
    {
        forbidden("unexpected host").into_response()
    } else if (req.method() == Method::POST || h.contains_key(header::ORIGIN))
        && single(h, header::ORIGIN) != Some(origin)
    {
        forbidden("unexpected origin").into_response()
    } else if !s.active.load(Ordering::Acquire)
        && !(req.method() == Method::GET && req.uri().path() == "/api/context")
    {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "starting"})),
        )
            .into_response()
    } else if matches!(req.uri().path(), "/api/my-access" | "/api/my-sessions")
        && req.method() != Method::GET
    {
        method_not_allowed_get()
    } else if req.uri().path() == "/api/my-sessions/sign-out-others" && req.method() != Method::POST
    {
        method_not_allowed_post()
    } else if update == Some(updates::Operation::Upload) && req.method() == Method::POST {
        next.run(req).await
    } else if update.is_none()
        && req.method() == Method::POST
        && single(h, header::CONTENT_TYPE).and_then(|v| v.split(';').next())
            != Some("application/json")
    {
        Error(415, "expected JSON").into_response()
    } else if let Ok(_permit) = s.slots.try_acquire() {
        match tokio::time::timeout(Duration::from_secs(10), next.run(req)).await {
            Ok(response) => response,
            Err(_) if update.is_some() => Error(408, "timeout").into_response(),
            Err(_) => Error(408, "request timeout").into_response(),
        }
    } else if update.is_some() {
        Error(409, "busy").into_response()
    } else {
        Error(503, "busy").into_response()
    };
    for (k, v) in [
        ("cache-control", "no-store"),
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "no-referrer"),
        (
            "content-security-policy",
            "default-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'; object-src 'none'",
        ),
    ] {
        res.headers_mut().insert(k, v.parse().unwrap());
    }
    res
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Login {
    key: String,
}
fn cookie(h: &HeaderMap) -> Result<&str> {
    let mut tokens = h
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|s| s.trim().split_once('='))
        .filter(|(name, _)| *name == COOKIE);
    let (_, t) = tokens.next().ok_or(Error(401, "sign in required"))?;
    if tokens.next().is_some() || t.len() != 64 {
        return Err(Error(401, "invalid session"));
    }
    Ok(t)
}
fn with_cookie(value: &str, ttl: u32) -> Response {
    let header =
        format!("{COOKIE}={value}; Path=/; Secure; HttpOnly; SameSite=Strict; Max-Age={ttl}");
    ([(header::SET_COOKIE, header)], Json(json!({"ok":true}))).into_response()
}
/// `/api/form` takes no query other than one exact layer name.
fn layer(query: Option<&str>) -> Result<Layer> {
    query
        .and_then(|q| q.strip_prefix("layer="))
        .and_then(Layer::parse)
        .ok_or(Error(422, "invalid query"))
}
async fn api(
    State(s): State<Shared>,
    method: Method,
    uri: axum::http::Uri,
    h: HeaderMap,
    body: std::result::Result<Bytes, axum::extract::rejection::BytesRejection>,
) -> Result<Response> {
    let bytes = body.map_err(|_| Error(413, "request too large"))?;
    if matches!(uri.path(), "/api/my-access" | "/api/my-sessions") && method != Method::GET {
        return Ok(method_not_allowed_get());
    }
    if uri.path() == "/api/my-sessions/sign-out-others" && method != Method::POST {
        return Ok(method_not_allowed_post());
    }
    tokio::task::spawn_blocking(move || {
        let mut conn = s.db.lock().map_err(|_| Error(500, "storage unavailable"))?;
        if uri.path() == "/api/login" {
            // Keys are random 256-bit values checked by one SHA-256 lookup, so a correct key is
            // always accepted. The cap limits log noise from failures; it does not slow guessing,
            // which 256-bit keys make pointless anyway.
            let mut attempts = s.attempts.lock().map_err(|_| Error(503, "busy"))?;
            attempts.retain(|t| t.elapsed() < Duration::from_secs(60));
            let capped = attempts.len() >= 20;
            let token = match serde_json::from_slice::<Login>(&bytes)
                .map_err(|_| Error(400, "invalid login"))
                .and_then(|login| db::login(&mut conn, &login.key))
            {
                Ok(token) => token,
                Err(_) if capped => return Err(Error(429, "try again in one minute")),
                Err(e) => {
                    attempts.push(Instant::now());
                    return Err(e);
                }
            };
            return Ok(with_cookie(&token, 1800));
        }
        let token = cookie(&h)?;
        let action = match uri.path() {
            "/api/logout" => Action::Logout,
            "/api/audit" => Action::Audit,
            "/api/history" => Action::History(
                axum::extract::Query::try_from_uri(&uri)
                    .map_err(|_| Error(422, "invalid query"))?
                    .0,
            ),
            "/api/restore" => Action::Restore(bytes.to_vec()),
            "/api/core-review" => Action::CoreReview(bytes.to_vec()),
            "/api/field-provenance" => Action::FieldProvenance(provenance::Query::parse(&uri)?),
            "/api/layer-label-overrides" => {
                Action::LayerLabelOverrides(provenance::LayerQuery::parse(&uri)?)
            }
            "/api/my-access" if uri.query().is_some() => {
                return Err(Error(422, "invalid query"));
            }
            "/api/my-access" => Action::MyAccess,
            "/api/my-sessions" if uri.query().is_some() => {
                return Err(Error(422, "invalid query"));
            }
            "/api/my-sessions" if !bytes.is_empty() => {
                return Err(Error(422, "unexpected body"));
            }
            "/api/my-sessions" => Action::MySessions,
            "/api/my-sessions/sign-out-others" if uri.query().is_some() => {
                return Err(Error(422, "invalid query"));
            }
            "/api/my-sessions/sign-out-others" => Action::SignOutOtherSessions(bytes.to_vec()),
            "/api/records" if method == Method::POST => Action::Data(Data::Change(bytes.to_vec())),
            "/api/records" => Action::Data(Data::List(
                axum::extract::Query::try_from_uri(&uri)
                    .map_err(|_| Error(422, "invalid query"))?
                    .0,
            )),
            "/api/views" if method == Method::POST => {
                Action::Data(Data::ChangeView(bytes.to_vec()))
            }
            "/api/views" if uri.query().is_some() => return Err(Error(422, "invalid query")),
            "/api/views" => Action::Data(Data::Views),
            "/api/members/manage" => Action::Data(Data::Manage(bytes.to_vec())),
            "/api/members" if method == Method::POST => Action::Data(Data::Grant(bytes.to_vec())),
            "/api/members" => Action::Data(Data::Members),
            "/api/report" => Action::Data(Data::Report(
                axum::extract::Query::try_from_uri(&uri)
                    .ok()
                    .map(|query| query.0),
            )),
            "/api/report.csv" => Action::Data(Data::ReportCsv(
                axum::extract::Query::try_from_uri(&uri)
                    .ok()
                    .map(|query| query.0),
            )),
            "/api/report/summary" => Action::Data(Data::ReportSummary(
                axum::extract::Query::try_from_uri(&uri)
                    .ok()
                    .map(|query| query.0),
            )),
            "/api/catalog" if method == Method::POST => {
                Action::Data(Data::SaveCatalog(bytes.to_vec()))
            }
            "/api/catalog" => Action::Data(Data::Catalog),
            "/api/export" => Action::Data(Data::Export),
            "/api/import" => Action::Data(Data::Import(bytes.to_vec())),
            "/api/import-csv" => Action::Data(Data::ImportCsv(bytes.to_vec())),
            "/api/form" if method == Method::POST && uri.query().is_some() => {
                Action::SaveLayer(layer(uri.query())?, bytes.to_vec())
            }
            "/api/form" if uri.query().is_some() => Action::ReadLayer(layer(uri.query())?),
            "/api/form" if method == Method::POST => {
                let field_ids = header::HeaderName::from_static("x-formalys-field-ids");
                if h.contains_key(&field_ids) {
                    if single(&h, field_ids) != Some("1") {
                        return Err(Error(400, "invalid field identity mode"));
                    }
                    Action::SaveWithFieldIds(bytes.to_vec())
                } else {
                    Action::Save(bytes.to_vec())
                }
            }
            _ => Action::Read,
        };
        let scope = if h.contains_key("x-formalys-scope") {
            Some(
                single(&h, header::HeaderName::from_static("x-formalys-scope"))
                    .filter(|value| valid_scope(value))
                    .ok_or(Error(400, "invalid scope"))?,
            )
        } else {
            None
        };
        if scope.is_none()
            && matches!(
                uri.path(),
                "/api/core-review"
                    | "/api/field-provenance"
                    | "/api/layer-label-overrides"
                    | "/api/my-access"
                    | "/api/my-sessions"
                    | "/api/my-sessions/sign-out-others"
            )
        {
            return Err(Error(400, "scope required"));
        }
        let revision_header = header::HeaderName::from_static("x-formalys-form-revision");
        let revision = if h.contains_key(&revision_header) {
            Some(
                single(&h, revision_header)
                    .and_then(|value| value.parse::<i64>().ok())
                    .filter(|revision| *revision > 0)
                    .ok_or(Error(400, "invalid form revision"))?,
            )
        } else {
            None
        };
        let reply = db::scoped(&mut conn, &s.context, token, action, scope, revision)?;
        if uri.path() == "/api/logout" {
            Ok(with_cookie("", 0))
        } else if uri.path() == "/api/report.csv" {
            let text = |key: &str| reply[key].as_str().unwrap_or_default().to_string();
            Ok((
                [
                    (header::CONTENT_TYPE, "text/csv; charset=utf-8".to_string()),
                    (
                        header::CONTENT_DISPOSITION,
                        format!("attachment; filename=\"{}\"", text("filename")),
                    ),
                ],
                text("csv"),
            )
                .into_response())
        } else {
            Ok(Json(reply).into_response())
        }
    })
    .await
    .map_err(|_| Error(500, "worker failed"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The handler maps the path and query string; storage rules are tested in `db`.
    #[tokio::test]
    async fn report_route_parses_only_the_search_key() {
        let c = Context {
            env: "DEV".into(),
            origin: "https://demo.test:8443".into(),
            instance: "demo".into(),
        };
        let path = std::env::temp_dir().join(format!("formalys-{}.db", db::random().unwrap()));
        let mut conn = db::open(&path, &c, true).unwrap();
        let key = db::issue(&mut conn, &c, "alice", "designer", "inventory").unwrap();
        let token = db::login(&mut conn, &key).unwrap();
        let state = Arc::new(Runtime {
            context: c,
            db: Mutex::new(conn),
            attempts: Mutex::new(Vec::new()),
            slots: tokio::sync::Semaphore::new(1),
            active: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            update_client: None,
        });
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, format!("{COOKIE}={token}").parse().unwrap());
        for (query, status) in [
            ("", 200),
            ("?q=", 200),
            ("?q=a%20b", 200),
            ("?page=1", 422),
            ("?q=a&app=other", 422),
            ("?q=a&q=b", 422),
            ("?q=%0A", 422),
        ] {
            let got = api(
                State(state.clone()),
                Method::GET,
                format!("/api/report{query}").parse().unwrap(),
                headers.clone(),
                Ok(Bytes::new()),
            )
            .await
            .map_or_else(|e| e.0, |r| r.status().as_u16());
            assert_eq!(got, status, "{query}");
        }
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn summary_route_parses_only_the_search_key() {
        let c = Context {
            env: "DEV".into(),
            origin: "https://demo.test:8443".into(),
            instance: "demo".into(),
        };
        let path = std::env::temp_dir().join(format!("formalys-{}.db", db::random().unwrap()));
        let mut conn = db::open(&path, &c, true).unwrap();
        let key = db::issue(&mut conn, &c, "alice", "designer", "inventory").unwrap();
        let token = db::login(&mut conn, &key).unwrap();
        let state = Arc::new(Runtime {
            context: c,
            db: Mutex::new(conn),
            attempts: Mutex::new(Vec::new()),
            slots: tokio::sync::Semaphore::new(1),
            active: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            update_client: None,
        });
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, format!("{COOKIE}={token}").parse().unwrap());
        for (query, status) in [
            ("", 200),
            ("?q=", 200),
            ("?q=a%20b", 200),
            ("?page=1", 422),
            ("?q=a&app=other", 422),
            ("?q=a&q=b", 422),
            ("?q=%0A", 422),
        ] {
            let got = api(
                State(state.clone()),
                Method::GET,
                format!("/api/report/summary{query}").parse().unwrap(),
                headers.clone(),
                Ok(Bytes::new()),
            )
            .await
            .map_or_else(|e| e.0, |r| r.status().as_u16());
            assert_eq!(got, status, "{query}");
        }
        let res = api(
            State(state.clone()),
            Method::GET,
            "/api/report/summary".parse().unwrap(),
            headers.clone(),
            Ok(Bytes::new()),
        )
        .await
        .unwrap();
        let body = axum::body::to_bytes(res.into_body(), 1 << 20)
            .await
            .unwrap();
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["total"], 0);
        assert_eq!(v["fields"], serde_json::json!([]));
        let no_session = api(
            State(state.clone()),
            Method::GET,
            "/api/report/summary".parse().unwrap(),
            HeaderMap::new(),
            Ok(Bytes::new()),
        )
        .await;
        assert_eq!(no_session.unwrap_err().0, 401);
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn csv_route_sets_download_headers_and_refuses_with_json() {
        let c = Context {
            env: "DEV".into(),
            origin: "https://demo.test:8443".into(),
            instance: "demo".into(),
        };
        let path = std::env::temp_dir().join(format!("formalys-{}.db", db::random().unwrap()));
        let mut conn = db::open(&path, &c, true).unwrap();
        let key = db::issue(&mut conn, &c, "alice", "designer", "inventory").unwrap();
        let token = db::login(&mut conn, &key).unwrap();
        let state = Arc::new(Runtime {
            context: c,
            db: Mutex::new(conn),
            attempts: Mutex::new(Vec::new()),
            slots: tokio::sync::Semaphore::new(1),
            active: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            update_client: None,
        });
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, format!("{COOKIE}={token}").parse().unwrap());
        let get = |query: &'static str| {
            api(
                State(state.clone()),
                Method::GET,
                format!("/api/report.csv{query}").parse().unwrap(),
                headers.clone(),
                Ok(Bytes::new()),
            )
        };
        for query in ["", "?q=", "?q=a%20b"] {
            let res = get(query).await.unwrap();
            assert_eq!(res.status(), 200);
            assert_eq!(
                res.headers()[header::CONTENT_TYPE],
                "text/csv; charset=utf-8"
            );
            assert_eq!(
                res.headers()[header::CONTENT_DISPOSITION],
                "attachment; filename=\"inventory-records-r1.csv\""
            );
            let body = axum::body::to_bytes(res.into_body(), 1 << 20)
                .await
                .unwrap();
            assert_eq!(&body[..], "\u{feff}\"ID\",\"Item\"\r\n".as_bytes());
        }
        for query in ["?page=1", "?q=a&app=other", "?q=a&q=b", "?q=%0A"] {
            assert_eq!(get(query).await.unwrap_err().0, 422, "{query}");
        }
        let no_session = api(
            State(state.clone()),
            Method::GET,
            "/api/report.csv".parse().unwrap(),
            HeaderMap::new(),
            Ok(Bytes::new()),
        )
        .await;
        assert_eq!(no_session.unwrap_err().0, 401);
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn views_route_takes_no_query_and_posts_json_bytes() {
        let c = Context {
            env: "DEV".into(),
            origin: "https://demo.test:8443".into(),
            instance: "demo".into(),
        };
        let path = std::env::temp_dir().join(format!("formalys-{}.db", db::random().unwrap()));
        let mut conn = db::open(&path, &c, true).unwrap();
        let key = db::issue(&mut conn, &c, "alice", "designer", "inventory").unwrap();
        let token = db::login(&mut conn, &key).unwrap();
        let state = Arc::new(Runtime {
            context: c,
            db: Mutex::new(conn),
            attempts: Mutex::new(Vec::new()),
            slots: tokio::sync::Semaphore::new(1),
            active: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            update_client: None,
        });
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, format!("{COOKIE}={token}").parse().unwrap());
        let call = |method: Method, query: &'static str, body: &'static str| {
            api(
                State(state.clone()),
                method,
                format!("/api/views{query}").parse().unwrap(),
                headers.clone(),
                Ok(Bytes::from(body)),
            )
        };
        for query in ["?q=a", "?", "?page=1"] {
            assert_eq!(
                call(Method::GET, query, "").await.unwrap_err().0,
                422,
                "{query}"
            );
        }
        assert_eq!(call(Method::GET, "", "").await.unwrap().status(), 200);
        let body =
            r#"{"op":"create","name":"A","q":"","sort":{"by":"id","dir":"desc"},"filter":null}"#;
        assert_eq!(call(Method::POST, "", body).await.unwrap().status(), 200);
        assert_eq!(call(Method::POST, "", body).await.unwrap_err().0, 409);
        assert_eq!(call(Method::POST, "", "{").await.unwrap_err().0, 422);
        let no_session_get = api(
            State(state.clone()),
            Method::GET,
            "/api/views".parse().unwrap(),
            HeaderMap::new(),
            Ok(Bytes::new()),
        )
        .await;
        assert_eq!(no_session_get.unwrap_err().0, 401);
        let no_session_post = api(
            State(state.clone()),
            Method::POST,
            "/api/views".parse().unwrap(),
            HeaderMap::new(),
            Ok(Bytes::from(body)),
        )
        .await;
        assert_eq!(no_session_post.unwrap_err().0, 401);
        let mut mismatch = headers.clone();
        mismatch.insert("x-formalys-scope", "bob/orders".parse().unwrap());
        assert_eq!(
            api(
                State(state.clone()),
                Method::GET,
                "/api/views".parse().unwrap(),
                mismatch.clone(),
                Ok(Bytes::new()),
            )
            .await
            .unwrap_err()
            .0,
            412
        );
        assert_eq!(
            api(
                State(state.clone()),
                Method::POST,
                "/api/views".parse().unwrap(),
                mismatch,
                Ok(Bytes::from(body)),
            )
            .await
            .unwrap_err()
            .0,
            412
        );
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn csv_import_route_requires_session_and_matching_scope() {
        let c = Context {
            env: "DEV".into(),
            origin: "https://demo.test:8443".into(),
            instance: "demo".into(),
        };
        let path = std::env::temp_dir().join(format!("formalys-{}.db", db::random().unwrap()));
        let mut conn = db::open(&path, &c, true).unwrap();
        let key = db::issue(&mut conn, &c, "alice", "designer", "inventory").unwrap();
        let token = db::login(&mut conn, &key).unwrap();
        let state = Arc::new(Runtime {
            context: c,
            db: Mutex::new(conn),
            attempts: Mutex::new(Vec::new()),
            slots: tokio::sync::Semaphore::new(1),
            active: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            update_client: None,
        });
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, format!("{COOKIE}={token}").parse().unwrap());
        let body = r#"{"csv":"Item\nwidget\n"}"#;
        let preview = api(
            State(state.clone()),
            Method::POST,
            "/api/import-csv".parse().unwrap(),
            headers.clone(),
            Ok(Bytes::from(body)),
        )
        .await
        .unwrap();
        assert_eq!(preview.status(), 200);
        let bytes = axum::body::to_bytes(preview.into_body(), 1 << 20)
            .await
            .unwrap();
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(v["count"], 1);
        assert_eq!(v["ignored_id_column"], false);
        assert!(v["token"].as_str().is_some_and(|t| t.len() == 64));
        let apply = format!(
            r#"{{"csv":"Item\nwidget\n","token":"{}"}}"#,
            v["token"].as_str().unwrap()
        );
        assert_eq!(
            api(
                State(state.clone()),
                Method::POST,
                "/api/import-csv".parse().unwrap(),
                headers.clone(),
                Ok(Bytes::from(apply)),
            )
            .await
            .unwrap()
            .status(),
            200
        );
        assert_eq!(
            api(
                State(state.clone()),
                Method::POST,
                "/api/import-csv".parse().unwrap(),
                HeaderMap::new(),
                Ok(Bytes::from(body)),
            )
            .await
            .unwrap_err()
            .0,
            401
        );
        let mut mismatch = headers.clone();
        mismatch.insert("x-formalys-scope", "bob/orders".parse().unwrap());
        assert_eq!(
            api(
                State(state.clone()),
                Method::POST,
                "/api/import-csv".parse().unwrap(),
                mismatch,
                Ok(Bytes::from(body)),
            )
            .await
            .unwrap_err()
            .0,
            412
        );
        assert_eq!(
            api(
                State(state.clone()),
                Method::POST,
                "/api/import-csv".parse().unwrap(),
                headers,
                Ok(Bytes::from("{")),
            )
            .await
            .unwrap_err()
            .0,
            422
        );
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn members_manage_route_keeps_list_and_grant_and_requires_session_scope() {
        let c = Context {
            env: "DEV".into(),
            origin: "https://demo.test:8443".into(),
            instance: "demo".into(),
        };
        let path = std::env::temp_dir().join(format!("formalys-{}.db", db::random().unwrap()));
        let mut conn = db::open(&path, &c, true).unwrap();
        db::issue(&mut conn, &c, "alice", "designer", "inventory").unwrap();
        let admin_key = db::issue(&mut conn, &c, "boss", "app-admin", "inventory").unwrap();
        let token = db::login(&mut conn, &admin_key).unwrap();
        let viewer_key = db::issue(&mut conn, &c, "bob", "viewer", "inventory").unwrap();
        db::login(&mut conn, &viewer_key).unwrap();
        let state = Arc::new(Runtime {
            context: c,
            db: Mutex::new(conn),
            attempts: Mutex::new(Vec::new()),
            slots: tokio::sync::Semaphore::new(1),
            active: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            update_client: None,
        });
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, format!("{COOKIE}={token}").parse().unwrap());
        let listed = api(
            State(state.clone()),
            Method::GET,
            "/api/members".parse().unwrap(),
            headers.clone(),
            Ok(Bytes::new()),
        )
        .await
        .unwrap();
        assert_eq!(listed.status(), 200);
        let body = axum::body::to_bytes(listed.into_body(), 1 << 20)
            .await
            .unwrap();
        let members: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(members["manageable"], true);
        assert_eq!(
            api(
                State(state.clone()),
                Method::POST,
                "/api/members".parse().unwrap(),
                headers.clone(),
                Ok(Bytes::from(r#"{"user":"bob","editor":true}"#)),
            )
            .await
            .unwrap()
            .status(),
            200
        );
        let created = api(
            State(state.clone()),
            Method::POST,
            "/api/members/manage".parse().unwrap(),
            headers.clone(),
            Ok(Bytes::from(
                r#"{"op":"create","user":"jane","editor":false}"#,
            )),
        )
        .await
        .unwrap();
        assert_eq!(created.status(), 200);
        let body = axum::body::to_bytes(created.into_body(), 1 << 20)
            .await
            .unwrap();
        let issued: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(issued["ok"], true);
        assert_eq!(issued["user"], "jane");
        let jane_key = issued["key"].as_str().unwrap().to_string();
        assert_eq!(jane_key.len(), 64);
        {
            let mut conn = state.db.lock().unwrap();
            db::login(&mut conn, &jane_key).unwrap();
        }
        assert_eq!(
            api(
                State(state.clone()),
                Method::POST,
                "/api/members/manage".parse().unwrap(),
                headers.clone(),
                Ok(Bytes::from("{")),
            )
            .await
            .unwrap_err()
            .0,
            422
        );
        assert_eq!(
            api(
                State(state.clone()),
                Method::POST,
                "/api/members/manage".parse().unwrap(),
                HeaderMap::new(),
                Ok(Bytes::from(
                    r#"{"op":"create","user":"erin","editor":false}"#,
                )),
            )
            .await
            .unwrap_err()
            .0,
            401
        );
        let mut mismatch = headers.clone();
        mismatch.insert("x-formalys-scope", "bob/orders".parse().unwrap());
        assert_eq!(
            api(
                State(state.clone()),
                Method::POST,
                "/api/members/manage".parse().unwrap(),
                mismatch,
                Ok(Bytes::from(r#"{"op":"rotate","user":"jane"}"#,)),
            )
            .await
            .unwrap_err()
            .0,
            412
        );
        let rotated = api(
            State(state.clone()),
            Method::POST,
            "/api/members/manage".parse().unwrap(),
            headers.clone(),
            Ok(Bytes::from(r#"{"op":"rotate","user":"jane"}"#)),
        )
        .await
        .unwrap();
        let body = axum::body::to_bytes(rotated.into_body(), 1 << 20)
            .await
            .unwrap();
        let issued: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let new_key = issued["key"].as_str().unwrap().to_string();
        {
            let mut conn = state.db.lock().unwrap();
            assert_eq!(db::login(&mut conn, &jane_key).unwrap_err().0, 401);
            db::login(&mut conn, &new_key).unwrap();
        }
        assert_eq!(
            api(
                State(state.clone()),
                Method::POST,
                "/api/members/manage".parse().unwrap(),
                headers.clone(),
                Ok(Bytes::from(r#"{"op":"remove","user":"jane"}"#)),
            )
            .await
            .unwrap()
            .status(),
            200
        );
        {
            let mut conn = state.db.lock().unwrap();
            assert_eq!(db::login(&mut conn, &new_key).unwrap_err().0, 401);
            let audit = db::scoped(&mut conn, &state.context, &token, Action::Audit, None, None)
                .unwrap()
                .to_string();
            assert!(audit.contains("member.create"));
            assert!(audit.contains("member.rotate_key"));
            assert!(audit.contains("member.remove"));
            assert!(!audit.contains(&jane_key) && !audit.contains(&new_key));
        }
        std::fs::remove_file(path).unwrap();
    }

    fn events(conn: &rusqlite::Connection) -> i64 {
        conn.query_row("SELECT count(*) FROM events", [], |r| r.get(0))
            .unwrap()
    }

    #[tokio::test]
    async fn my_access_route_requires_session_scope_and_rejects_queries() {
        let c = Context {
            env: "DEV".into(),
            origin: "https://demo.test:8443".into(),
            instance: "demo".into(),
        };
        let path = std::env::temp_dir().join(format!("formalys-{}.db", db::random().unwrap()));
        let mut conn = db::open(&path, &c, true).unwrap();
        let key = db::issue(&mut conn, &c, "alice", "designer", "inventory").unwrap();
        let token = db::login(&mut conn, &key).unwrap();
        let state = Arc::new(Runtime {
            context: c,
            db: Mutex::new(conn),
            attempts: Mutex::new(Vec::new()),
            slots: tokio::sync::Semaphore::new(1),
            active: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            update_client: None,
        });
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, format!("{COOKIE}={token}").parse().unwrap());
        headers.insert("x-formalys-scope", "alice/inventory".parse().unwrap());
        let call = |query: &'static str, headers: HeaderMap| {
            api(
                State(state.clone()),
                Method::GET,
                format!("/api/my-access{query}").parse().unwrap(),
                headers,
                Ok(Bytes::new()),
            )
        };
        let before = {
            let conn = state.db.lock().unwrap();
            events(&conn)
        };
        let ok = call("", headers.clone()).await.unwrap();
        assert_eq!(ok.status(), 200);
        let body = axum::body::to_bytes(ok.into_body(), 1 << 20).await.unwrap();
        let reply: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(reply["user"], "alice");
        assert_eq!(reply["app"], "inventory");
        assert_eq!(reply["role"], "designer");
        assert_eq!(reply["layered"], false);
        assert_eq!(reply["layers"], serde_json::json!([]));
        let text = reply.to_string();
        for secret in [
            "token", "digest", "expires", "origin", "cookie", &token, &key,
        ] {
            assert!(
                !text.contains(secret),
                "my-access response leaked sensitive content"
            );
        }
        for query in ["?", "?user=alice", "?app=other", "?layer=DEV"] {
            let refused = call(query, headers.clone()).await.unwrap_err();
            assert_eq!((refused.0, refused.1), (422, "invalid query"), "{query}");
        }
        let no_session = api(
            State(state.clone()),
            Method::GET,
            "/api/my-access".parse().unwrap(),
            HeaderMap::new(),
            Ok(Bytes::new()),
        )
        .await
        .unwrap_err();
        assert_eq!((no_session.0, no_session.1), (401, "sign in required"));
        let mut missing_scope = HeaderMap::new();
        missing_scope.insert(header::COOKIE, format!("{COOKIE}={token}").parse().unwrap());
        let refused = call("", missing_scope).await.unwrap_err();
        assert_eq!((refused.0, refused.1), (400, "scope required"));
        let mut duplicate = headers.clone();
        duplicate.append("x-formalys-scope", "alice/inventory".parse().unwrap());
        let refused = call("", duplicate).await.unwrap_err();
        assert_eq!((refused.0, refused.1), (400, "invalid scope"));
        for bad_scope in [
            "",
            "alice",
            "alice/",
            "/inventory",
            "alice/inventory/extra",
            "ALICE/inventory",
        ] {
            let mut malformed = HeaderMap::new();
            malformed.insert(header::COOKIE, format!("{COOKIE}={token}").parse().unwrap());
            malformed.insert("x-formalys-scope", bad_scope.parse().unwrap());
            let refused = call("", malformed).await.unwrap_err();
            assert_eq!(
                (refused.0, refused.1),
                (400, "invalid scope"),
                "{bad_scope}"
            );
        }
        let mut mismatch = headers.clone();
        mismatch.insert("x-formalys-scope", "bob/orders".parse().unwrap());
        let refused = call("", mismatch).await.unwrap_err();
        assert_eq!((refused.0, refused.1), (412, "session changed"));
        let mut bad_revision = headers.clone();
        bad_revision.insert("x-formalys-form-revision", "x".parse().unwrap());
        let refused = call("", bad_revision).await.unwrap_err();
        assert_eq!((refused.0, refused.1), (400, "invalid form revision"));
        let mut stale_revision = headers.clone();
        stale_revision.insert("x-formalys-form-revision", "999".parse().unwrap());
        assert_eq!(call("", stale_revision).await.unwrap().status(), 200);
        {
            let conn = state.db.lock().unwrap();
            conn.execute("UPDATE sessions SET expires=unixepoch()", [])
                .unwrap();
        }
        let expired = call("", headers.clone()).await.unwrap_err();
        assert_eq!((expired.0, expired.1), (401, "sign in required"));
        {
            let conn = state.db.lock().unwrap();
            assert_eq!(events(&conn), before);
        }
        {
            let mut conn = state.db.lock().unwrap();
            let key =
                db::issue(&mut conn, &state.context, "alice", "designer", "inventory").unwrap();
            let fresh = db::login(&mut conn, &key).unwrap();
            db::scoped(
                &mut conn,
                &state.context,
                &fresh,
                Action::Logout,
                None,
                None,
            )
            .unwrap();
            headers.insert(header::COOKIE, format!("{COOKIE}={fresh}").parse().unwrap());
        }
        let logged_out = call("", headers).await.unwrap_err();
        assert_eq!((logged_out.0, logged_out.1), (401, "sign in required"));
        {
            let conn = state.db.lock().unwrap();
            let dump: String = conn
                .prepare("SELECT group_concat(action, ',') FROM events")
                .unwrap()
                .query_row([], |r| r.get(0))
                .unwrap();
            assert!(!dump.contains("my-access") && !dump.contains("my_access"));
            // Successful my-access and every refusal above wrote no events;
            // later issue/login/logout of the replacement session did.
            assert!(events(&conn) > before);
        }
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn my_access_router_is_get_only_and_sets_guard_headers() {
        let c = Context {
            env: "DEV".into(),
            origin: "https://demo.test:8443".into(),
            instance: "demo".into(),
        };
        let path = std::env::temp_dir().join(format!("formalys-{}.db", db::random().unwrap()));
        let mut conn = db::open(&path, &c, true).unwrap();
        let key = db::issue(&mut conn, &c, "alice", "designer", "inventory").unwrap();
        let token = db::login(&mut conn, &key).unwrap();
        let before = events(&conn);
        let state = Arc::new(Runtime {
            context: c,
            db: Mutex::new(conn),
            attempts: Mutex::new(Vec::new()),
            slots: tokio::sync::Semaphore::new(1),
            active: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            update_client: None,
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn({
            let state = state.clone();
            async move {
                axum::serve(listener, routes(state)).await.unwrap();
            }
        });
        async fn exchange(addr: std::net::SocketAddr, request: String) -> String {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
            stream.write_all(request.as_bytes()).await.unwrap();
            let mut buf = Vec::new();
            stream.read_to_end(&mut buf).await.unwrap();
            String::from_utf8(buf).unwrap()
        }
        let get = format!(
            "GET /api/my-access HTTP/1.1\r\nHost: demo.test:8443\r\nCookie: {COOKIE}={token}\r\nX-Formalys-Scope: alice/inventory\r\nConnection: close\r\n\r\n"
        );
        let response = exchange(addr, get).await;
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
        let lower = response.to_ascii_lowercase();
        for header in [
            "cache-control: no-store",
            "x-content-type-options: nosniff",
            "referrer-policy: no-referrer",
            "content-security-policy:",
        ] {
            assert!(lower.contains(header), "{header} missing in {response}");
        }
        assert!(response.contains("\"user\":\"alice\""));
        assert!(!response.contains(&token) && !response.contains(&key));
        let head = format!(
            "HEAD /api/my-access HTTP/1.1\r\nHost: demo.test:8443\r\nCookie: {COOKIE}={token}\r\nX-Formalys-Scope: alice/inventory\r\nConnection: close\r\n\r\n"
        );
        let head_refused = exchange(addr, head).await;
        assert!(head_refused.starts_with("HTTP/1.1 405"), "{head_refused}");
        assert!(
            head_refused.to_ascii_lowercase().contains("allow: get\r\n"),
            "{head_refused}"
        );
        let post_json = "POST /api/my-access HTTP/1.1\r\nHost: demo.test:8443\r\nOrigin: https://demo.test:8443\r\nContent-Type: application/json\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let refused_json = exchange(addr, post_json.into()).await;
        assert!(refused_json.starts_with("HTTP/1.1 405"), "{refused_json}");
        assert!(
            refused_json.to_ascii_lowercase().contains("allow: get\r\n"),
            "{refused_json}"
        );
        let post_plain = "POST /api/my-access HTTP/1.1\r\nHost: demo.test:8443\r\nOrigin: https://demo.test:8443\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let refused_plain = exchange(addr, post_plain.into()).await;
        assert!(refused_plain.starts_with("HTTP/1.1 405"), "{refused_plain}");
        assert!(
            refused_plain
                .to_ascii_lowercase()
                .contains("allow: get\r\n"),
            "{refused_plain}"
        );
        {
            let conn = state.db.lock().unwrap();
            assert_eq!(events(&conn), before);
        }
        server.abort();
        std::fs::remove_file(path).unwrap();
    }

    fn sessions_secrets(text: &str, token: &str, key: &str) {
        for secret in ["token", "digest", "cookie", "origin", "rowid", token, key] {
            assert!(
                !text.contains(secret),
                "my-sessions response leaked sensitive content"
            );
        }
        assert!(!text.contains("\"sessions\""), "{text}");
    }

    #[tokio::test]
    async fn my_sessions_route_requires_session_scope_and_rejects_queries() {
        let c = Context {
            env: "DEV".into(),
            origin: "https://demo.test:8443".into(),
            instance: "demo".into(),
        };
        let path = std::env::temp_dir().join(format!("formalys-{}.db", db::random().unwrap()));
        let mut conn = db::open(&path, &c, true).unwrap();
        let key = db::issue(&mut conn, &c, "alice", "designer", "inventory").unwrap();
        let token = db::login(&mut conn, &key).unwrap();
        let other = db::login(&mut conn, &key).unwrap();
        let state = Arc::new(Runtime {
            context: c,
            db: Mutex::new(conn),
            attempts: Mutex::new(Vec::new()),
            slots: tokio::sync::Semaphore::new(1),
            active: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            update_client: None,
        });
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, format!("{COOKIE}={token}").parse().unwrap());
        headers.insert("x-formalys-scope", "alice/inventory".parse().unwrap());
        let call = |query: &'static str, headers: HeaderMap| {
            api(
                State(state.clone()),
                Method::GET,
                format!("/api/my-sessions{query}").parse().unwrap(),
                headers,
                Ok(Bytes::new()),
            )
        };
        let before = {
            let conn = state.db.lock().unwrap();
            events(&conn)
        };
        let ok = call("", headers.clone()).await.unwrap();
        assert_eq!(ok.status(), 200);
        let body = axum::body::to_bytes(ok.into_body(), 1 << 20).await.unwrap();
        let reply: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert!(reply["expires_at"].as_i64().unwrap() > 0);
        assert!(reply["expires_in_seconds"].as_i64().unwrap() >= 1);
        assert_eq!(reply["other_active_sessions"], 1);
        sessions_secrets(&reply.to_string(), &token, &key);
        assert!(reply.get("expires").is_none());
        for query in ["?", "?user=alice", "?app=other", "?layer=DEV"] {
            let refused = call(query, headers.clone()).await.unwrap_err();
            assert_eq!((refused.0, refused.1), (422, "invalid query"), "{query}");
        }
        let no_session = api(
            State(state.clone()),
            Method::GET,
            "/api/my-sessions".parse().unwrap(),
            HeaderMap::new(),
            Ok(Bytes::new()),
        )
        .await
        .unwrap_err();
        assert_eq!((no_session.0, no_session.1), (401, "sign in required"));
        let mut malformed = HeaderMap::new();
        malformed.insert(header::COOKIE, format!("{COOKIE}=short").parse().unwrap());
        malformed.insert("x-formalys-scope", "alice/inventory".parse().unwrap());
        let refused = call("", malformed).await.unwrap_err();
        assert_eq!((refused.0, refused.1), (401, "invalid session"));
        let mut duplicate_cookie = headers.clone();
        duplicate_cookie.append(header::COOKIE, format!("{COOKIE}={other}").parse().unwrap());
        let refused = call("", duplicate_cookie).await.unwrap_err();
        assert_eq!((refused.0, refused.1), (401, "invalid session"));
        let mut missing_scope = HeaderMap::new();
        missing_scope.insert(header::COOKIE, format!("{COOKIE}={token}").parse().unwrap());
        let refused = call("", missing_scope).await.unwrap_err();
        assert_eq!((refused.0, refused.1), (400, "scope required"));
        let mut duplicate = headers.clone();
        duplicate.append("x-formalys-scope", "alice/inventory".parse().unwrap());
        let refused = call("", duplicate).await.unwrap_err();
        assert_eq!((refused.0, refused.1), (400, "invalid scope"));
        for bad_scope in [
            "",
            "alice",
            "alice/",
            "/inventory",
            "alice/inventory/extra",
            "ALICE/inventory",
        ] {
            let mut malformed = HeaderMap::new();
            malformed.insert(header::COOKIE, format!("{COOKIE}={token}").parse().unwrap());
            malformed.insert("x-formalys-scope", bad_scope.parse().unwrap());
            let refused = call("", malformed).await.unwrap_err();
            assert_eq!(
                (refused.0, refused.1),
                (400, "invalid scope"),
                "{bad_scope}"
            );
        }
        let mut mismatch = headers.clone();
        mismatch.insert("x-formalys-scope", "bob/orders".parse().unwrap());
        let refused = call("", mismatch).await.unwrap_err();
        assert_eq!((refused.0, refused.1), (412, "session changed"));
        let mut bad_revision = headers.clone();
        bad_revision.insert("x-formalys-form-revision", "x".parse().unwrap());
        let refused = call("", bad_revision).await.unwrap_err();
        assert_eq!((refused.0, refused.1), (400, "invalid form revision"));
        let mut stale_revision = headers.clone();
        stale_revision.insert("x-formalys-form-revision", "999".parse().unwrap());
        assert_eq!(call("", stale_revision).await.unwrap().status(), 200);
        {
            let conn = state.db.lock().unwrap();
            conn.execute("UPDATE sessions SET expires=unixepoch()", [])
                .unwrap();
        }
        let expired = call("", headers.clone()).await.unwrap_err();
        assert_eq!((expired.0, expired.1), (401, "sign in required"));
        {
            let conn = state.db.lock().unwrap();
            assert_eq!(events(&conn), before);
        }
        {
            let mut conn = state.db.lock().unwrap();
            let key =
                db::issue(&mut conn, &state.context, "alice", "designer", "inventory").unwrap();
            let fresh = db::login(&mut conn, &key).unwrap();
            db::scoped(
                &mut conn,
                &state.context,
                &fresh,
                Action::Logout,
                None,
                None,
            )
            .unwrap();
            headers.insert(header::COOKIE, format!("{COOKIE}={fresh}").parse().unwrap());
        }
        let logged_out = call("", headers).await.unwrap_err();
        assert_eq!((logged_out.0, logged_out.1), (401, "sign in required"));
        {
            let (active, events_before_body) = {
                let mut conn = state.db.lock().unwrap();
                let key =
                    db::issue(&mut conn, &state.context, "alice", "designer", "inventory").unwrap();
                let active = db::login(&mut conn, &key).unwrap();
                let events_before_body = events(&conn);
                (active, events_before_body)
            };
            let mut body_headers = HeaderMap::new();
            body_headers.insert(
                header::COOKIE,
                format!("{COOKIE}={active}").parse().unwrap(),
            );
            body_headers.insert("x-formalys-scope", "alice/inventory".parse().unwrap());
            let non_empty_body = api(
                State(state.clone()),
                Method::GET,
                "/api/my-sessions".parse().unwrap(),
                body_headers,
                Ok(Bytes::from_static(br#"{"user":"bob"}"#)),
            )
            .await
            .unwrap_err();
            assert_eq!(
                (non_empty_body.0, non_empty_body.1),
                (422, "unexpected body")
            );
            let conn = state.db.lock().unwrap();
            assert_eq!(events(&conn), events_before_body);
        }
        {
            let conn = state.db.lock().unwrap();
            let dump: String = conn
                .prepare("SELECT group_concat(action, ',') FROM events")
                .unwrap()
                .query_row([], |r| r.get(0))
                .unwrap();
            assert!(!dump.contains("my-sessions") && !dump.contains("my_sessions"));
            assert!(events(&conn) > before);
        }
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn sign_out_others_route_requires_confirmation_scope_and_rejects_queries() {
        let c = Context {
            env: "DEV".into(),
            origin: "https://demo.test:8443".into(),
            instance: "demo".into(),
        };
        let path = std::env::temp_dir().join(format!("formalys-{}.db", db::random().unwrap()));
        let mut conn = db::open(&path, &c, true).unwrap();
        let key = db::issue(&mut conn, &c, "alice", "designer", "inventory").unwrap();
        let token = db::login(&mut conn, &key).unwrap();
        let other = db::login(&mut conn, &key).unwrap();
        let state = Arc::new(Runtime {
            context: c,
            db: Mutex::new(conn),
            attempts: Mutex::new(Vec::new()),
            slots: tokio::sync::Semaphore::new(1),
            active: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            update_client: None,
        });
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, format!("{COOKIE}={token}").parse().unwrap());
        headers.insert("x-formalys-scope", "alice/inventory".parse().unwrap());
        let call = |query: &'static str, headers: HeaderMap, body: &'static [u8]| {
            api(
                State(state.clone()),
                Method::POST,
                format!("/api/my-sessions/sign-out-others{query}")
                    .parse()
                    .unwrap(),
                headers,
                Ok(Bytes::from_static(body)),
            )
        };
        let before = {
            let conn = state.db.lock().unwrap();
            events(&conn)
        };
        for query in ["?", "?user=alice", "?app=inventory"] {
            let refused = call(query, headers.clone(), br#"{"confirm":true}"#)
                .await
                .unwrap_err();
            assert_eq!((refused.0, refused.1), (422, "invalid query"), "{query}");
        }
        for body in [
            b"{}" as &[u8],
            br#"{"confirm":false}"#,
            br#"{"confirm":true,"user":"alice"}"#,
            br#"{"confirm":"yes"}"#,
            b"{",
            b"",
        ] {
            let refused = call("", headers.clone(), body).await.unwrap_err();
            assert_eq!(
                (refused.0, refused.1),
                (422, "confirmation required"),
                "{}",
                String::from_utf8_lossy(body)
            );
        }
        let no_session = api(
            State(state.clone()),
            Method::POST,
            "/api/my-sessions/sign-out-others".parse().unwrap(),
            HeaderMap::new(),
            Ok(Bytes::from_static(br#"{"confirm":true}"#)),
        )
        .await
        .unwrap_err();
        assert_eq!((no_session.0, no_session.1), (401, "sign in required"));
        let mut missing_scope = HeaderMap::new();
        missing_scope.insert(header::COOKIE, format!("{COOKIE}={token}").parse().unwrap());
        let refused = call("", missing_scope, br#"{"confirm":true}"#)
            .await
            .unwrap_err();
        assert_eq!((refused.0, refused.1), (400, "scope required"));
        let mut mismatch = headers.clone();
        mismatch.insert("x-formalys-scope", "bob/orders".parse().unwrap());
        let refused = call("", mismatch, br#"{"confirm":true}"#)
            .await
            .unwrap_err();
        assert_eq!((refused.0, refused.1), (412, "session changed"));
        let mut bad_revision = headers.clone();
        bad_revision.insert("x-formalys-form-revision", "x".parse().unwrap());
        let refused = call("", bad_revision, br#"{"confirm":true}"#)
            .await
            .unwrap_err();
        assert_eq!((refused.0, refused.1), (400, "invalid form revision"));
        {
            let mut conn = state.db.lock().unwrap();
            assert_eq!(events(&conn), before);
            assert_eq!(
                db::scoped(&mut conn, &state.context, &other, Action::Read, None, None).unwrap()["user"],
                "alice"
            );
        }
        let mut stale_revision = headers.clone();
        stale_revision.insert("x-formalys-form-revision", "999".parse().unwrap());
        let ok = call("", stale_revision, br#"{"confirm":true}"#)
            .await
            .unwrap();
        assert_eq!(ok.status(), 200);
        let body = axum::body::to_bytes(ok.into_body(), 1 << 20).await.unwrap();
        let reply: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(reply["ok"], true);
        assert_eq!(reply["revoked"], 1);
        assert_eq!(reply["other_active_sessions"], 0);
        sessions_secrets(&reply.to_string(), &token, &key);
        {
            let mut conn = state.db.lock().unwrap();
            assert_eq!(events(&conn), before + 1);
            let (action, target, ok): (String, Option<String>, bool) = conn
                .query_row(
                    "SELECT action,target,ok FROM events ORDER BY id DESC LIMIT 1",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .unwrap();
            assert_eq!(action, "sessions.revoke_others");
            assert_eq!(target, None);
            assert!(ok);
            assert_eq!(
                db::scoped(&mut conn, &state.context, &other, Action::Read, None, None)
                    .unwrap_err()
                    .0,
                401
            );
            conn.execute("UPDATE sessions SET expires=unixepoch()", [])
                .unwrap();
        }
        let expired = call("", headers, br#"{"confirm":true}"#).await.unwrap_err();
        assert_eq!((expired.0, expired.1), (401, "sign in required"));
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn my_sessions_router_enforces_methods_origin_and_guard_headers() {
        let c = Context {
            env: "DEV".into(),
            origin: "https://demo.test:8443".into(),
            instance: "demo".into(),
        };
        let path = std::env::temp_dir().join(format!("formalys-{}.db", db::random().unwrap()));
        let mut conn = db::open(&path, &c, true).unwrap();
        let key = db::issue(&mut conn, &c, "alice", "designer", "inventory").unwrap();
        let token = db::login(&mut conn, &key).unwrap();
        let other = db::login(&mut conn, &key).unwrap();
        let before = events(&conn);
        let state = Arc::new(Runtime {
            context: c,
            db: Mutex::new(conn),
            attempts: Mutex::new(Vec::new()),
            slots: tokio::sync::Semaphore::new(1),
            active: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            update_client: None,
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn({
            let state = state.clone();
            async move {
                axum::serve(listener, routes(state)).await.unwrap();
            }
        });
        async fn exchange(addr: std::net::SocketAddr, request: String) -> String {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
            stream.write_all(request.as_bytes()).await.unwrap();
            let mut buf = Vec::new();
            stream.read_to_end(&mut buf).await.unwrap();
            String::from_utf8(buf).unwrap()
        }
        let get = format!(
            "GET /api/my-sessions HTTP/1.1\r\nHost: demo.test:8443\r\nCookie: {COOKIE}={token}\r\nX-Formalys-Scope: alice/inventory\r\nConnection: close\r\n\r\n"
        );
        let response = exchange(addr, get).await;
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
        let lower = response.to_ascii_lowercase();
        for header in [
            "cache-control: no-store",
            "x-content-type-options: nosniff",
            "referrer-policy: no-referrer",
            "content-security-policy:",
        ] {
            assert!(lower.contains(header), "{header} missing in {response}");
        }
        assert!(response.contains("\"other_active_sessions\":1"));
        sessions_secrets(&response, &token, &key);
        let head = format!(
            "HEAD /api/my-sessions HTTP/1.1\r\nHost: demo.test:8443\r\nCookie: {COOKIE}={token}\r\nX-Formalys-Scope: alice/inventory\r\nConnection: close\r\n\r\n"
        );
        let head_refused = exchange(addr, head).await;
        assert!(head_refused.starts_with("HTTP/1.1 405"), "{head_refused}");
        assert!(
            head_refused.to_ascii_lowercase().contains("allow: get\r\n"),
            "{head_refused}"
        );
        let post_json = "POST /api/my-sessions HTTP/1.1\r\nHost: demo.test:8443\r\nOrigin: https://demo.test:8443\r\nContent-Type: application/json\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let refused_json = exchange(addr, post_json.into()).await;
        assert!(refused_json.starts_with("HTTP/1.1 405"), "{refused_json}");
        assert!(
            refused_json.to_ascii_lowercase().contains("allow: get\r\n"),
            "{refused_json}"
        );
        let post_plain = "POST /api/my-sessions HTTP/1.1\r\nHost: demo.test:8443\r\nOrigin: https://demo.test:8443\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let refused_plain = exchange(addr, post_plain.into()).await;
        assert!(refused_plain.starts_with("HTTP/1.1 405"), "{refused_plain}");
        assert!(
            refused_plain
                .to_ascii_lowercase()
                .contains("allow: get\r\n"),
            "{refused_plain}"
        );
        let wrong_host = format!(
            "GET /api/my-sessions HTTP/1.1\r\nHost: evil.test:8443\r\nCookie: {COOKIE}={token}\r\nX-Formalys-Scope: alice/inventory\r\nConnection: close\r\n\r\n"
        );
        let host_refused = exchange(addr, wrong_host).await;
        assert!(host_refused.starts_with("HTTP/1.1 403"), "{host_refused}");
        let get_revoke = format!(
            "GET /api/my-sessions/sign-out-others HTTP/1.1\r\nHost: demo.test:8443\r\nCookie: {COOKIE}={token}\r\nX-Formalys-Scope: alice/inventory\r\nConnection: close\r\n\r\n"
        );
        let get_refused = exchange(addr, get_revoke).await;
        assert!(get_refused.starts_with("HTTP/1.1 405"), "{get_refused}");
        assert!(
            get_refused.to_ascii_lowercase().contains("allow: post\r\n"),
            "{get_refused}"
        );
        let bad_origin = format!(
            "POST /api/my-sessions/sign-out-others HTTP/1.1\r\nHost: demo.test:8443\r\nOrigin: https://evil.test:8443\r\nContent-Type: application/json\r\nCookie: {COOKIE}={token}\r\nX-Formalys-Scope: alice/inventory\r\nContent-Length: 16\r\nConnection: close\r\n\r\n{{\"confirm\":true}}"
        );
        let origin_refused = exchange(addr, bad_origin).await;
        assert!(
            origin_refused.starts_with("HTTP/1.1 403"),
            "{origin_refused}"
        );
        let missing_origin = format!(
            "POST /api/my-sessions/sign-out-others HTTP/1.1\r\nHost: demo.test:8443\r\nContent-Type: application/json\r\nCookie: {COOKIE}={token}\r\nX-Formalys-Scope: alice/inventory\r\nContent-Length: 16\r\nConnection: close\r\n\r\n{{\"confirm\":true}}"
        );
        let origin_missing = exchange(addr, missing_origin).await;
        assert!(
            origin_missing.starts_with("HTTP/1.1 403"),
            "{origin_missing}"
        );
        let bad_type = format!(
            "POST /api/my-sessions/sign-out-others HTTP/1.1\r\nHost: demo.test:8443\r\nOrigin: https://demo.test:8443\r\nContent-Type: text/plain\r\nCookie: {COOKIE}={token}\r\nX-Formalys-Scope: alice/inventory\r\nContent-Length: 16\r\nConnection: close\r\n\r\n{{\"confirm\":true}}"
        );
        let type_refused = exchange(addr, bad_type).await;
        assert!(type_refused.starts_with("HTTP/1.1 415"), "{type_refused}");
        let post = format!(
            "POST /api/my-sessions/sign-out-others HTTP/1.1\r\nHost: demo.test:8443\r\nOrigin: https://demo.test:8443\r\nContent-Type: application/json\r\nCookie: {COOKIE}={token}\r\nX-Formalys-Scope: alice/inventory\r\nContent-Length: 16\r\nConnection: close\r\n\r\n{{\"confirm\":true}}"
        );
        let revoked = exchange(addr, post).await;
        assert!(revoked.starts_with("HTTP/1.1 200"), "{revoked}");
        assert!(revoked.contains("\"revoked\":1"), "{revoked}");
        sessions_secrets(&revoked, &token, &key);
        let other_get = format!(
            "GET /api/my-sessions HTTP/1.1\r\nHost: demo.test:8443\r\nCookie: {COOKIE}={other}\r\nX-Formalys-Scope: alice/inventory\r\nConnection: close\r\n\r\n"
        );
        let other_refused = exchange(addr, other_get).await;
        assert!(other_refused.starts_with("HTTP/1.1 401"), "{other_refused}");
        {
            let conn = state.db.lock().unwrap();
            assert_eq!(events(&conn), before + 1);
        }
        server.abort();
        std::fs::remove_file(path).unwrap();
    }
}
