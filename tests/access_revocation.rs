//! A person's access, session and Designer capability end on the next request
//! after disable, grant removal, a password reset by the owner, or unlinking SSO.
#[path = "common/auth.rs"]
mod auth;

use auth::*;
use axum::http::StatusCode;
use serde_json::{Value, json};

const MEMBER: &str = "member@example.test";
const MEMBER_PASSWORD: &str = "member-password-12";
const AUD: &str = "formalys-parity-aud";

/// Owner, a sales app with one table, and a member with the given app access.
/// Returns the member's id and a real session cookie for the member.
async fn ready_member(label: &str, app_access: Value) -> (Dir, axum::Router, String, i64, String) {
    let dir = Dir::new(label);
    init_local_password(dir.path());
    let app = app(dir.path());
    let owner = login_owner(&app).await;
    for artifact in [
        json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
        json!({"kind":"table","name":"SALES_Customer","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"}]}),
        json!({"kind":"privilege","name":"SALES_All","app":"sales","model":"Custom","layer":"CUS","tablePermissions":[{"table":"SALES_Customer","read":true,"create":true,"update":true,"delete":true}]}),
        json!({"kind":"role","name":"SALES_Role","app":"sales","model":"Custom","layer":"CUS","privileges":["SALES_All"]}),
    ] {
        let made = send(
            &app,
            "POST",
            "/api/designer/artifacts",
            Some(artifact),
            Some(&owner),
            None,
        )
        .await;
        assert_eq!(
            made.status,
            StatusCode::CREATED,
            "{}",
            String::from_utf8_lossy(&made.body)
        );
    }
    let created = send(
        &app,
        "POST",
        "/api/system/security/users",
        Some(json!({
            "email": MEMBER,
            "password": MEMBER_PASSWORD,
            "roles": ["SALES_Role"],
            "appAccess": app_access
        })),
        Some(&owner),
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
    let member = send(
        &app,
        "POST",
        "/api/login",
        Some(json!({"email": MEMBER, "password": MEMBER_PASSWORD})),
        None,
        None,
    )
    .await;
    assert_eq!(member.status, StatusCode::OK);
    let cookie = member.cookie().unwrap();
    (dir, app, owner, id, cookie)
}

fn full_access() -> Value {
    json!([{"appName":"sales","canOpen":true,"canCustomize":true}])
}

/// Before a change: the member reads data, uses the Designer and has the capability.
async fn assert_member_has_access(app: &axum::Router, cookie: &str) {
    let me = send(app, "GET", "/api/me", None, Some(cookie), None).await;
    assert_eq!(me.status, StatusCode::OK);
    assert_eq!(me.json()["capabilities"]["designer"], true);
    let read = send(
        app,
        "GET",
        "/api/data/SALES_Customer",
        None,
        Some(cookie),
        None,
    )
    .await;
    assert_eq!(
        read.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&read.body)
    );
    let design = send(
        app,
        "GET",
        "/api/designer/artifacts",
        None,
        Some(cookie),
        None,
    )
    .await;
    assert_eq!(
        design.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&design.body)
    );
}

#[tokio::test]
async fn disabling_ends_the_session_access_and_designer_on_the_next_request() {
    let (_dir, app, owner, id, cookie) = ready_member("revoke-disable", full_access()).await;
    assert_member_has_access(&app, &cookie).await;
    let disabled = send(
        &app,
        "PATCH",
        &format!("/api/system/security/users/{id}"),
        Some(json!({"enabled": false})),
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(
        disabled.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&disabled.body)
    );
    let me = send(&app, "GET", "/api/me", None, Some(&cookie), None).await;
    assert_eq!(me.status, StatusCode::UNAUTHORIZED);
    let read = send(
        &app,
        "GET",
        "/api/data/SALES_Customer",
        None,
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(read.status, StatusCode::UNAUTHORIZED);
    let design = send(
        &app,
        "GET",
        "/api/designer/artifacts",
        None,
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(design.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn grant_removal_ends_access_and_designer_on_the_next_request() {
    let (_dir, app, owner, id, cookie) = ready_member("revoke-grant", full_access()).await;
    assert_member_has_access(&app, &cookie).await;
    let removed = send(
        &app,
        "PATCH",
        &format!("/api/system/security/users/{id}"),
        Some(json!({"roles": [], "appAccess": []})),
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(
        removed.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&removed.body)
    );
    // The session still signs in, but nothing it held is granted any more.
    let me = send(&app, "GET", "/api/me", None, Some(&cookie), None).await;
    assert_eq!(me.status, StatusCode::OK);
    assert_eq!(me.json()["capabilities"]["designer"], false);
    let read = send(
        &app,
        "GET",
        "/api/data/SALES_Customer",
        None,
        Some(&cookie),
        None,
    )
    .await;
    assert!(
        matches!(read.status, StatusCode::FORBIDDEN | StatusCode::NOT_FOUND),
        "read after grant removal => {}",
        read.status
    );
    let design = send(
        &app,
        "GET",
        "/api/designer/artifacts",
        None,
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(design.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn owner_password_reset_ends_the_session_on_the_next_request() {
    let (_dir, app, owner, id, cookie) = ready_member("revoke-reset", full_access()).await;
    assert_member_has_access(&app, &cookie).await;
    let reset = send(
        &app,
        "POST",
        &format!("/api/system/security/users/{id}/reset-password"),
        Some(json!({"newPassword": "member-new-password-12"})),
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(
        reset.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&reset.body)
    );
    let me = send(&app, "GET", "/api/me", None, Some(&cookie), None).await;
    assert_eq!(me.status, StatusCode::UNAUTHORIZED);
    let read = send(
        &app,
        "GET",
        "/api/data/SALES_Customer",
        None,
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(read.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn unlinking_sso_ends_that_session_and_keeps_the_password_session() {
    let issuer = Loopback::start();
    let dir = Dir::new("revoke-unlink");
    init_local_password(dir.path());
    install_loopback_client(dir.path());
    let app = app(dir.path());
    let owner = login_owner(&app).await;
    enable_access(&app, &owner, &issuer.issuer, AUD).await;
    link_provider(&app, &owner, "access").await;
    let token = issuer.issue(access_claims(&issuer.issuer, AUD, OWNER, "access-owner"));
    let signed_in = send(
        &app,
        "POST",
        "/api/auth/access/session",
        Some(json!({})),
        Some(&owner),
        Some(&token),
    )
    .await;
    assert_eq!(
        signed_in.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&signed_in.body)
    );
    let sso = signed_in.cookie().unwrap();
    let before = send(&app, "GET", "/api/me", None, Some(&sso), Some(&token)).await;
    assert_eq!(before.status, StatusCode::OK);

    // Signing in through SSO replaced the cookie it was given, so keep a
    // separate password session for the checks below.
    let password = login_owner(&app).await;
    let identities = send(
        &app,
        "GET",
        "/api/account/identities",
        None,
        Some(&password),
        None,
    )
    .await;
    let identity = identities.json()["identities"][0]["id"].as_i64().unwrap();
    let unlinked = send(
        &app,
        "DELETE",
        &format!("/api/account/identities/{identity}"),
        None,
        Some(&sso),
        Some(&token),
    )
    .await;
    assert_eq!(
        unlinked.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&unlinked.body)
    );
    // The assertion is still valid: the session itself must be gone.
    let after = send(&app, "GET", "/api/me", None, Some(&sso), Some(&token)).await;
    assert_eq!(after.status, StatusCode::UNAUTHORIZED);
    let password_session = send(&app, "GET", "/api/me", None, Some(&password), None).await;
    assert_eq!(password_session.status, StatusCode::OK);
}

/// A draft made while the person had the grant cannot be saved without it. The
/// token is real and belongs to them, so only the grant check can refuse.
#[tokio::test]
async fn a_saved_draft_needs_the_grant_at_save_time() {
    let (_dir, app, owner, id, cookie) = ready_member("revoke-draft", full_access()).await;
    let draft = send(
        &app,
        "POST",
        "/api/data/SALES_Customer/drafts",
        Some(json!({"name":"Draft"})),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(draft.status, StatusCode::OK);
    let token = draft.json()["token"].as_str().unwrap().to_string();
    let removed = send(
        &app,
        "PATCH",
        &format!("/api/system/security/users/{id}"),
        Some(json!({"roles": [], "appAccess": []})),
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(removed.status, StatusCode::OK);
    let saved = send(
        &app,
        "POST",
        &format!("/api/data/SALES_Customer/drafts/{token}/save"),
        Some(json!({"name":"Draft"})),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(saved.status, StatusCode::NOT_FOUND);
    let rows = send(
        &app,
        "GET",
        "/api/data/SALES_Customer",
        None,
        Some(&owner),
        None,
    )
    .await;
    assert!(!rows.json().to_string().contains("Draft"));
}
