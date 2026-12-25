//! Shared harness for the chat tests: a DEV instance, four people, and the fake model.
#![allow(dead_code)]
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use formalys::{
    access::Environment,
    auth::{
        cookie::SESSION_COOKIE,
        store::{self, SessionVia},
    },
    http::{
        app,
        state::{AppState, InstanceInfo},
    },
    schema,
};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::Once,
    time::{Duration, Instant},
};
use tower::ServiceExt;

pub const ORIGIN: &str = "https://forms.example.test";
pub const OWNER: usize = 1;
pub const AUTHOR: usize = 2;
pub const OTHER: usize = 3;
pub const VIEWER: usize = 4;
pub const FAKE: &str = "http://127.0.0.1/fake";

/// Synthetic key: the fake model never sends it anywhere.
pub const KEY: &str = "sk-test-synthetic-0000";

pub struct Harness {
    pub app: Router,
    pub dir: PathBuf,
    pub sessions: Vec<String>,
}

impl Drop for Harness {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub fn fake_env() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe { std::env::set_var("FORMALYS_TEST_AI", "1") });
}

pub fn new_dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("formalys-chat-{}", getrandom::u64().unwrap()));
    std::fs::create_dir(&dir).unwrap();
    dir
}

impl Harness {
    pub fn new() -> Self {
        Self::new_in(Environment::Dev)
    }

    /// The same instance in another environment. Chat must refuse there.
    pub fn new_in(environment: Environment) -> Self {
        fake_env();
        let dir = new_dir();
        let db = schema::initialize(
            &dir.join("web.db"),
            schema::Instance { name: "test", environment: Environment::Dev.as_str(), origin: ORIGIN },
            |tx| {
                tx.execute_batch(
                    "INSERT INTO FW_Account(id,email,display_name) VALUES
                        (1,'owner@example.test','Owner'),(2,'author@example.test','Author'),
                        (3,'other@example.test','Other'),(4,'viewer@example.test','Viewer');
                     INSERT INTO FW_InstanceOwner VALUES(1,1);
                     INSERT INTO FW_AuthConfig(id,owner_email) VALUES(1,'owner@example.test');
                     INSERT INTO FW_AppAccess(account_id,app,can_open,can_customize) VALUES
                        (2,'sales',0,1),(3,'stock',0,1),(4,'sales',1,0);",
                )?;
                for app in ["sales", "stock"] {
                    let manifest = json!({"kind":"app","name":app,"models":[{"name":"Base","layer":"DEV"}]});
                    tx.execute(
                        "INSERT INTO FW_Artifact(kind,name,app,model,json) VALUES('app',?1,'','',?2)",
                        params![app, manifest.to_string()],
                    )?;
                }
                Ok(())
            },
        )
        .unwrap();
        let sessions = (1..=4)
            .map(|id| {
                store::create_session(&db, id, SessionVia::Password, None, None, None).unwrap()
            })
            .collect();
        let state = AppState::new(
            InstanceInfo {
                name: "test".into(),
                environment,
                origin: ORIGIN.into(),
                state_dir: dir.clone(),
            },
            db,
        );
        Self {
            app: app::build(state),
            dir,
            sessions,
        }
    }

    /// Opens the database file directly, for checks and for setting up rows.
    pub fn db(&self) -> Connection {
        Connection::open(self.dir.join("web.db")).unwrap()
    }

    /// A fresh app state on the same directory, as after a restart.
    pub fn restart(&mut self) {
        let db = self.db();
        let state = AppState::new(
            InstanceInfo {
                name: "test".into(),
                environment: Environment::Dev,
                origin: ORIGIN.into(),
                state_dir: self.dir.clone(),
            },
            db,
        );
        self.app = app::build(state);
    }

    pub async fn call(
        &self,
        method: &str,
        path: &str,
        user: Option<usize>,
        body: Value,
    ) -> (StatusCode, Value) {
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header("host", "forms.example.test")
            .header("content-type", "application/json");
        request = request.header("origin", ORIGIN);
        if let Some(user) = user {
            request = request.header(
                "cookie",
                format!("{SESSION_COOKIE}={}", self.sessions[user - 1]),
            );
        }
        let payload = if method == "GET" {
            Body::empty()
        } else {
            Body::from(body.to_string())
        };
        let response = self
            .app
            .clone()
            .oneshot(request.body(payload).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 4_000_000).await.unwrap();
        (
            status,
            serde_json::from_slice(&bytes)
                .unwrap_or_else(|_| json!(String::from_utf8_lossy(&bytes))),
        )
    }

    /// An org connection to the fake model, enabled, created by the owner.
    pub async fn fake_connection(&self) -> i64 {
        let (status, body) = self
            .call(
                "POST",
                "/api/ai/connections",
                Some(OWNER),
                json!({"scope":"organization","provider":"openai_compatible","name":"Fake",
                       "model":"fake-1","baseUrl":FAKE,"secret":KEY,"enabled":true}),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        body["id"].as_i64().unwrap()
    }

    pub async fn consent(&self, user: usize, connection: i64) {
        let revision: String = self
            .db()
            .query_row(
                "SELECT revision FROM FW_AiDestination WHERE connection_id=?",
                [connection],
                |row| row.get(0),
            )
            .unwrap();
        let (status, body) = self
            .call(
                "POST",
                &format!("/api/ai/connections/{connection}/consent"),
                Some(user),
                json!({"accept":true,"destinationRevision":revision}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    pub async fn conversation(&self, user: usize, app: &str, connection: i64) -> i64 {
        let (status, body) = self
            .call(
                "POST",
                "/api/ai/conversations",
                Some(user),
                json!({"app":app,"connectionId":connection}),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        body["id"].as_i64().unwrap()
    }

    /// Sends a message and returns the run id; the response must be accepted.
    pub async fn send(&self, user: usize, conversation: i64, text: &str) -> i64 {
        let (status, body) = self
            .call(
                "POST",
                &format!("/api/ai/conversations/{conversation}/messages"),
                Some(user),
                json!({"text":text}),
            )
            .await;
        assert_eq!(status, StatusCode::ACCEPTED, "{body}");
        body["runId"].as_i64().unwrap()
    }

    /// Waits until the run ends, then returns the run's last poll body.
    pub async fn until_ended(&self, user: usize, run: i64) -> Value {
        let started = Instant::now();
        loop {
            let (status, body) = self
                .call(
                    "GET",
                    &format!("/api/ai/runs/{run}?after=0&wait=1"),
                    Some(user),
                    Value::Null,
                )
                .await;
            assert_eq!(status, StatusCode::OK, "{body}");
            if body["status"] != "running" {
                return body;
            }
            assert!(
                started.elapsed() < Duration::from_secs(30),
                "run did not end: {body}"
            );
        }
    }

    /// The run's row once it is no longer running, or the last seen one after ten seconds.
    /// Async, so the runtime keeps running the run's own tasks meanwhile.
    pub async fn wait_row(&self, run: i64) -> (String, Option<String>) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let row = self.run_row(run);
            if row.0 != "running" || Instant::now() >= deadline {
                return row;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    pub fn run_row(&self, run: i64) -> (String, Option<String>) {
        self.db()
            .query_row(
                "SELECT status, reason FROM FW_AiRun WHERE id=?",
                [run],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
    }

    pub fn audit_count(&self, operation: &str, outcome: &str) -> i64 {
        self.db()
            .query_row(
                "SELECT count(*) FROM FW_Audit WHERE operation=?1 AND outcome=?2",
                params![operation, outcome],
                |row| row.get(0),
            )
            .unwrap()
    }
}
