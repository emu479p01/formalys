//! What the Master Admin and other people are told when the Designer refuses a change.
//! The status code is the same for both; only the Master Admin gets the rule.
use axum::body::Body;
use axum::http::{Request, StatusCode};
use formalys::access::Environment;
use formalys::auth::Caller;
use formalys::http::{app, state::*};
use formalys::schema;
use serde_json::{Value, json};
use tower::ServiceExt;

/// The instance owner exists as an enabled account, as on every real instance.
/// The route gate checks the account and the owner row before any handler runs.
const OWNER_SEED: &str =
    "INSERT INTO FW_Account(id, email, display_name) VALUES(1,'owner@example.test','Owner');
     INSERT INTO FW_InstanceOwner(id, account_id) VALUES(1,1);
     INSERT INTO FW_AuthConfig(id, owner_email) VALUES(1,'owner@example.test');";

const ORIGIN: &str = "https://forms.example.test";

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
    dir: std::path::PathBuf,
    app: axum::Router,
}

impl Drop for Harness {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn harness(environment: &str) -> Harness {
    let dir =
        std::env::temp_dir().join(format!("formalys-meta-{:032x}", getrandom::u64().unwrap()));
    std::fs::create_dir(&dir).unwrap();
    let instance = schema::Instance {
        name: "test",
        environment,
        origin: ORIGIN,
    };
    let db = schema::initialize(&dir.join("web.db"), instance, |tx| {
        tx.execute_batch(OWNER_SEED)
    })
    .unwrap();
    let env = match environment {
        "UAT" => Environment::Uat,
        "PROD" => Environment::Prod,
        _ => Environment::Dev,
    };
    let info = InstanceInfo {
        name: "test".into(),
        environment: env,
        origin: ORIGIN.into(),
        state_dir: dir.clone(),
    };
    Harness {
        app: app::build(AppState::new(info, db)),
        dir,
    }
}

async fn send_full(
    app: &axum::Router,
    method: &str,
    path: &str,
    caller: Option<Caller>,
    body: Option<Value>,
    extra: &[(&str, &str)],
) -> (StatusCode, Value, axum::http::HeaderMap) {
    let mut builder = Request::builder()
        .method(method)
        .uri(path)
        .header("host", "forms.example.test");
    if method != "GET" {
        builder = builder
            .header("origin", ORIGIN)
            .header("content-type", "application/json");
    }
    for (key, value) in extra {
        builder = builder.header(*key, *value);
    }
    let request_body = body
        .map(|value| Body::from(value.to_string()))
        .unwrap_or_else(Body::empty);
    let mut request = builder.body(request_body).unwrap();
    if let Some(caller) = caller {
        request.extensions_mut().insert(caller);
    }
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, value, headers)
}

async fn send(
    app: &axum::Router,
    method: &str,
    path: &str,
    caller: Option<Caller>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let (status, value, _) = send_full(app, method, path, caller, body, &[]).await;
    (status, value)
}

fn sales_app() -> Value {
    json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]})
}

fn system_app_artifact() -> Value {
    json!({"kind":"app","name":"system","models":[{"name":"Base","layer":"DEV"}]})
}

/// The Master Admin learns the rule that refused the change, and what to do.
#[tokio::test]
async fn master_admin_outside_dev_is_told_the_environment_rule() {
    let h = harness("UAT");
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(sales_app()),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["code"], "forbidden");
    let message = body["error"].as_str().unwrap();
    assert!(
        message.contains("UAT") && message.contains("DEV"),
        "{message}"
    );
}

/// Everyone else gets the neutral text, with the same status code.
#[tokio::test]
async fn other_people_outside_dev_get_the_neutral_text() {
    let h = harness("UAT");
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(member()),
        Some(sales_app()),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["code"], "forbidden");
    assert_eq!(body["error"], "Access denied");
}

/// The system app is refused for the Master Admin too, and the answer names the rule.
#[tokio::test]
async fn master_admin_is_told_the_system_app_rule() {
    let h = harness("DEV");
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(system_app_artifact()),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["code"], "forbidden");
    let message = body["error"].as_str().unwrap();
    assert!(message.contains("system app"), "{message}");
}

/// Other people get the neutral text for the system app as well.
#[tokio::test]
async fn other_people_get_the_neutral_text_for_the_system_app() {
    let h = harness("DEV");
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(member()),
        Some(system_app_artifact()),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"], "Access denied");
}
