#[path = "common/auth.rs"]
mod auth;

use auth::*;
use axum::http::StatusCode;
use serde_json::json;

#[tokio::test]
async fn owner_transfer_and_host_recovery_end_sessions() {
    let dir = Dir::new("transfer");
    init_local_password(dir.path());
    let app = app(dir.path());
    let login = send(
        &app,
        "POST",
        "/api/login",
        Some(json!({"email": OWNER, "password": PASSWORD})),
        None,
        None,
    )
    .await;
    let owner_cookie = login.cookie().unwrap();
    let invite = send(
        &app,
        "POST",
        "/api/invites",
        Some(json!({"email": "peer@example.test"})),
        Some(&owner_cookie),
        None,
    )
    .await;
    assert_eq!(
        invite.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&invite.body)
    );
    let token = invite.json()["token"].as_str().unwrap().to_string();
    let accepted = send(
        &app,
        "POST",
        "/api/invites/accept",
        Some(json!({"token": token, "email": "peer@example.test", "password": "peer-password-12"})),
        None,
        None,
    )
    .await;
    assert_eq!(
        accepted.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&accepted.body)
    );
    let transfer = send(
        &app,
        "POST",
        "/api/owner/transfer",
        Some(json!({"email": "peer@example.test"})),
        Some(&owner_cookie),
        None,
    )
    .await;
    assert_eq!(
        transfer.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&transfer.body)
    );
    let stale = send(&app, "GET", "/api/me", None, Some(&owner_cookie), None).await;
    assert_eq!(stale.status, StatusCode::UNAUTHORIZED);
    let recipient_ended = send(
        &app,
        "GET",
        "/api/me",
        None,
        Some(&accepted.cookie().unwrap()),
        None,
    )
    .await;
    assert_eq!(recipient_ended.status, StatusCode::UNAUTHORIZED);
    assert!(transfer.cleared_session());

    let recovered = run_cmd(&[
        "recover-owner",
        "--state-dir",
        dir.path().to_str().unwrap(),
        "--owner-email",
        OWNER,
    ]);
    recovered.unwrap();
    let login = send(
        &app,
        "POST",
        "/api/login",
        Some(json!({"email": OWNER, "password": PASSWORD})),
        None,
        None,
    )
    .await;
    assert_eq!(
        login.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&login.body)
    );
    let me = send(
        &app,
        "GET",
        "/api/me",
        None,
        Some(&login.cookie().unwrap()),
        None,
    )
    .await;
    assert_eq!(me.json()["isMasterAdmin"], true);
}

#[tokio::test]
async fn transfer_requires_fresh_password_sign_in() {
    let dir = Dir::new("reauth");
    init_local_password(dir.path());
    let app = app(dir.path());
    let owner_cookie = login_owner(&app).await;
    let invite = send(
        &app,
        "POST",
        "/api/invites",
        Some(json!({"email": "peer@example.test"})),
        Some(&owner_cookie),
        None,
    )
    .await;
    let token = invite.json()["token"].as_str().unwrap().to_string();
    send(
        &app,
        "POST",
        "/api/invites/accept",
        Some(json!({"token": token, "email": "peer@example.test", "password": "peer-password-12"})),
        None,
        None,
    )
    .await;
    let db = dir.path().join("web.db");
    let status = std::process::Command::new("python3")
        .args([
            "-c",
            "import sqlite3,sys; c=sqlite3.connect(sys.argv[1]); c.execute('update FW_Session set signed_in_at=1'); c.commit()",
            db.to_str().unwrap(),
        ])
        .status()
        .unwrap();
    assert!(status.success());
    let stale = send(
        &app,
        "POST",
        "/api/owner/transfer",
        Some(json!({"email": "peer@example.test"})),
        Some(&owner_cookie),
        None,
    )
    .await;
    assert_eq!(stale.status, StatusCode::FORBIDDEN);
    assert_eq!(stale.json()["code"], "reauth_required");
}

#[tokio::test]
async fn recover_owner_refuses_while_the_lock_is_held() {
    let dir = Dir::new("recover-lock");
    init_local_password(dir.path());
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(dir.path().join("instance.lock"))
        .unwrap();
    lock.try_lock().unwrap();
    let err = run_cmd(&[
        "recover-owner",
        "--state-dir",
        dir.path().to_str().unwrap(),
        "--owner-email",
        OWNER,
    ])
    .unwrap_err();
    assert!(err.contains("stopped"), "{err}");
    drop(lock);
}

#[tokio::test]
async fn recover_owner_clears_lockout_and_can_set_a_password() {
    let dir = Dir::new("recover-lockout");
    init_local_password(dir.path());
    let app = app(dir.path());
    for _ in 0..5 {
        send(
            &app,
            "POST",
            "/api/login",
            Some(json!({"email": OWNER, "password": "wrong-password-value"})),
            None,
            None,
        )
        .await;
    }
    let pw = dir.path().with_extension("recover-password");
    write_secret(&pw, "recovered-password-1");
    run_cmd(&[
        "recover-owner",
        "--state-dir",
        dir.path().to_str().unwrap(),
        "--owner-email",
        OWNER,
        "--password-file",
        pw.to_str().unwrap(),
    ])
    .unwrap();
    let login = send(
        &app,
        "POST",
        "/api/login",
        Some(json!({"email": OWNER, "password": "recovered-password-1"})),
        None,
        None,
    )
    .await;
    assert_eq!(
        login.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&login.body)
    );
}

#[tokio::test]
async fn non_owner_cannot_invite_or_transfer() {
    let dir = Dir::new("deny-owner");
    init_local_password(dir.path());
    let app = app(dir.path());
    let login = send(
        &app,
        "POST",
        "/api/login",
        Some(json!({"email": OWNER, "password": PASSWORD})),
        None,
        None,
    )
    .await;
    let owner_cookie = login.cookie().unwrap();
    let invite = send(
        &app,
        "POST",
        "/api/invites",
        Some(json!({"email": "peer@example.test"})),
        Some(&owner_cookie),
        None,
    )
    .await;
    let token = invite.json()["token"].as_str().unwrap().to_string();
    let accepted = send(
        &app,
        "POST",
        "/api/invites/accept",
        Some(json!({"token": token, "email": "peer@example.test", "password": "peer-password-12"})),
        None,
        None,
    )
    .await;
    let peer = accepted.cookie().unwrap();
    let denied_invite = send(
        &app,
        "POST",
        "/api/invites",
        Some(json!({"email": "third@example.test"})),
        Some(&peer),
        None,
    )
    .await;
    assert_eq!(denied_invite.status, StatusCode::FORBIDDEN);
    let denied_transfer = send(
        &app,
        "POST",
        "/api/owner/transfer",
        Some(json!({"email": OWNER})),
        Some(&peer),
        None,
    )
    .await;
    assert_eq!(denied_transfer.status, StatusCode::FORBIDDEN);
}
