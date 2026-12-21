#[path = "common/auth.rs"]
mod auth;

use auth::*;
use axum::http::StatusCode;
use serde_json::json;

#[tokio::test]
async fn local_password_owner_signs_in_and_setup_is_closed() {
    let dir = Dir::new("local-login");
    init_local_password(dir.path());
    let app = app(dir.path());
    let status = send(&app, "GET", "/api/setup/status", None, None, None).await;
    assert_eq!(status.status, StatusCode::OK);
    assert_eq!(status.json()["signIn"]["password"], true);
    assert_eq!(status.json()["signIn"]["access"], false);
    assert_eq!(status.json()["required"], false);
    assert!(status.json().get("mode").is_none());
    let denied = send(
        &app,
        "POST",
        "/api/login",
        Some(json!({"email": OWNER, "password": "wrong-password-value"})),
        None,
        None,
    )
    .await;
    assert_eq!(denied.status, StatusCode::UNAUTHORIZED);
    let ok = send(
        &app,
        "POST",
        "/api/login",
        Some(json!({"email": OWNER, "password": PASSWORD})),
        None,
        None,
    )
    .await;
    assert_eq!(ok.status, StatusCode::OK);
    let cookie = ok.cookie().expect("session cookie");
    let me = send(&app, "GET", "/api/me", None, Some(&cookie), None).await;
    assert_eq!(me.status, StatusCode::OK);
    assert_eq!(me.json()["email"], OWNER);
    assert_eq!(me.json()["isMasterAdmin"], true);
}

#[tokio::test]
async fn setup_code_is_one_time_and_guesses_fail() {
    let dir = Dir::new("setup-code");
    let code = init_local_code(dir.path());
    assert!(!code.is_empty());
    let app = app(dir.path());
    let status = send(&app, "GET", "/api/setup/status", None, None, None).await;
    assert_eq!(status.json()["required"], true);
    let guessed = send(
        &app,
        "POST",
        "/api/setup/complete",
        Some(json!({"code": "AAAAA-BBBBB", "email": OWNER, "password": PASSWORD})),
        None,
        None,
    )
    .await;
    assert_eq!(guessed.status, StatusCode::FORBIDDEN);
    let done = send(
        &app,
        "POST",
        "/api/setup/complete",
        Some(json!({"code": code, "email": OWNER, "password": PASSWORD})),
        None,
        None,
    )
    .await;
    assert_eq!(
        done.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&done.body)
    );
    let reuse = send(
        &app,
        "POST",
        "/api/setup/complete",
        Some(json!({"code": code, "email": OWNER, "password": PASSWORD})),
        None,
        None,
    )
    .await;
    assert_eq!(reuse.status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn lockout_survives_restart() {
    let dir = Dir::new("lockout");
    init_local_password(dir.path());
    {
        let app = app(dir.path());
        for _ in 0..5 {
            let denied = send(
                &app,
                "POST",
                "/api/login",
                Some(json!({"email": OWNER, "password": "wrong-password-value"})),
                None,
                None,
            )
            .await;
            assert_eq!(denied.status, StatusCode::UNAUTHORIZED);
        }
    }
    let app = app(dir.path());
    let locked = send(
        &app,
        "POST",
        "/api/login",
        Some(json!({"email": OWNER, "password": PASSWORD})),
        None,
        None,
    )
    .await;
    assert_eq!(locked.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn expired_setup_code_is_rejected() {
    let dir = Dir::new("expired-code");
    let code = init_local_code(dir.path());
    let db = dir.path().join("web.db");
    let status = std::process::Command::new("python3")
        .args([
            "-c",
            "import sqlite3,sys; c=sqlite3.connect(sys.argv[1]); c.execute('update FW_PendingSetup set setup_expires_at=1'); c.commit()",
            db.to_str().unwrap(),
        ])
        .status()
        .unwrap();
    assert!(status.success());
    let app = app(dir.path());
    let expired = send(
        &app,
        "POST",
        "/api/setup/complete",
        Some(json!({"code": code, "email": OWNER, "password": PASSWORD})),
        None,
        None,
    )
    .await;
    assert_eq!(expired.status, StatusCode::GONE);
}

#[tokio::test]
async fn key_login_is_rejected() {
    let dir = Dir::new("key-login");
    init_local_password(dir.path());
    let app = app(dir.path());
    let denied = send(
        &app,
        "POST",
        "/api/login",
        Some(json!({"key": "legacy-access-key"})),
        None,
        None,
    )
    .await;
    assert_eq!(denied.status, StatusCode::UNAUTHORIZED);
}
