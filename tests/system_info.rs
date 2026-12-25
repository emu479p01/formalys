//! Owner-only instance information and the read-only database diagnostic.
use axum::body::Body;
use axum::http::{Request, StatusCode};
use formalys::access::Environment;
use formalys::auth::Caller;
use formalys::http::{app, state::*};
use formalys::schema;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tower::ServiceExt;

const ORIGIN: &str = "https://forms.example.test";

/// The diagnostic slot is shared by the whole process, so these tests take turns.
fn gate() -> &'static tokio::sync::Mutex<()> {
    static GATE: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();
    GATE.get_or_init(|| tokio::sync::Mutex::new(()))
}

fn owner() -> Caller {
    Caller {
        account_id: 1,
        email: "owner@example.test".into(),
        is_owner: true,
        signed_in_at: 1,
    }
}

fn member() -> Caller {
    Caller {
        account_id: 2,
        email: "member@example.test".into(),
        is_owner: false,
        signed_in_at: 1,
    }
}

struct Harness {
    dir: PathBuf,
    app: axum::Router,
}

impl Drop for Harness {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The app runs on `live.db`; the diagnostic opens `web.db`, a copy. A test can then lock
/// the file under check without stopping the requests themselves.
fn harness() -> Harness {
    let dir = std::env::temp_dir().join(format!(
        "formalys-sysinfo-{:032x}",
        getrandom::u64().unwrap()
    ));
    std::fs::create_dir(&dir).unwrap();
    let db = schema::initialize(
        &dir.join("live.db"),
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
                "INSERT INTO FW_Account(id, email, display_name) VALUES(1,'owner@example.test','Owner')",
                [],
            )?;
            tx.execute("INSERT INTO FW_InstanceOwner(id, account_id) VALUES(1,1)", [])?;
            tx.execute(
                "INSERT INTO FW_Account(id, email, display_name) VALUES(2,'member@example.test','Member')",
                [],
            )?;
            Ok(())
        },
    )
    .unwrap();
    std::fs::copy(dir.join("live.db"), dir.join("web.db")).unwrap();
    let app = app::build(AppState::new(
        InstanceInfo {
            name: "test".into(),
            environment: Environment::Dev,
            origin: ORIGIN.into(),
            state_dir: dir.clone(),
        },
        db,
    ));
    Harness { dir, app }
}

/// Locks the file under check from outside. A check that starts now waits, on any machine, until the
/// returned connection is dropped (it gives up after its busy timeout of five seconds).
fn hold_database(dir: &Path) -> rusqlite::Connection {
    let db = rusqlite::Connection::open(dir.join("web.db")).unwrap();
    db.execute_batch("BEGIN EXCLUSIVE").unwrap();
    db
}

async fn get(app: &axum::Router, path: &str, caller: Option<Caller>) -> (StatusCode, String) {
    let mut request = Request::builder()
        .method("GET")
        .uri(path)
        .header("host", "forms.example.test")
        .body(Body::empty())
        .unwrap();
    if let Some(caller) = caller {
        request.extensions_mut().insert(caller);
    }
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (status, String::from_utf8(bytes.to_vec()).unwrap())
}

async fn get_json(app: &axum::Router, path: &str) -> Value {
    let (status, body) = get(app, path, Some(owner())).await;
    assert_eq!(status, StatusCode::OK, "{path}: {body}");
    serde_json::from_str(&body).unwrap()
}

fn assert_no_path(body: &str, dir: &Path) {
    let dir = dir.to_string_lossy();
    assert!(!body.contains(dir.as_ref()), "reply holds a path: {body}");
    assert!(
        !body.contains("web.db"),
        "reply names the database file: {body}"
    );
}

#[tokio::test]
async fn owner_gets_the_documented_info_shape() {
    let h = harness();
    let info = get_json(&h.app, "/api/system/info").await;
    assert_eq!(info["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(info["backupSchemaVersion"], 11);
    assert!(info["startedAt"].as_u64().unwrap() > 0);
    assert!(info["uptimeSeconds"].is_u64());
    assert!(matches!(
        info["deployment"].as_str(),
        Some("compose" | "home" | "other")
    ));
    assert_eq!(info["os"], std::env::consts::OS);
    assert_eq!(info["arch"], std::env::consts::ARCH);
    assert!(info["cpus"].is_u64() || info["cpus"].is_null());
    assert!(info["sqliteVersion"].as_str().unwrap().starts_with('3'));
    assert!(info["timezone"].is_string() || info["timezone"].is_null());
    // Memory is either both figures or null, never half of a pair.
    let memory = &info["memory"];
    assert!(memory.is_null() || (memory["total"].is_u64() && memory["available"].is_u64()));
    assert_no_path(&info.to_string(), &h.dir);
}

#[tokio::test]
async fn owner_gets_the_documented_diagnostic_shape() {
    let _turn = gate().lock().await;
    let h = harness();
    let report = get_json(&h.app, "/api/system/database/diagnostics").await;
    let data = &report["data"];
    assert_eq!(data["quickCheck"], serde_json::json!(["ok"]));
    assert_eq!(data["foreignKeyViolations"], 0);
    assert!(data["journalMode"].is_string());
    assert_eq!(data["busyTimeoutMs"], 5000);
    assert!(data["pageCount"].as_i64().unwrap() > 0);
    assert!(data["pageSize"].as_i64().unwrap() > 0);
    assert!(data["freelistCount"].is_i64());
    assert!(data["bytes"].is_i64());
    assert!(data["reclaimableBytes"].is_i64());
    assert!(data["walBytes"].is_u64());
    assert_eq!(report["notChecked"], serde_json::json!([]));
    let tables = report["tables"].as_array().unwrap();
    assert!(!tables.is_empty() && tables.len() <= 20);
    for table in tables {
        assert!(table["name"].is_string());
        assert!(table["rows"].is_i64());
        assert!(table["bytes"].is_i64());
    }
    assert!(report["checkedAt"].is_u64());
    assert!(report["durationMs"].is_u64());
    assert_no_path(&report.to_string(), &h.dir);
}

#[tokio::test]
async fn a_member_and_a_signed_out_caller_are_refused() {
    let h = harness();
    for path in ["/api/system/info", "/api/system/database/diagnostics"] {
        let (status, body) = get(&h.app, path, Some(member())).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "member {path}: {body}");
        assert_no_path(&body, &h.dir);
        let (status, body) = get(&h.app, path, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "anonymous {path}: {body}");
        assert_no_path(&body, &h.dir);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_check_at_once_is_answered_busy() {
    let _turn = gate().lock().await;
    let h = harness();
    let held = hold_database(&h.dir);
    let first_app = h.app.clone();
    let first = tokio::spawn(async move {
        get(
            &first_app,
            "/api/system/database/diagnostics",
            Some(owner()),
        )
        .await
    });
    tokio::time::sleep(Duration::from_millis(150)).await;
    let (status, body) = get(&h.app, "/api/system/database/diagnostics", Some(owner())).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let error: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(error["code"], "busy");
    assert_no_path(&body, &h.dir);
    drop(held);
    let (status, body) = first.await.unwrap();
    assert_eq!(status, StatusCode::OK, "{body}");
    // The slot is free again once the first check has answered.
    let (status, _) = get(&h.app, "/api/system/database/diagnostics", Some(owner())).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_route_is_answered_while_the_check_runs() {
    let _turn = gate().lock().await;
    let h = harness();
    let held = hold_database(&h.dir);
    let check_app = h.app.clone();
    let check = tokio::spawn(async move {
        get(
            &check_app,
            "/api/system/database/diagnostics",
            Some(owner()),
        )
        .await
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    let started = Instant::now();
    let (status, body) = get(&h.app, "/api/system/info", Some(owner())).await;
    let took = started.elapsed();
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        !check.is_finished(),
        "the check finished before the other route answered"
    );
    assert!(
        took < Duration::from_secs(2),
        "info waited {took:?} behind the check"
    );
    drop(held);
    let (status, body) = check.await.unwrap();
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn a_foreign_key_violation_is_counted() {
    let _turn = gate().lock().await;
    let h = harness();
    {
        // Foreign keys are off only for this seeding connection, to leave a broken row behind.
        let db = rusqlite::Connection::open(h.dir.join("web.db")).unwrap();
        db.execute_batch(
            "PRAGMA foreign_keys=OFF;
             CREATE TABLE SYS_Child(id INTEGER PRIMARY KEY, parent INTEGER REFERENCES FW_Account(id));
             INSERT INTO SYS_Child(id, parent) VALUES(1, 999), (2, 998), (3, 1);",
        )
        .unwrap();
    }
    let report = get_json(&h.app, "/api/system/database/diagnostics").await;
    assert_eq!(report["data"]["foreignKeyViolations"], 2);
    assert_no_path(&report.to_string(), &h.dir);
}
