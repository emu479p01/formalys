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

    run_cmd(&[
        "recover-owner",
        "--state-dir",
        dir.path().to_str().unwrap(),
        "--owner-email",
        OWNER,
    ])
    .unwrap();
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
