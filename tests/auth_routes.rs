#[path = "common/auth.rs"]
mod auth;

use auth::*;
use axum::http::StatusCode;
use serde_json::json;

async fn unauthenticated(
    app: &axum::Router,
    method: &str,
    path: &str,
    body: Option<serde_json::Value>,
) {
    let reply = send(app, method, path, body, None, None).await;
    assert!(
        reply.status == StatusCode::UNAUTHORIZED || reply.status == StatusCode::FORBIDDEN,
        "{method} {path} => {} {}",
        reply.status,
        String::from_utf8_lossy(&reply.body)
    );
}

#[tokio::test]
async fn protected_routes_deny_anonymous_callers() {
    let dir = Dir::new("deny");
    init_local_password(dir.path());
    let app = app(dir.path());
    unauthenticated(&app, "GET", "/api/me", None).await;
    unauthenticated(
        &app,
        "PATCH",
        "/api/me/locale",
        Some(json!({"locale": "en"})),
    )
    .await;
    unauthenticated(
        &app,
        "POST",
        "/api/invites",
        Some(json!({"email": "peer@example.test"})),
    )
    .await;
    unauthenticated(
        &app,
        "POST",
        "/api/owner/transfer",
        Some(json!({"email": "peer@example.test"})),
    )
    .await;
    let bad_invite = send(
        &app,
        "POST",
        "/api/invites/accept",
        Some(
            json!({"token": "nope", "email": "peer@example.test", "password": "peer-password-12"}),
        ),
        None,
        None,
    )
    .await;
    assert_eq!(bad_invite.status, StatusCode::FORBIDDEN);
    let access = send(
        &app,
        "POST",
        "/api/auth/access/session",
        Some(json!({})),
        None,
        None,
    )
    .await;
    assert_eq!(access.status, StatusCode::CONFLICT);
    let oidc = send(
        &app,
        "GET",
        "/api/auth/oidc/callback?code=x&state=y",
        None,
        None,
        None,
    )
    .await;
    assert_eq!(oidc.status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn public_context_and_health_need_no_session() {
    let dir = Dir::new("public");
    init_local_password(dir.path());
    let app = app(dir.path());
    let context = send(&app, "GET", "/api/context", None, None, None).await;
    assert_eq!(context.status, StatusCode::OK);
    assert!(context.json().get("email").is_none());
    let health = send(&app, "GET", "/api/health", None, None, None).await;
    assert_eq!(health.status, StatusCode::OK);
}

#[tokio::test]
async fn access_mode_denies_local_password_routes() {
    let issuer = Loopback::start();
    let dir = Dir::new("no-fallback");
    init_access(dir.path(), &issuer.issuer, "formalys-parity-aud");
    install_loopback_client(dir.path());
    let app = app(dir.path());
    let token = issuer.issue(access_claims(
        &issuer.issuer,
        "formalys-parity-aud",
        OWNER,
        "access-owner",
    ));
    let login = send(
        &app,
        "POST",
        "/api/login",
        Some(json!({"email": OWNER, "password": PASSWORD})),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(login.status, StatusCode::CONFLICT);
    let setup = send(
        &app,
        "POST",
        "/api/setup/complete",
        Some(json!({"code": "AAAAA-BBBBB", "email": OWNER, "password": PASSWORD})),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(setup.status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn logout_requires_deliberate_sign_in_afterwards() {
    let dir = Dir::new("logout");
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
    let cookie = login.cookie().unwrap();
    let out = send(
        &app,
        "POST",
        "/api/logout",
        Some(json!({})),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(out.status, StatusCode::OK);
    let me = send(&app, "GET", "/api/me", None, Some(&cookie), None).await;
    assert_eq!(me.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn anonymous_logout_clears_the_cookie_without_a_session() {
    let dir = Dir::new("logout-anon");
    init_local_password(dir.path());
    let app = app(dir.path());
    let out = send(&app, "POST", "/api/logout", Some(json!({})), None, None).await;
    assert_eq!(out.status, StatusCode::OK);
}
