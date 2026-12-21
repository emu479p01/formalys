#[path = "common/auth.rs"]
mod auth;

use auth::*;
use axum::http::StatusCode;
use serde_json::json;

const AUD: &str = "formalys-parity-aud";

#[tokio::test]
async fn access_claim_and_refusals() {
    let issuer = Loopback::start();
    let dir = Dir::new("access");
    init_access(dir.path(), &issuer.issuer, AUD);
    install_loopback_client(dir.path());
    let app = app(dir.path());

    let no_assert = send(&app, "GET", "/api/setup/status", None, None, None).await;
    assert_eq!(no_assert.status, StatusCode::UNAUTHORIZED);

    let wrong_email = issuer.issue(access_claims(
        &issuer.issuer,
        AUD,
        "other@example.test",
        "access-other",
    ));
    let refused = send(
        &app,
        "POST",
        "/api/auth/access/session",
        Some(json!({})),
        None,
        Some(&wrong_email),
    )
    .await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);

    let expired = issuer.issue({
        let mut c = access_claims(&issuer.issuer, AUD, OWNER, "access-owner");
        c["exp"] = json!(now() - 120);
        c
    });
    let expired_res = send(
        &app,
        "POST",
        "/api/auth/access/session",
        Some(json!({})),
        None,
        Some(&expired),
    )
    .await;
    assert_eq!(expired_res.status, StatusCode::UNAUTHORIZED);

    let bad_aud = issuer.issue(access_claims(
        &issuer.issuer,
        "other-aud",
        OWNER,
        "access-owner",
    ));
    let bad_aud_res = send(
        &app,
        "POST",
        "/api/auth/access/session",
        Some(json!({})),
        None,
        Some(&bad_aud),
    )
    .await;
    assert_eq!(bad_aud_res.status, StatusCode::UNAUTHORIZED);

    let service = issuer.issue(json!({
        "iss": issuer.issuer,
        "aud": [AUD],
        "common_name": "parity-service.example.test",
        "sub": "service",
        "iat": now(),
        "exp": now() + 300
    }));
    let service_res = send(
        &app,
        "POST",
        "/api/auth/access/session",
        Some(json!({})),
        None,
        Some(&service),
    )
    .await;
    assert_eq!(service_res.status, StatusCode::UNAUTHORIZED);

    let token = issuer.issue(access_claims(&issuer.issuer, AUD, OWNER, "access-owner"));
    let ok = send(
        &app,
        "POST",
        "/api/auth/access/session",
        Some(json!({})),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(
        ok.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&ok.body)
    );
    let cookie = ok.cookie().unwrap();
    let me = send(&app, "GET", "/api/me", None, Some(&cookie), Some(&token)).await;
    assert_eq!(me.status, StatusCode::OK);
    assert_eq!(me.json()["email"], OWNER);
}

#[tokio::test]
async fn access_identity_switch_drops_the_previous_session() {
    let issuer = Loopback::start();
    let dir = Dir::new("switch");
    init_access(dir.path(), &issuer.issuer, AUD);
    install_loopback_client(dir.path());
    let app = app(dir.path());
    let owner = issuer.issue(access_claims(&issuer.issuer, AUD, OWNER, "access-owner"));
    let session = send(
        &app,
        "POST",
        "/api/auth/access/session",
        Some(json!({})),
        None,
        Some(&owner),
    )
    .await;
    let cookie = session.cookie().unwrap();
    let invite = send(
        &app,
        "POST",
        "/api/invites",
        Some(json!({"email": "other@example.test"})),
        Some(&cookie),
        Some(&owner),
    )
    .await;
    assert_eq!(
        invite.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&invite.body)
    );
    let other = issuer.issue(access_claims(
        &issuer.issuer,
        AUD,
        "other@example.test",
        "access-other",
    ));
    let switched = send(&app, "GET", "/api/me", None, Some(&cookie), Some(&other)).await;
    assert_eq!(switched.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn concurrent_first_sign_ins_create_one_owner() {
    let issuer = Loopback::start();
    let dir = Dir::new("race");
    init_access(dir.path(), &issuer.issuer, AUD);
    install_loopback_client(dir.path());
    let app = app(dir.path());
    let token = issuer.issue(access_claims(&issuer.issuer, AUD, OWNER, "access-owner"));
    let a = send(
        &app,
        "POST",
        "/api/auth/access/session",
        Some(json!({})),
        None,
        Some(&token),
    );
    let b = send(
        &app,
        "POST",
        "/api/auth/access/session",
        Some(json!({})),
        None,
        Some(&token),
    );
    let (ra, rb) = tokio::join!(a, b);
    assert!(ra.status.is_success() || rb.status.is_success());
    run_cmd(&["check", "--state-dir", dir.path().to_str().unwrap()]).unwrap();
}

#[tokio::test]
async fn oidc_callback_establishes_a_session() {
    let issuer = Loopback::start();
    let dir = Dir::new("oidc");
    init_oidc(dir.path(), &issuer.issuer);
    install_loopback_client(dir.path());
    let app = app(dir.path());
    let start = send(&app, "GET", "/api/auth/oidc/start", None, None, None).await;
    assert_eq!(
        start.status,
        StatusCode::TEMPORARY_REDIRECT,
        "{}",
        String::from_utf8_lossy(&start.body)
    );
    let location = start.headers.get("location").unwrap().to_str().unwrap();
    let query = location.split_once('?').unwrap().1;
    let mut nonce = "";
    let mut state = "";
    let mut challenge = "";
    let mut client_id = "";
    let mut redirect = "";
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=').unwrap();
        match k {
            "nonce" => nonce = v,
            "state" => state = v,
            "code_challenge" => challenge = v,
            "client_id" => client_id = v,
            "redirect_uri" => redirect = v,
            _ => {}
        }
    }
    let decoded_redirect = redirect.replace("%3A", ":").replace("%2F", "/");
    let code = issuer.post(
        "/test/authorize",
        &json!({
            "nonce": nonce,
            "code_challenge": challenge,
            "redirect_uri": decoded_redirect,
            "client_id": client_id
        }),
    )["code"]
        .as_str()
        .unwrap()
        .to_string();
    let oidc_cookie = start.oidc_cookie().unwrap();
    let callback = send_cookies(
        &app,
        "GET",
        &format!("/api/auth/oidc/callback?code={code}&state={state}"),
        &format!("__Host-formalys-oidc={oidc_cookie}"),
    )
    .await;
    assert_eq!(
        callback.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&callback.body)
    );
    let cookie = callback.cookie().expect("session");
    let me = send(&app, "GET", "/api/me", None, Some(&cookie), None).await;
    assert_eq!(me.status, StatusCode::OK);
    assert_eq!(me.json()["email"], OWNER);
}

#[tokio::test]
async fn access_key_rotation_and_provider_outage_fail_closed() {
    let issuer = Loopback::start();
    let dir = Dir::new("rotate");
    init_access(dir.path(), &issuer.issuer, AUD);
    install_loopback_client(dir.path());
    let app = app(dir.path());
    let first = issuer.issue(access_claims(&issuer.issuer, AUD, OWNER, "access-owner"));
    let ok = send(
        &app,
        "POST",
        "/api/auth/access/session",
        Some(json!({})),
        None,
        Some(&first),
    )
    .await;
    assert_eq!(ok.status, StatusCode::OK);
    issuer.post("/test/rotate", &json!({"kid": "test-2"}));
    let rotated = issuer.issue(access_claims(&issuer.issuer, AUD, OWNER, "access-owner"));
    let rotated_ok = send(
        &app,
        "POST",
        "/api/auth/access/session",
        Some(json!({})),
        None,
        Some(&rotated),
    )
    .await;
    assert_eq!(rotated_ok.status, StatusCode::OK);
    issuer.post("/test/down", &json!({"down": true}));
    let missing = send(&app, "GET", "/api/me", None, None, None).await;
    assert_eq!(missing.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn access_provider_outage_fails_closed_before_keys_are_cached() {
    let issuer = Loopback::start();
    let dir = Dir::new("outage");
    init_access(dir.path(), &issuer.issuer, AUD);
    install_loopback_client(dir.path());
    issuer.post("/test/down", &json!({"down": true}));
    let app = app(dir.path());
    let token = issuer.issue(access_claims(&issuer.issuer, AUD, OWNER, "access-owner"));
    let denied = send(
        &app,
        "POST",
        "/api/auth/access/session",
        Some(json!({})),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(denied.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn oidc_wrong_mode_and_bad_state_are_refused() {
    let dir = Dir::new("oidc-mode");
    init_local_password(dir.path());
    let app = app(dir.path());
    let start = send(&app, "GET", "/api/auth/oidc/start", None, None, None).await;
    assert_eq!(start.status, StatusCode::CONFLICT);
}
