#![allow(dead_code)]
//! Shared fixtures for script, function and integration tests. The owner and
//! members sign in through the real login route, and artifacts are published
//! through the Designer API, as on a running instance.
use super::auth::*;

use axum::http::StatusCode;
use serde_json::{Value, json};

pub const MEMBER_PASSWORD: &str = "member-password-12";

/// Owner, the sales app with one table, and a role that can read and write it.
pub async fn owner_site(label: &str) -> (Dir, axum::Router, String) {
    let dir = Dir::new(label);
    init_local_password(dir.path());
    let app = app(dir.path());
    let owner = login_owner(&app).await;
    for artifact in base_artifacts() {
        publish(&app, &owner, artifact).await;
    }
    (dir, app, owner)
}

pub fn base_artifacts() -> Vec<Value> {
    vec![
        json!({"kind":"app","name":"sales","models":[{"name":"Base","layer":"DEV"},{"name":"Custom","layer":"CUS"}]}),
        json!({"kind":"table","name":"SALES_Customer","app":"sales","model":"Base","layer":"DEV",
            "fields":[{"name":"name","type":"string","mandatory":true},
                      {"name":"creditMax","type":"real","default":0},
                      {"name":"secret","type":"string","encrypted":true}]}),
        json!({"kind":"privilege","name":"SALES_All","app":"sales","model":"Base","layer":"DEV",
            "tablePermissions":[{"table":"SALES_Customer","read":true,"create":true,"update":true,"delete":true}]}),
        json!({"kind":"role","name":"SALES_Role","app":"sales","model":"Base","layer":"DEV",
            "privileges":["SALES_All"]}),
    ]
}

/// Publishes one artifact as the owner and expects it to be created.
pub async fn publish(app: &axum::Router, owner: &str, artifact: Value) -> Value {
    let made = send(
        app,
        "POST",
        "/api/designer/artifacts",
        Some(artifact),
        Some(owner),
        None,
    )
    .await;
    assert_eq!(
        made.status,
        StatusCode::CREATED,
        "{}",
        String::from_utf8_lossy(&made.body)
    );
    made.json()
}

/// Creates an account with the given roles and app access, then signs it in.
/// Returns the account id and a real session cookie.
pub async fn member(
    app: &axum::Router,
    owner: &str,
    email: &str,
    roles: &[&str],
    app_access: Value,
) -> (i64, String) {
    let created = send(
        app,
        "POST",
        "/api/system/security/users",
        Some(json!({
            "email": email,
            "password": MEMBER_PASSWORD,
            "roles": roles,
            "appAccess": app_access
        })),
        Some(owner),
        None,
    )
    .await;
    assert_eq!(
        created.status,
        StatusCode::CREATED,
        "{}",
        String::from_utf8_lossy(&created.body)
    );
    let id = created.json()["id"].as_i64().unwrap();
    let login = send(
        app,
        "POST",
        "/api/login",
        Some(json!({"email": email, "password": MEMBER_PASSWORD})),
        None,
        None,
    )
    .await;
    assert_eq!(login.status, StatusCode::OK);
    (id, login.cookie().expect("member session"))
}

pub fn open_access() -> Value {
    json!([{"appName":"sales","canOpen":true,"canCustomize":false}])
}

pub async fn call(app: &axum::Router, cookie: &str, name: &str, args: Value) -> Reply {
    send(
        app,
        "POST",
        &format!("/api/action/{name}"),
        Some(args),
        Some(cookie),
        None,
    )
    .await
}

pub async fn record(app: &axum::Router, cookie: &str, table: &str, body: Value) -> Reply {
    send(
        app,
        "POST",
        &format!("/api/data/{table}"),
        Some(body),
        Some(cookie),
        None,
    )
    .await
}

/// Cargo builds the server binary, which the script worker runs as, before
/// any test that publishes script code.
pub const WORKER_BINARY: &str = env!("CARGO_BIN_EXE_formalys-web");
