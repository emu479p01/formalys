//! Owner-only browser update routes against a mock runner socket.
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use formalys::{
    access::Environment,
    auth::{cookie, store},
    http::{app, state::*},
    schema,
};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::OnceLock,
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::UnixListener,
    sync::Mutex,
};
use tower::ServiceExt;

const ORIGIN: &str = "https://forms.example.test";

fn env_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(Mutex::default)
}

fn scratch() -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "formalys-updates-{:032x}",
        getrandom::u64().unwrap()
    ));
    fs::create_dir(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    dir
}

fn update_id() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    format!("{seconds}-{:032x}", getrandom::u64().unwrap() as u128)
}

struct Fixture {
    dir: PathBuf,
    app: axum::Router,
    owner_token: String,
    other_token: String,
}

fn fixture() -> Fixture {
    let dir = scratch();
    let db_path = dir.join("web.db");
    let db = schema::initialize(
        &db_path,
        schema::Instance {
            name: "test",
            environment: "DEV",
            origin: ORIGIN,
        },
        |tx| {
            tx.execute(
                "INSERT INTO FW_AuthConfig(id, owner_email) VALUES(1,'owner@example.test')",
                [],
            )?;
            tx.execute(
                "INSERT INTO FW_Account(email, display_name) VALUES('owner@example.test','owner')",
                [],
            )?;
            let owner = tx.last_insert_rowid();
            tx.execute(
                "INSERT INTO FW_Account(email, display_name) VALUES('other@example.test','other')",
                [],
            )?;
            tx.execute(
                "INSERT INTO FW_InstanceOwner(id, account_id) VALUES(1,?)",
                [owner],
            )?;
            Ok(())
        },
    )
    .unwrap();
    let owner_token =
        store::create_session(&db, 1, store::SessionVia::Password, None, None, None).unwrap();
    let other_token =
        store::create_session(&db, 2, store::SessionVia::Password, None, None, None).unwrap();
    let info = InstanceInfo {
        name: "test".into(),
        environment: Environment::Dev,
        origin: ORIGIN.into(),
        state_dir: dir.clone(),
    };
    Fixture {
        app: app::build(AppState::new(info, db)),
        dir,
        owner_token,
        other_token,
    }
}

async fn start_runner(dir: &Path) -> PathBuf {
    let sock = dir.join("update.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    fs::set_permissions(&sock, fs::Permissions::from_mode(0o600)).unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut reader = BufReader::new(stream);
                let mut line = String::new();
                if reader.read_line(&mut line).await.is_err() {
                    return;
                }
                let req: Value = serde_json::from_str(line.trim()).unwrap();
                let id = req["id"].as_str().unwrap().to_owned();
                let op = req["op"].as_str().unwrap();
                let mut stream = reader.into_inner();
                if op == "upload" {
                    let ready =
                        json!({"v":1,"id":id,"ok":true,"result":{"ready":true},"error":null});
                    stream.write_all(format!("{ready}\n").as_bytes()).await.ok();
                    let mut buf = vec![0; req["args"]["size"].as_u64().unwrap() as usize];
                    let _ = tokio::io::AsyncReadExt::read_exact(&mut stream, &mut buf).await;
                }
                let result = if op == "status" {
                    json!({
                        "features":["restore","delete_staged"],"runner":"1.0.0","current":"1.0.0","previous":null,"highest_healthy":"1.0.0",
                        "latest":null,"staged":[],"last_switch":null,"job":null,"now":1
                    })
                } else {
                    json!({"id": id, "op": op, "state": "queued"})
                };
                let reply = json!({"v":1,"id":id,"ok":true,"result":result,"error":null});
                stream.write_all(format!("{reply}\n").as_bytes()).await.ok();
            });
        }
    });
    sock
}

fn request(
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Body,
    headers: &[(&str, &str)],
) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(path)
        .header("host", "forms.example.test");
    if method != "GET" {
        builder = builder.header("origin", ORIGIN);
    }
    if let Some(token) = token {
        builder = builder.header("cookie", format!("{}={token}", cookie::SESSION_COOKIE));
    }
    for (k, v) in headers {
        builder = builder.header(*k, *v);
    }
    builder.body(body).unwrap()
}

async fn send(app: &axum::Router, req: Request<Body>) -> (StatusCode, Value) {
    let response = app.clone().oneshot(req).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let value = serde_json::from_slice(&bytes).unwrap_or(json!({}));
    (status, value)
}

#[tokio::test]
async fn owner_can_use_every_update_route() {
    let _guard = env_lock().lock().await;
    let fixture = fixture();
    let sock = start_runner(&fixture.dir).await;
    unsafe { std::env::set_var("FORMALYS_UPDATE_SOCKET", &sock) };
    let id = update_id();

    let (status, body) = send(
        &fixture.app,
        request(
            "GET",
            "/api/updates",
            Some(&fixture.owner_token),
            Body::empty(),
            &[],
        ),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["compose"], false, "{body}");

    for (path, payload) in [
        ("/api/updates/check", json!({})),
        ("/api/updates/fetch", json!({"version":"1.0.1"})),
        (
            "/api/updates/apply",
            json!({"version":"1.0.1","if_current":"1.0.0","confirm":true}),
        ),
        (
            "/api/updates/rollback",
            json!({"version":"1.0.0","if_current":"1.0.1","confirm":true}),
        ),
        (
            "/api/updates/delete",
            json!({"version":"0.9.0","if_current":"1.0.0","confirm":true}),
        ),
    ] {
        let (status, body) = send(
            &fixture.app,
            request(
                "POST",
                path,
                Some(&fixture.owner_token),
                Body::from(payload.to_string()),
                &[
                    ("content-type", "application/json"),
                    ("x-formalys-update-id", &id),
                ],
            ),
        )
        .await;
        assert_eq!(status, 202, "{path} {body}");
    }

    let (status, body) = send(
        &fixture.app,
        request(
            "POST",
            "/api/updates/upload",
            Some(&fixture.owner_token),
            Body::from("bundle-bytes"),
            &[
                ("content-type", "application/octet-stream"),
                ("content-length", "12"),
                ("x-formalys-update-id", &update_id()),
            ],
        ),
    )
    .await;
    assert_eq!(status, 202, "{body}");
    unsafe { std::env::remove_var("FORMALYS_UPDATE_SOCKET") };
    fs::remove_dir_all(fixture.dir).unwrap();
}

#[tokio::test]
async fn invalid_input_is_rejected_on_each_route() {
    let _guard = env_lock().lock().await;
    let fixture = fixture();
    let sock = start_runner(&fixture.dir).await;
    unsafe { std::env::set_var("FORMALYS_UPDATE_SOCKET", &sock) };

    let (status, _) = send(
        &fixture.app,
        request(
            "GET",
            "/api/updates?id=bad",
            Some(&fixture.owner_token),
            Body::empty(),
            &[],
        ),
    )
    .await;
    assert_eq!(status, 400);

    let (status, _) = send(
        &fixture.app,
        request(
            "POST",
            "/api/updates/check",
            Some(&fixture.owner_token),
            Body::from("[]"),
            &[
                ("content-type", "application/json"),
                ("x-formalys-update-id", &update_id()),
            ],
        ),
    )
    .await;
    assert_eq!(status, 400);

    let (status, _) = send(
        &fixture.app,
        request(
            "POST",
            "/api/updates/fetch",
            Some(&fixture.owner_token),
            Body::from(json!({"version":"nope"}).to_string()),
            &[
                ("content-type", "application/json"),
                ("x-formalys-update-id", &update_id()),
            ],
        ),
    )
    .await;
    assert_eq!(status, 400);

    let (status, _) = send(
        &fixture.app,
        request(
            "POST",
            "/api/updates/upload",
            Some(&fixture.owner_token),
            Body::from("x"),
            &[
                ("content-type", "application/json"),
                ("content-length", "1"),
                ("x-formalys-update-id", &update_id()),
            ],
        ),
    )
    .await;
    assert_eq!(status, 415);

    let (status, _) = send(
        &fixture.app,
        request(
            "POST",
            "/api/updates/apply",
            Some(&fixture.owner_token),
            Body::from(json!({"version":"1.0.1","if_current":"1.0.0","confirm":false}).to_string()),
            &[
                ("content-type", "application/json"),
                ("x-formalys-update-id", &update_id()),
            ],
        ),
    )
    .await;
    assert_eq!(status, 400);

    let (status, _) = send(
        &fixture.app,
        request(
            "POST",
            "/api/updates/rollback",
            Some(&fixture.owner_token),
            Body::from(json!({"version":"1.0.0","if_current":"1.0.1"}).to_string()),
            &[
                ("content-type", "application/json"),
                ("x-formalys-update-id", &update_id()),
            ],
        ),
    )
    .await;
    assert_eq!(status, 400);

    unsafe { std::env::remove_var("FORMALYS_UPDATE_SOCKET") };
    fs::remove_dir_all(fixture.dir).unwrap();
}

#[tokio::test]
async fn missing_session_and_non_owner_are_denied_on_each_route() {
    let _guard = env_lock().lock().await;
    let fixture = fixture();
    let sock = start_runner(&fixture.dir).await;
    unsafe { std::env::set_var("FORMALYS_UPDATE_SOCKET", &sock) };
    let id = update_id();
    let posts = [
        ("/api/updates/check", "{}", "application/json"),
        (
            "/api/updates/fetch",
            r#"{"version":"1.0.1"}"#,
            "application/json",
        ),
        ("/api/updates/upload", "x", "application/octet-stream"),
        (
            "/api/updates/apply",
            r#"{"version":"1.0.1","if_current":"1.0.0","confirm":true}"#,
            "application/json",
        ),
        (
            "/api/updates/rollback",
            r#"{"version":"1.0.0","if_current":"1.0.1","confirm":true}"#,
            "application/json",
        ),
        (
            "/api/updates/delete",
            r#"{"version":"0.9.0","if_current":"1.0.0","confirm":true}"#,
            "application/json",
        ),
    ];
    let (status, _) = send(
        &fixture.app,
        request("GET", "/api/updates", None, Body::empty(), &[]),
    )
    .await;
    assert_eq!(status, 401, "anonymous status");
    for (path, payload, media) in posts {
        let (status, _) = send(
            &fixture.app,
            request(
                "POST",
                path,
                None,
                Body::from(payload),
                &[
                    ("content-type", media),
                    ("content-length", &payload.len().to_string()),
                    ("x-formalys-update-id", id.as_str()),
                ],
            ),
        )
        .await;
        assert_eq!(status, 401, "{path} anonymous");
        let (status, _) = send(
            &fixture.app,
            request(
                "POST",
                path,
                Some(&fixture.other_token),
                Body::from(payload),
                &[
                    ("content-type", media),
                    ("content-length", &payload.len().to_string()),
                    ("x-formalys-update-id", id.as_str()),
                ],
            ),
        )
        .await;
        assert_eq!(status, 403, "{path} non-owner");
    }

    let (status, _) = send(
        &fixture.app,
        request(
            "GET",
            "/api/updates",
            Some(&fixture.other_token),
            Body::empty(),
            &[],
        ),
    )
    .await;
    assert_eq!(status, 403);

    unsafe { std::env::remove_var("FORMALYS_UPDATE_SOCKET") };
    fs::remove_dir_all(fixture.dir).unwrap();
}

#[tokio::test]
async fn transferred_owner_loses_update_rights_at_once() {
    let _guard = env_lock().lock().await;
    let fixture = fixture();
    let sock = start_runner(&fixture.dir).await;
    unsafe { std::env::set_var("FORMALYS_UPDATE_SOCKET", &sock) };

    let (status, _) = send(
        &fixture.app,
        request(
            "GET",
            "/api/updates",
            Some(&fixture.owner_token),
            Body::empty(),
            &[],
        ),
    )
    .await;
    assert_eq!(status, 200);

    let db = rusqlite::Connection::open(fixture.dir.join("web.db")).unwrap();
    db.execute("UPDATE FW_InstanceOwner SET account_id=2 WHERE id=1", [])
        .unwrap();
    drop(db);

    let (status, _) = send(
        &fixture.app,
        request(
            "GET",
            "/api/updates",
            Some(&fixture.owner_token),
            Body::empty(),
            &[],
        ),
    )
    .await;
    assert_eq!(status, 403);

    let (status, body) = send(
        &fixture.app,
        request(
            "GET",
            "/api/updates",
            Some(&fixture.other_token),
            Body::empty(),
            &[],
        ),
    )
    .await;
    assert_eq!(status, 200, "{body}");

    unsafe { std::env::remove_var("FORMALYS_UPDATE_SOCKET") };
    fs::remove_dir_all(fixture.dir).unwrap();
}

/// An old image keeps its old runner, which only says `network`. The server adds the cause
/// when the machine has no CA certificates.
#[tokio::test]
async fn an_old_runner_failure_names_missing_certificates() {
    let _guard = env_lock().lock().await;
    let fixture = fixture();
    let sock = fixture.dir.join("update.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    fs::set_permissions(&sock, fs::Permissions::from_mode(0o600)).unwrap();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            let req: Value = serde_json::from_str(line.trim()).unwrap();
            let reply = json!({"v":1,"id":req["id"],"ok":true,"error":null,
                "result":{"job":{"state":"failed","error":"network"}}});
            let mut stream = reader.into_inner();
            stream.write_all(format!("{reply}\n").as_bytes()).await.ok();
        }
    });
    unsafe { std::env::set_var("FORMALYS_UPDATE_SOCKET", &sock) };
    let bundle = fixture.dir.join("ca.crt");
    fs::write(&bundle, "test").unwrap();
    for (path, code) in [
        (bundle, "network"),
        (fixture.dir.join("missing.crt"), "certificates"),
    ] {
        unsafe { std::env::set_var("CURL_CA_BUNDLE", &path) };
        let (status, body) = send(
            &fixture.app,
            request(
                "GET",
                "/api/updates",
                Some(&fixture.owner_token),
                Body::empty(),
                &[],
            ),
        )
        .await;
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["job"]["error"], code, "{body}");
    }
    unsafe { std::env::remove_var("CURL_CA_BUNDLE") };
    unsafe { std::env::remove_var("FORMALYS_UPDATE_SOCKET") };
    fs::remove_dir_all(fixture.dir).unwrap();
}

/// The runner refuses the owner until `update-operator grant` has run on the host.
/// The page must not answer that only the Master Admin may update.
#[tokio::test]
async fn a_missing_host_grant_is_told_to_the_owner_only() {
    let _guard = env_lock().lock().await;
    let fixture = fixture();
    let sock = fixture.dir.join("update.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    fs::set_permissions(&sock, fs::Permissions::from_mode(0o600)).unwrap();
    tokio::spawn(async move {
        let mut calls = 0;
        while let Ok((stream, _)) = listener.accept().await {
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            let req: Value = serde_json::from_str(line.trim()).unwrap();
            // The second owner call is refused like a process the runner does not know.
            calls += 1;
            let id = if calls == 1 {
                req["id"].clone()
            } else {
                Value::Null
            };
            let reply = json!({"v":1,"id":id,"ok":false,"result":null,
                "error":{"code":"forbidden"}});
            let mut stream = reader.into_inner();
            stream.write_all(format!("{reply}\n").as_bytes()).await.ok();
        }
    });
    unsafe { std::env::set_var("FORMALYS_UPDATE_SOCKET", &sock) };
    for (token, expected, code) in [
        (&fixture.owner_token, 403, "updates_not_granted"),
        (&fixture.owner_token, 503, "unavailable"),
        (&fixture.other_token, 403, "forbidden"),
    ] {
        let (status, body) = send(
            &fixture.app,
            request("GET", "/api/updates", Some(token), Body::empty(), &[]),
        )
        .await;
        assert_eq!(status, expected, "{body}");
        assert_eq!(body["code"], code, "{body}");
    }
    unsafe { std::env::remove_var("FORMALYS_UPDATE_SOCKET") };
    fs::remove_dir_all(fixture.dir).unwrap();
}

const SET: &str = "formalys-20261224T010203Z";

/// A runner that records the restore calls it is given.
fn restore_runner(
    dir: &Path,
    features: Option<Value>,
    granted: bool,
) -> (PathBuf, std::sync::Arc<std::sync::Mutex<Vec<Value>>>) {
    let sock = dir.join("update.sock");
    let _ = fs::remove_file(&sock);
    let listener = UnixListener::bind(&sock).unwrap();
    fs::set_permissions(&sock, fs::Permissions::from_mode(0o600)).unwrap();
    let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = calls.clone();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            let req: Value = serde_json::from_str(line.trim()).unwrap();
            let mut result = json!({"id": req["id"], "op": req["op"], "state": "queued"});
            if req["op"] == "status" {
                result = json!({"job": null});
                if let Some(features) = &features {
                    result["features"] = features.clone();
                }
            } else {
                seen.lock().unwrap().push(req.clone());
            }
            let reply = if granted {
                json!({"v":1,"id":req["id"],"ok":true,"result":result,"error":null})
            } else {
                json!({"v":1,"id":req["id"],"ok":false,"result":null,
                    "error":{"code":"forbidden"}})
            };
            let mut stream = reader.into_inner();
            stream.write_all(format!("{reply}\n").as_bytes()).await.ok();
        }
    });
    (sock, calls)
}

async fn restore(
    fixture: &Fixture,
    token: Option<&str>,
    name: &str,
    payload: &str,
    id: &str,
) -> (StatusCode, Value) {
    send(
        &fixture.app,
        request(
            "POST",
            &format!("/api/system/backups/{name}/restore"),
            token,
            Body::from(payload.to_owned()),
            &[
                ("content-type", "application/json"),
                ("x-formalys-update-id", id),
            ],
        ),
    )
    .await
}

fn restore_audit(fixture: &Fixture) -> Vec<String> {
    let db = rusqlite::Connection::open(fixture.dir.join("web.db")).unwrap();
    let mut query = db
        .prepare("SELECT outcome FROM FW_AuthAudit WHERE operation='backup.restore' ORDER BY id")
        .unwrap();
    query
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[tokio::test]
async fn the_owner_starts_a_restore_and_it_is_audited() {
    let _guard = env_lock().lock().await;
    let fixture = fixture();
    let (sock, calls) = restore_runner(&fixture.dir, Some(json!(["restore"])), true);
    unsafe { std::env::set_var("FORMALYS_UPDATE_SOCKET", &sock) };
    let owner = Some(fixture.owner_token.as_str());
    let id = update_id();
    for name in [SET.to_owned(), format!("{SET}-2")] {
        let (status, body) = restore(&fixture, owner, &name, r#"{"confirm":"test"}"#, &id).await;
        assert_eq!(status, 202, "{body}");
        assert_eq!(body["op"], "restore");
    }
    let calls = calls.lock().unwrap().clone();
    assert_eq!(calls[0]["args"], json!({"name": SET, "confirm": true}));
    assert_eq!(calls[0]["id"], id);
    assert_eq!(calls[0]["actor"], json!({"account_id": 1}));
    assert_eq!(restore_audit(&fixture), ["success", "success"]);
    unsafe { std::env::remove_var("FORMALYS_UPDATE_SOCKET") };
    fs::remove_dir_all(fixture.dir).unwrap();
}

#[tokio::test]
async fn a_restore_is_refused_before_the_runner_hears_of_it() {
    let _guard = env_lock().lock().await;
    let fixture = fixture();
    let (sock, calls) = restore_runner(&fixture.dir, Some(json!(["restore"])), true);
    unsafe { std::env::set_var("FORMALYS_UPDATE_SOCKET", &sock) };
    let owner = Some(fixture.owner_token.as_str());
    let good = r#"{"confirm":"test"}"#;
    let id = update_id();

    let (status, _) = restore(&fixture, None, SET, good, &id).await;
    assert_eq!(status, 401);
    let other = Some(fixture.other_token.as_str());
    let (status, _) = restore(&fixture, other, SET, good, &id).await;
    assert_eq!(status, 403);

    for name in [
        "%2e%2e",
        "..%2Fformalys-20261224T010203Z",
        "formalys-20261224T010203Z%2F..",
        "formalys-20261224T010203Z-",
        "formalys-20261224T010203Z-1-2",
        "formalys-2026122xT010203Z",
        "recovered",
    ] {
        let (status, body) = restore(&fixture, owner, name, good, &id).await;
        assert_eq!(status, 404, "{name} {body}");
    }
    for (payload, code) in [
        (r#"{"confirm":"other"}"#, "confirm_mismatch"),
        (r#"{"confirm":true}"#, "bad_request"),
        (r#"{}"#, "bad_request"),
        (r#"{"confirm":"test","name":"x"}"#, "bad_request"),
    ] {
        let (status, body) = restore(&fixture, owner, SET, payload, &id).await;
        assert_eq!((status.as_u16(), body["code"].as_str()), (400, Some(code)));
    }
    let (status, _) = restore(&fixture, owner, SET, good, "not-an-id").await;
    assert_eq!(status, 400);

    // A sign-in that is no longer fresh.
    let db = rusqlite::Connection::open(fixture.dir.join("web.db")).unwrap();
    db.execute(
        "UPDATE FW_Session SET signed_in_at = signed_in_at - 3600",
        [],
    )
    .unwrap();
    drop(db);
    let (status, body) = restore(&fixture, owner, SET, good, &id).await;
    assert_eq!(status, 403, "{body}");
    assert_eq!(body["code"], "reauth_required");
    assert_eq!(restore_audit(&fixture).last().unwrap(), "denied");

    assert!(calls.lock().unwrap().is_empty());
    unsafe { std::env::remove_var("FORMALYS_UPDATE_SOCKET") };
    fs::remove_dir_all(fixture.dir).unwrap();
}

#[tokio::test]
async fn a_restore_says_why_the_runner_cannot_do_it() {
    let _guard = env_lock().lock().await;
    let fixture = fixture();
    let owner = Some(fixture.owner_token.as_str());
    let good = r#"{"confirm":"test"}"#;
    unsafe { std::env::remove_var("FORMALYS_UPDATE_SOCKET") };
    let (status, body) = restore(&fixture, owner, SET, good, &update_id()).await;
    assert_eq!(
        (status.as_u16(), body["code"].as_str()),
        (409, Some("runner_missing"))
    );

    for (features, granted, code) in [
        (None, true, "runner_old"),
        (Some(json!([])), true, "runner_old"),
        (Some(json!(["restore"])), false, "not_granted"),
    ] {
        let (sock, calls) = restore_runner(&fixture.dir, features, granted);
        unsafe { std::env::set_var("FORMALYS_UPDATE_SOCKET", &sock) };
        let (status, body) = restore(&fixture, owner, SET, good, &update_id()).await;
        assert_eq!((status.as_u16(), body["code"].as_str()), (409, Some(code)));
        assert!(calls.lock().unwrap().is_empty());
    }
    assert_eq!(restore_audit(&fixture), ["failed"; 4]);
    unsafe { std::env::remove_var("FORMALYS_UPDATE_SOCKET") };
    fs::remove_dir_all(fixture.dir).unwrap();
}

async fn delete(fixture: &Fixture, token: &str, payload: &str) -> (StatusCode, Value) {
    send(
        &fixture.app,
        request(
            "POST",
            "/api/updates/delete",
            Some(token),
            Body::from(payload.to_owned()),
            &[
                ("content-type", "application/json"),
                ("x-formalys-update-id", &update_id()),
            ],
        ),
    )
    .await
}

/// The runner belongs to the image or kit, so an older one is not sent the request.
#[tokio::test]
async fn a_deletion_reaches_only_a_runner_that_can_do_it() {
    let _guard = env_lock().lock().await;
    let fixture = fixture();
    let owner = fixture.owner_token.clone();
    let good = r#"{"version":"1.0.1","if_current":"1.0.0","confirm":true}"#;

    for features in [None, Some(json!(["restore"]))] {
        let (sock, calls) = restore_runner(&fixture.dir, features, true);
        unsafe { std::env::set_var("FORMALYS_UPDATE_SOCKET", &sock) };
        let (status, body) = delete(&fixture, &owner, good).await;
        assert_eq!(
            (status.as_u16(), body["code"].as_str()),
            (409, Some("runner_old")),
            "{body}"
        );
        assert!(calls.lock().unwrap().is_empty());
    }

    let (sock, calls) = restore_runner(&fixture.dir, Some(json!(["delete_staged"])), true);
    unsafe { std::env::set_var("FORMALYS_UPDATE_SOCKET", &sock) };
    for payload in [
        r#"{"version":"1.0.1","if_current":"1.0.0","confirm":false}"#,
        r#"{"version":"1.0.1","confirm":true}"#,
        r#"{"version":"../x","if_current":"1.0.0","confirm":true}"#,
    ] {
        let (status, body) = delete(&fixture, &owner, payload).await;
        assert_eq!(status, 400, "{payload} {body}");
    }
    let (status, _) = delete(&fixture, &fixture.other_token, good).await;
    assert_eq!(status, 403);
    assert!(calls.lock().unwrap().is_empty());
    let (status, body) = delete(&fixture, &owner, good).await;
    assert_eq!(status, 202, "{body}");
    assert_eq!(body["op"], "delete");
    let calls = calls.lock().unwrap().clone();
    assert_eq!(calls[0]["op"], "delete");
    assert_eq!(
        calls[0]["args"],
        json!({"version":"1.0.1","if_current":"1.0.0","confirm":true})
    );
    unsafe { std::env::remove_var("FORMALYS_UPDATE_SOCKET") };
    fs::remove_dir_all(fixture.dir).unwrap();
}
