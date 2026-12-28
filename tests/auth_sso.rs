#[path = "common/auth.rs"]
mod auth;

use auth::*;
use axum::http::StatusCode;
use serde_json::json;

const AUD: &str = "formalys-parity-aud";

async fn ready_access(label: &str) -> (Loopback, Dir, axum::Router, String) {
    let issuer = Loopback::start();
    let dir = Dir::new(label);
    init_local_password(dir.path());
    install_loopback_client(dir.path());
    let app = app(dir.path());
    let cookie = login_owner(&app).await;
    enable_access(&app, &cookie, &issuer.issuer, AUD).await;
    (issuer, dir, app, cookie)
}

#[tokio::test]
async fn sso_off_refuses_provider_routes_and_ignores_assertion() {
    let issuer = Loopback::start();
    let dir = Dir::new("sso-off");
    init_local_password(dir.path());
    install_loopback_client(dir.path());
    let app = app(dir.path());
    let token = issuer.issue(access_claims(&issuer.issuer, AUD, OWNER, "access-owner"));
    let status = send(&app, "GET", "/api/setup/status", None, None, Some(&token)).await;
    assert_eq!(status.status, StatusCode::OK);
    assert_eq!(status.json()["signIn"]["access"], false);
    let access = send(
        &app,
        "POST",
        "/api/auth/access/session",
        Some(json!({})),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(access.status, StatusCode::CONFLICT);
    let oidc = send(&app, "GET", "/api/auth/oidc/start", None, None, None).await;
    assert_eq!(oidc.status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn unlinked_access_identity_asks_for_password_without_account_disclosure() {
    let (issuer, _dir, app, cookie) = ready_access("unlinked").await;
    let token = issuer.issue(access_claims(&issuer.issuer, AUD, OWNER, "access-owner"));
    let refused = send(
        &app,
        "POST",
        "/api/auth/access/session",
        Some(json!({})),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    assert_eq!(refused.json()["code"], "sso_unlinked");
    let other = issuer.issue(access_claims(
        &issuer.issuer,
        AUD,
        "nobody@example.test",
        "access-nobody",
    ));
    let refused_other = send(
        &app,
        "POST",
        "/api/auth/access/session",
        Some(json!({})),
        None,
        Some(&other),
    )
    .await;
    assert_eq!(refused_other.status, StatusCode::FORBIDDEN);
    assert_eq!(refused_other.json()["code"], refused.json()["code"]);
    assert_eq!(refused_other.json()["error"], refused.json()["error"]);
    let _ = cookie;
}

#[tokio::test]
async fn linked_access_signs_in_and_email_change_keeps_the_subject() {
    let (issuer, _dir, app, cookie) = ready_access("linked").await;
    link_provider(&app, &cookie, "access").await;
    let token = issuer.issue(access_claims(&issuer.issuer, AUD, OWNER, "access-owner"));
    let linked = send(
        &app,
        "POST",
        "/api/auth/access/session",
        Some(json!({})),
        Some(&cookie),
        Some(&token),
    )
    .await;
    assert_eq!(
        linked.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&linked.body)
    );
    let session = linked.cookie().unwrap();
    let me = send(&app, "GET", "/api/me", None, Some(&session), Some(&token)).await;
    assert_eq!(me.status, StatusCode::OK);
    let changed = issuer.issue(access_claims(
        &issuer.issuer,
        AUD,
        "renamed@example.test",
        "access-owner",
    ));
    let again = send(
        &app,
        "POST",
        "/api/auth/access/session",
        Some(json!({})),
        None,
        Some(&changed),
    )
    .await;
    assert_eq!(
        again.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&again.body)
    );
    let next = again.cookie().unwrap();
    let me = send(&app, "GET", "/api/me", None, Some(&next), Some(&changed)).await;
    assert_eq!(me.status, StatusCode::OK);
}

#[tokio::test]
async fn access_refusals_cover_issuer_audience_signature_service_nbf_and_kid() {
    let (issuer, _dir, app, cookie) = ready_access("negatives").await;
    link_provider(&app, &cookie, "access").await;
    let good = issuer.issue(access_claims(&issuer.issuer, AUD, OWNER, "access-owner"));
    let linked = send(
        &app,
        "POST",
        "/api/auth/access/session",
        Some(json!({})),
        Some(&cookie),
        Some(&good),
    )
    .await;
    assert_eq!(linked.status, StatusCode::OK);

    let expired = issuer.issue({
        let mut c = access_claims(&issuer.issuer, AUD, OWNER, "access-owner");
        c["exp"] = json!(now() - 120);
        c
    });
    assert_eq!(
        send(
            &app,
            "POST",
            "/api/auth/access/session",
            Some(json!({})),
            None,
            Some(&expired)
        )
        .await
        .status,
        StatusCode::UNAUTHORIZED
    );

    let bad_aud = issuer.issue(access_claims(
        &issuer.issuer,
        "other-aud",
        OWNER,
        "access-owner",
    ));
    assert_eq!(
        send(
            &app,
            "POST",
            "/api/auth/access/session",
            Some(json!({})),
            None,
            Some(&bad_aud)
        )
        .await
        .status,
        StatusCode::UNAUTHORIZED
    );

    let wrong_iss = issuer.issue(access_claims(
        "https://other.example.test",
        AUD,
        OWNER,
        "access-owner",
    ));
    assert_eq!(
        send(
            &app,
            "POST",
            "/api/auth/access/session",
            Some(json!({})),
            None,
            Some(&wrong_iss)
        )
        .await
        .status,
        StatusCode::UNAUTHORIZED
    );

    let service = issuer.issue(json!({
        "iss": issuer.issuer,
        "aud": [AUD],
        "email": OWNER,
        "common_name": "parity-service.example.test",
        "sub": "service",
        "iat": now(),
        "exp": now() + 300,
        "type": "app"
    }));
    assert_eq!(
        send(
            &app,
            "POST",
            "/api/auth/access/session",
            Some(json!({})),
            None,
            Some(&service)
        )
        .await
        .status,
        StatusCode::UNAUTHORIZED
    );

    let future_nbf = issuer.issue({
        let mut c = access_claims(&issuer.issuer, AUD, OWNER, "access-owner");
        c["nbf"] = json!(now() + 3600);
        c
    });
    assert_eq!(
        send(
            &app,
            "POST",
            "/api/auth/access/session",
            Some(json!({})),
            None,
            Some(&future_nbf)
        )
        .await
        .status,
        StatusCode::UNAUTHORIZED
    );

    // Header attacks and the token type. The claims stay those of a good token.
    let claims_part = good.split('.').nth(1).unwrap();
    let signature = good.split('.').nth(2).unwrap();
    let header =
        |value: serde_json::Value| formalys::auth::crypto::base64_url(value.to_string().as_bytes());
    let forged = [
        ("no kid", header(json!({"alg": "RS256"}))),
        ("empty kid", header(json!({"alg": "RS256", "kid": ""}))),
        (
            "unknown kid",
            header(json!({"alg": "RS256", "kid": "nobody"})),
        ),
        ("HS256", header(json!({"alg": "HS256", "kid": "test-1"}))),
        ("none", header(json!({"alg": "none", "kid": "test-1"}))),
    ];
    let org_token = issuer.issue({
        let mut c = access_claims(&issuer.issuer, AUD, OWNER, "access-owner");
        c["type"] = json!("org");
        c
    });
    let cases = forged
        .into_iter()
        .map(|(name, head)| (name, format!("{head}.{claims_part}.{signature}")))
        .chain([("type org", org_token)]);
    for (name, token) in cases {
        let reply = send(
            &app,
            "POST",
            "/api/auth/access/session",
            Some(json!({})),
            None,
            Some(&token),
        )
        .await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{name}");
    }

    let mut bad_sig = good.clone();
    bad_sig.push('x');
    assert_eq!(
        send(
            &app,
            "POST",
            "/api/auth/access/session",
            Some(json!({})),
            None,
            Some(&bad_sig)
        )
        .await
        .status,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn access_identity_switch_drops_the_previous_session_and_cookie() {
    let (issuer, dir, app, cookie) = ready_access("switch").await;
    link_provider(&app, &cookie, "access").await;
    let owner = issuer.issue(access_claims(&issuer.issuer, AUD, OWNER, "access-owner"));
    let session = send(
        &app,
        "POST",
        "/api/auth/access/session",
        Some(json!({})),
        Some(&cookie),
        Some(&owner),
    )
    .await;
    let owner_cookie = session.cookie().unwrap();
    let owner_password = login_owner(&app).await;
    let invite = send(
        &app,
        "POST",
        "/api/invites",
        Some(json!({"email": "other@example.test"})),
        Some(&owner_password),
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
        Some(
            json!({"token": token, "email": "other@example.test", "password": "peer-password-12"}),
        ),
        None,
        None,
    )
    .await;
    let peer_cookie = accepted.cookie().unwrap();
    let allow = send(
        &app,
        "POST",
        "/api/system/security/users/2/allow-sso-link",
        Some(json!({"email": "other@example.test"})),
        Some(&owner_password),
        None,
    )
    .await;
    assert_eq!(
        allow.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&allow.body)
    );
    let other = issuer.issue(access_claims(
        &issuer.issuer,
        AUD,
        "other@example.test",
        "access-other",
    ));
    let peer_sso = send(
        &app,
        "POST",
        "/api/auth/access/session",
        Some(json!({})),
        Some(&peer_cookie),
        Some(&other),
    )
    .await;
    assert_eq!(
        peer_sso.status,
        StatusCode::OK,
        "allow={} peer={}",
        String::from_utf8_lossy(&allow.body),
        String::from_utf8_lossy(&peer_sso.body)
    );
    let switched = send(
        &app,
        "GET",
        "/api/me",
        None,
        Some(&owner_cookie),
        Some(&other),
    )
    .await;
    assert_eq!(switched.status, StatusCode::UNAUTHORIZED);
    assert!(switched.cleared_session());
    let replay = send(
        &app,
        "GET",
        "/api/me",
        None,
        Some(&owner_cookie),
        Some(&owner),
    )
    .await;
    assert_eq!(replay.status, StatusCode::UNAUTHORIZED);
    let _ = dir;
}

#[tokio::test]
async fn access_key_rotation_and_cached_outage() {
    let (issuer, _dir, app, cookie) = ready_access("rotate").await;
    link_provider(&app, &cookie, "access").await;
    let first = issuer.issue(access_claims(&issuer.issuer, AUD, OWNER, "access-owner"));
    let ok = send(
        &app,
        "POST",
        "/api/auth/access/session",
        Some(json!({})),
        Some(&cookie),
        Some(&first),
    )
    .await;
    assert_eq!(ok.status, StatusCode::OK);
    let session = ok.cookie().unwrap();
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
    assert_eq!(
        rotated_ok.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&rotated_ok.body)
    );
    issuer.post("/test/down", &json!({"down": true}));
    let cached = send(&app, "GET", "/api/me", None, Some(&session), Some(&first)).await;
    assert_eq!(
        cached.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&cached.body)
    );
}

#[tokio::test]
async fn access_provider_outage_fails_closed_before_keys_are_cached() {
    let issuer = Loopback::start();
    let dir = Dir::new("outage");
    init_local_password(dir.path());
    install_loopback_client(dir.path());
    let app = app(dir.path());
    let cookie = login_owner(&app).await;
    enable_access(&app, &cookie, &issuer.issuer, AUD).await;
    issuer.post("/test/down", &json!({"down": true}));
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
    assert_eq!(denied.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(denied.json()["code"], "issuer_unavailable");
    assert!(denied.headers.get("retry-after").is_some());
    assert!(denied.cookie().is_none());
}

#[tokio::test]
async fn an_unavailable_provider_keeps_the_access_session() {
    let (issuer, _dir, app, cookie) = ready_access("unavailable").await;
    link_provider(&app, &cookie, "access").await;
    let first = issuer.issue(access_claims(&issuer.issuer, AUD, OWNER, "access-owner"));
    let ok = send(
        &app,
        "POST",
        "/api/auth/access/session",
        Some(json!({})),
        Some(&cookie),
        Some(&first),
    )
    .await;
    assert_eq!(ok.status, StatusCode::OK);
    let session = ok.cookie().unwrap();
    issuer.post("/test/rotate", &json!({"kid": "test-2"}));
    let rotated = issuer.issue(access_claims(&issuer.issuer, AUD, OWNER, "access-owner"));
    issuer.post("/test/down", &json!({"down": true}));
    let me = |token: String| {
        let (app, session) = (app.clone(), session.clone());
        async move { send(&app, "GET", "/api/me", None, Some(&session), Some(&token)).await }
    };
    // Twice: the failed refresh, then the cooldown after it.
    for _ in 0..2 {
        let waiting = me(rotated.clone()).await;
        assert_eq!(waiting.status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(waiting.json()["code"], "issuer_unavailable");
        assert!(waiting.headers.get("retry-after").is_some());
        assert!(waiting.headers.get("set-cookie").is_none());
    }
    // A password session does not notice.
    let password = send(&app, "GET", "/api/me", None, Some(&cookie), Some(&rotated)).await;
    assert_ne!(password.status, StatusCode::SERVICE_UNAVAILABLE);
    // The session survived, and the cached key still verifies.
    assert_eq!(me(first.clone()).await.status, StatusCode::OK);
}

#[tokio::test]
async fn password_session_does_not_depend_on_the_assertion() {
    let (issuer, _dir, app, cookie) = ready_access("password-session").await;
    let me = send(&app, "GET", "/api/me", None, Some(&cookie), None).await;
    assert_eq!(me.status, StatusCode::OK);
    let token = issuer.issue(access_claims(
        &issuer.issuer,
        AUD,
        "other@example.test",
        "other",
    ));
    let still = send(&app, "GET", "/api/me", None, Some(&cookie), Some(&token)).await;
    assert_eq!(still.status, StatusCode::OK);
}

#[tokio::test]
async fn oidc_callback_establishes_a_session_after_link() {
    let issuer = Loopback::start();
    let dir = Dir::new("oidc");
    init_local_password(dir.path());
    install_loopback_client(dir.path());
    let app = app(dir.path());
    let cookie = login_owner(&app).await;
    enable_oidc(&app, &cookie, &issuer.issuer).await;
    link_provider(&app, &cookie, "oidc").await;
    let start = send(
        &app,
        "GET",
        "/api/auth/oidc/start?link=1",
        None,
        Some(&cookie),
        None,
    )
    .await;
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
        &format!("__Host-formalys={cookie}; __Host-formalys-oidc={oidc_cookie}"),
    )
    .await;
    assert_eq!(
        callback.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&callback.body)
    );
    assert!(
        String::from_utf8_lossy(&callback.body).contains("http-equiv=\"refresh\""),
        "{}",
        String::from_utf8_lossy(&callback.body)
    );
    let session = callback.cookie().expect("session");
    let me = send(&app, "GET", "/api/me", None, Some(&session), None).await;
    assert_eq!(me.status, StatusCode::OK);
    assert_eq!(me.json()["email"], OWNER);

    let start = send(&app, "GET", "/api/auth/oidc/start", None, None, None).await;
    assert_eq!(start.status, StatusCode::TEMPORARY_REDIRECT);
    let location = start.headers.get("location").unwrap().to_str().unwrap();
    let query = location.split_once('?').unwrap().1;
    let mut nonce = "";
    let mut state = "";
    let mut challenge = "";
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=').unwrap();
        match k {
            "nonce" => nonce = v,
            "state" => state = v,
            "code_challenge" => challenge = v,
            _ => {}
        }
    }
    let code = issuer.post(
        "/test/authorize",
        &json!({
            "nonce": nonce,
            "code_challenge": challenge,
            "redirect_uri": format!("{ORIGIN}/api/auth/oidc/callback"),
            "client_id": "formalys-parity-client"
        }),
    )["code"]
        .as_str()
        .unwrap()
        .to_string();
    let oidc_cookie = start.oidc_cookie().unwrap();
    let login = send_cookies(
        &app,
        "GET",
        &format!("/api/auth/oidc/callback?code={code}&state={state}"),
        &format!("__Host-formalys-oidc={oidc_cookie}"),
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
async fn oidc_negative_cases_are_refused() {
    let issuer = Loopback::start();
    let dir = Dir::new("oidc-neg");
    init_local_password(dir.path());
    install_loopback_client(dir.path());
    let app = app(dir.path());
    let cookie = login_owner(&app).await;
    enable_oidc(&app, &cookie, &issuer.issuer).await;
    let bad_state = send(
        &app,
        "GET",
        "/api/auth/oidc/callback?code=x&state=y",
        None,
        None,
        None,
    )
    .await;
    assert_eq!(bad_state.status, StatusCode::UNAUTHORIZED);

    issuer.post(
        "/test/claims",
        &json!({"email_verified": false, "email": OWNER}),
    );
    let start = send(&app, "GET", "/api/auth/oidc/start", None, None, None).await;
    let location = start.headers.get("location").unwrap().to_str().unwrap();
    let query = location.split_once('?').unwrap().1;
    let mut nonce = "";
    let mut state = "";
    let mut challenge = "";
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=').unwrap();
        match k {
            "nonce" => nonce = v,
            "state" => state = v,
            "code_challenge" => challenge = v,
            _ => {}
        }
    }
    let code = issuer.post(
        "/test/authorize",
        &json!({
            "nonce": nonce,
            "code_challenge": challenge,
            "redirect_uri": format!("{ORIGIN}/api/auth/oidc/callback"),
            "client_id": "formalys-parity-client"
        }),
    )["code"]
        .as_str()
        .unwrap()
        .to_string();
    let oidc_cookie = start.oidc_cookie().unwrap();
    let denied = send_cookies(
        &app,
        "GET",
        &format!("/api/auth/oidc/callback?code={code}&state={state}"),
        &format!("__Host-formalys-oidc={oidc_cookie}"),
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

    let issuer = Loopback::start();
    install_loopback_client(dir.path());
    let cookie = login_owner(&app).await;
    enable_oidc(&app, &cookie, &issuer.issuer).await;
    let start = send(&app, "GET", "/api/auth/oidc/start", None, None, None).await;
    let oidc_cookie = start.oidc_cookie().unwrap();
    // A state that does not match the cookie, and a matching pair never issued.
    for (state, cookie) in [("forged", oidc_cookie.as_str()), ("forged", "forged")] {
        let reply = send_cookies(
            &app,
            "GET",
            &format!("/api/auth/oidc/callback?code=x&state={state}"),
            &format!("__Host-formalys-oidc={cookie}"),
        )
        .await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{state} {cookie}");
    }
}

#[tokio::test]
async fn concurrent_setup_completions_create_one_owner() {
    let dir = Dir::new("race-setup");
    let code = init_local_code(dir.path());
    let app_a = app(dir.path());
    let app_b = app(dir.path());
    let body = json!({"code": code, "email": OWNER, "password": PASSWORD});
    let a = send(
        &app_a,
        "POST",
        "/api/setup/complete",
        Some(body.clone()),
        None,
        None,
    );
    let b = send(
        &app_b,
        "POST",
        "/api/setup/complete",
        Some(body),
        None,
        None,
    );
    let (ra, rb) = tokio::join!(a, b);
    let wins = [ra.status.is_success(), rb.status.is_success()]
        .into_iter()
        .filter(|ok| *ok)
        .count();
    assert_eq!(wins, 1, "{} {}", ra.status, rb.status);
    let loser = if ra.status.is_success() {
        rb.status
    } else {
        ra.status
    };
    assert_eq!(loser, StatusCode::CONFLICT);
    let checked = run_cmd(&["check", "--state-dir", dir.path().to_str().unwrap()]).unwrap();
    assert!(checked.contains("owner: present"), "{checked}");
}

#[tokio::test]
async fn enabled_provider_settings_cannot_change_until_switched_off() {
    let issuer = Loopback::start();
    let dir = Dir::new("policy-lock");
    init_local_password(dir.path());
    install_loopback_client(dir.path());
    let app = app(dir.path());
    let cookie = login_owner(&app).await;
    enable_access(&app, &cookie, &issuer.issuer, AUD).await;
    let changed = send(
        &app,
        "PUT",
        "/api/system/sign-in-policy",
        Some(json!({"access": {"aud": "other-aud"}})),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(changed.status, StatusCode::CONFLICT);
    assert_eq!(changed.json()["code"], "test_required");
    let policy = send(
        &app,
        "GET",
        "/api/system/sign-in-policy",
        None,
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(policy.json()["access"]["aud"], AUD);
    assert_eq!(policy.json()["access"]["enabled"], true);
}

#[tokio::test]
async fn provider_test_validates_keys_and_the_client_secret() {
    let issuer = Loopback::start();
    let dir = Dir::new("policy-test");
    init_local_password(dir.path());
    install_loopback_client(dir.path());
    let app = app(dir.path());
    let cookie = login_owner(&app).await;
    let saved = send(
        &app,
        "PUT",
        "/api/system/sign-in-policy",
        Some(json!({"oidc": {"issuer": issuer.issuer, "clientId": "formalys-parity-client", "clientSecret": "wrong-secret", "enabled": false}})),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(saved.status, StatusCode::OK);
    let bad_secret = send(
        &app,
        "POST",
        "/api/system/sign-in-policy/test",
        Some(json!({"provider": "oidc"})),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(bad_secret.status, StatusCode::BAD_GATEWAY);
    let saved = send(
        &app,
        "PUT",
        "/api/system/sign-in-policy",
        Some(json!({"oidc": {"clientSecret": "oidc-client-secret"}})),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(saved.status, StatusCode::OK);
    let tested = send(
        &app,
        "POST",
        "/api/system/sign-in-policy/test",
        Some(json!({"provider": "oidc"})),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(
        tested.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&tested.body)
    );
}

#[tokio::test]
async fn issuer_query_and_fragment_are_refused() {
    let issuer = Loopback::start();
    let dir = Dir::new("issuer-query");
    init_local_password(dir.path());
    install_loopback_client(dir.path());
    let app = app(dir.path());
    let cookie = login_owner(&app).await;
    let query = send(
        &app,
        "PUT",
        "/api/system/sign-in-policy",
        Some(json!({"access": {"issuer": format!("{}?x=1", issuer.issuer), "aud": AUD}})),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(query.status, StatusCode::BAD_REQUEST);
    let fragment = send(
        &app,
        "PUT",
        "/api/system/sign-in-policy",
        Some(json!({"oidc": {"issuer": format!("{}#frag", issuer.issuer), "clientId": "formalys-parity-client"}})),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(fragment.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn enabling_sso_requires_a_successful_test() {
    let issuer = Loopback::start();
    let dir = Dir::new("test-required");
    init_local_password(dir.path());
    install_loopback_client(dir.path());
    let app = app(dir.path());
    let cookie = login_owner(&app).await;
    let saved = send(
        &app,
        "PUT",
        "/api/system/sign-in-policy",
        Some(json!({"access": {"issuer": issuer.issuer, "aud": AUD}})),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(saved.status, StatusCode::OK);
    let enable = send(
        &app,
        "PUT",
        "/api/system/sign-in-policy",
        Some(json!({"access": {"enabled": true}})),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(enable.status, StatusCode::CONFLICT);
    assert_eq!(enable.json()["code"], "test_required");
}

#[tokio::test]
async fn switching_sso_off_ends_sso_sessions_and_keeps_password_sessions() {
    let (issuer, _dir, app, cookie) = ready_access("sso-off-sessions").await;
    link_provider(&app, &cookie, "access").await;
    let token = issuer.issue(access_claims(&issuer.issuer, AUD, OWNER, "access-owner"));
    let sso = send(
        &app,
        "POST",
        "/api/auth/access/session",
        Some(json!({})),
        Some(&cookie),
        Some(&token),
    )
    .await;
    let sso_cookie = sso.cookie().unwrap();
    let password = login_owner(&app).await;
    let still_sso = send(
        &app,
        "GET",
        "/api/me",
        None,
        Some(&sso_cookie),
        Some(&token),
    )
    .await;
    assert_eq!(still_sso.status, StatusCode::OK);
    let off = send(
        &app,
        "PUT",
        "/api/system/sign-in-policy",
        Some(json!({"access": {"enabled": false}})),
        Some(&password),
        None,
    )
    .await;
    assert_eq!(
        off.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&off.body)
    );
    let sso_me = send(&app, "GET", "/api/me", None, Some(&sso_cookie), None).await;
    assert_eq!(sso_me.status, StatusCode::UNAUTHORIZED);
    let pw_me = send(&app, "GET", "/api/me", None, Some(&password), None).await;
    assert_eq!(pw_me.status, StatusCode::OK);
}

#[tokio::test]
async fn link_intent_runs_before_sign_in_and_failed_link_keeps_the_session() {
    let (issuer, dir, app, cookie) = ready_access("link-intent").await;
    let owner_token = issuer.issue(access_claims(&issuer.issuer, AUD, OWNER, "access-owner"));
    link_provider(&app, &cookie, "access").await;
    let linked = send(
        &app,
        "POST",
        "/api/auth/access/session",
        Some(json!({})),
        Some(&cookie),
        Some(&owner_token),
    )
    .await;
    assert_eq!(
        linked.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&linked.body)
    );
    let cookie = login_owner(&app).await;

    let invite = send(
        &app,
        "POST",
        "/api/invites",
        Some(json!({"email": "peer@example.test"})),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(
        invite.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&invite.body)
    );
    let invite_token = invite.json()["token"].as_str().unwrap().to_string();
    let accepted = send(
        &app,
        "POST",
        "/api/invites/accept",
        Some(json!({"token": invite_token, "email": "peer@example.test", "password": "peer-password-12"})),
        None,
        None,
    )
    .await;
    let peer = accepted.cookie().unwrap();
    let allow = send(
        &app,
        "POST",
        "/api/system/security/users/2/allow-sso-link",
        Some(json!({"email": "sso-peer@example.test"})),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(
        allow.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&allow.body)
    );
    let peer_sso = issuer.issue(access_claims(
        &issuer.issuer,
        AUD,
        "sso-peer@example.test",
        "access-peer",
    ));
    let allowed = send(
        &app,
        "POST",
        "/api/auth/access/session",
        Some(json!({})),
        None,
        Some(&peer_sso),
    )
    .await;
    assert_eq!(
        allowed.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&allowed.body)
    );
    let peer_session = allowed.cookie().unwrap();
    let peer_me = send(
        &app,
        "GET",
        "/api/me",
        None,
        Some(&peer_session),
        Some(&peer_sso),
    )
    .await;
    assert_eq!(peer_me.status, StatusCode::OK);
    assert_eq!(peer_me.json()["email"], "peer@example.test");

    let started = send(
        &app,
        "POST",
        "/api/account/identities/link",
        Some(json!({"password": "peer-password-12", "provider": "access"})),
        Some(&peer),
        None,
    )
    .await;
    assert_eq!(started.status, StatusCode::OK);
    let taken = send(
        &app,
        "POST",
        "/api/auth/access/session",
        Some(json!({})),
        Some(&peer),
        Some(&owner_token),
    )
    .await;
    assert_eq!(taken.status, StatusCode::CONFLICT);
    assert_eq!(taken.json()["code"], "identity_taken");
    let still = send(&app, "GET", "/api/me", None, Some(&peer), None).await;
    assert_eq!(still.status, StatusCode::OK);
    assert_eq!(still.json()["email"], "peer@example.test");

    let failed = send(
        &app,
        "POST",
        "/api/auth/access/session",
        Some(json!({})),
        Some(&cookie),
        Some(&issuer.issue(access_claims(
            &issuer.issuer,
            AUD,
            "nobody@example.test",
            "access-nobody",
        ))),
    )
    .await;
    assert_eq!(failed.status, StatusCode::FORBIDDEN);
    let owner_still = send(&app, "GET", "/api/me", None, Some(&cookie), None).await;
    assert_eq!(owner_still.status, StatusCode::OK);

    let db = dir.path().join("web.db");
    let peer_id = sqlite_i64(
        &db,
        "select id from FW_Account where email='peer@example.test'",
    );
    sqlite_exec(
        &db,
        &format!("update FW_Account set enabled=0 where id={peer_id}"),
    );
    assert_eq!(
        sqlite_i64(
            &db,
            &format!("select count(*) from FW_LinkIntent where account_id={peer_id}")
        ),
        1
    );
    sqlite_exec(
        &db,
        &format!(
            "insert into FW_OidcLogin(state, nonce, verifier, expires_at, purpose, account_id) values('stale', 'n', 'v', 9999999999, 'link', {peer_id})"
        ),
    );
    let disabled = send(&app, "GET", "/api/me", None, Some(&peer), None).await;
    assert_eq!(disabled.status, StatusCode::UNAUTHORIZED);
    assert_eq!(sqlite_i64(&db, "select count(*) from FW_LinkIntent"), 0);
    assert_eq!(sqlite_i64(&db, "select count(*) from FW_OidcLogin"), 0);
}

#[tokio::test]
async fn allow_sso_link_uses_expected_email_and_names_one_account() {
    let (issuer, _dir, app, cookie) = ready_access("allow-email").await;
    let invite = send(
        &app,
        "POST",
        "/api/invites",
        Some(json!({"email": "peer@example.test"})),
        Some(&cookie),
        None,
    )
    .await;
    let invite_token = invite.json()["token"].as_str().unwrap().to_string();
    send(
        &app,
        "POST",
        "/api/invites/accept",
        Some(json!({"token": invite_token, "email": "peer@example.test", "password": "peer-password-12"})),
        None,
        None,
    )
    .await;
    let invite_b = send(
        &app,
        "POST",
        "/api/invites",
        Some(json!({"email": "other@example.test"})),
        Some(&cookie),
        None,
    )
    .await;
    let token_b = invite_b.json()["token"].as_str().unwrap().to_string();
    send(
        &app,
        "POST",
        "/api/invites/accept",
        Some(json!({"token": token_b, "email": "other@example.test", "password": "other-password-12"})),
        None,
        None,
    )
    .await;
    let allow = send(
        &app,
        "POST",
        "/api/system/security/users/2/allow-sso-link",
        Some(json!({"email": "sso-peer@example.test"})),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(
        allow.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&allow.body)
    );
    let taken = send(
        &app,
        "POST",
        "/api/system/security/users/3/allow-sso-link",
        Some(json!({"email": "sso-peer@example.test"})),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(taken.status, StatusCode::CONFLICT);
    assert_eq!(taken.json()["code"], "link_email_taken");
    let peer_sso = issuer.issue(access_claims(
        &issuer.issuer,
        AUD,
        "sso-peer@example.test",
        "access-peer",
    ));
    let linked = send(
        &app,
        "POST",
        "/api/auth/access/session",
        Some(json!({})),
        None,
        Some(&peer_sso),
    )
    .await;
    assert_eq!(
        linked.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&linked.body)
    );
    let me = send(
        &app,
        "GET",
        "/api/me",
        None,
        Some(&linked.cookie().unwrap()),
        Some(&peer_sso),
    )
    .await;
    assert_eq!(me.status, StatusCode::OK);
    assert_eq!(me.json()["email"], "peer@example.test");
}

#[tokio::test]
async fn password_change_and_sso_off_clear_pending_link_state() {
    let (issuer, dir, app, cookie) = ready_access("clear-pending").await;
    let _ = issuer;
    link_provider(&app, &cookie, "access").await;
    let db = dir.path().join("web.db");
    assert_eq!(sqlite_i64(&db, "select count(*) from FW_LinkIntent"), 1);
    let changed = send(
        &app,
        "POST",
        "/api/account/change-password",
        Some(json!({"currentPassword": PASSWORD, "newPassword": "changed-password-1"})),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(
        changed.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&changed.body)
    );
    assert_eq!(sqlite_i64(&db, "select count(*) from FW_LinkIntent"), 0);
    let cookie = changed.cookie().unwrap();
    let login = send(
        &app,
        "POST",
        "/api/login",
        Some(json!({"email": OWNER, "password": "changed-password-1"})),
        None,
        None,
    )
    .await;
    let cookie = login.cookie().unwrap_or(cookie);
    let started = send(
        &app,
        "POST",
        "/api/account/identities/link",
        Some(json!({"password": "changed-password-1", "provider": "access"})),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(started.status, StatusCode::OK);
    assert_eq!(sqlite_i64(&db, "select count(*) from FW_LinkIntent"), 1);
    let off = send(
        &app,
        "PUT",
        "/api/system/sign-in-policy",
        Some(json!({"access": {"enabled": false}})),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(
        off.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&off.body)
    );
    assert_eq!(sqlite_i64(&db, "select count(*) from FW_LinkIntent"), 0);
}

fn sqlite_exec(db: &std::path::Path, sql: &str) {
    let status = std::process::Command::new("python3")
        .args([
            "-c",
            "import sqlite3,sys; c=sqlite3.connect(sys.argv[1]); c.execute(sys.argv[2]); c.commit()",
            db.to_str().unwrap(),
            sql,
        ])
        .status()
        .unwrap();
    assert!(status.success(), "{sql}");
}

fn sqlite_i64(db: &std::path::Path, sql: &str) -> i64 {
    let out = std::process::Command::new("python3")
        .args([
            "-c",
            "import sqlite3,sys; c=sqlite3.connect(sys.argv[1]); print(c.execute(sys.argv[2]).fetchone()[0])",
            db.to_str().unwrap(),
            sql,
        ])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim().parse().unwrap()
}

#[tokio::test]
async fn oidc_link_uses_intent_after_a_stale_password_session() {
    let issuer = Loopback::start();
    let dir = Dir::new("oidc-stale-link");
    init_local_password(dir.path());
    install_loopback_client(dir.path());
    let app = app(dir.path());
    let cookie = login_owner(&app).await;
    enable_oidc(&app, &cookie, &issuer.issuer).await;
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
    link_provider(&app, &cookie, "oidc").await;
    let start = send(
        &app,
        "GET",
        "/api/auth/oidc/start?link=1",
        None,
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(
        start.status,
        StatusCode::TEMPORARY_REDIRECT,
        "{}",
        String::from_utf8_lossy(&start.body)
    );
    send(
        &app,
        "POST",
        "/api/logout",
        Some(json!({})),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(sqlite_i64(&db, "select count(*) from FW_LinkIntent"), 0);
    assert_eq!(sqlite_i64(&db, "select count(*) from FW_OidcLogin"), 0);
}

#[tokio::test]
async fn transfer_and_recovery_clear_pending_link_state() {
    let (_issuer, dir, app, cookie) = ready_access("clear-recover").await;
    let invite = send(
        &app,
        "POST",
        "/api/invites",
        Some(json!({"email": "peer@example.test"})),
        Some(&cookie),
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
    link_provider(&app, &cookie, "access").await;
    let db = dir.path().join("web.db");
    assert_eq!(sqlite_i64(&db, "select count(*) from FW_LinkIntent"), 1);
    let transfer = send(
        &app,
        "POST",
        "/api/owner/transfer",
        Some(json!({"email": "peer@example.test"})),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(
        transfer.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&transfer.body)
    );
    assert_eq!(sqlite_i64(&db, "select count(*) from FW_LinkIntent"), 0);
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
    let cookie = login.cookie().unwrap();
    let enabled = send(
        &app,
        "PUT",
        "/api/system/sign-in-policy",
        Some(json!({"access": {"enabled": true}})),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(
        enabled.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&enabled.body)
    );
    link_provider(&app, &cookie, "access").await;
    sqlite_exec(
        &db,
        "insert into FW_OidcLogin(state, nonce, verifier, expires_at, purpose, account_id) values('pending', 'n', 'v', 9999999999, 'link', 1)",
    );
    run_cmd(&[
        "recover-owner",
        "--state-dir",
        dir.path().to_str().unwrap(),
        "--owner-email",
        OWNER,
    ])
    .unwrap();
    assert_eq!(sqlite_i64(&db, "select count(*) from FW_LinkIntent"), 0);
    assert_eq!(sqlite_i64(&db, "select count(*) from FW_OidcLogin"), 0);
}

#[tokio::test]
async fn oidc_token_issued_to_another_party_is_refused() {
    let issuer = Loopback::start();
    let dir = Dir::new("oidc-azp");
    init_local_password(dir.path());
    install_loopback_client(dir.path());
    let app = app(dir.path());
    let cookie = login_owner(&app).await;
    enable_oidc(&app, &cookie, &issuer.issuer).await;
    link_provider(&app, &cookie, "oidc").await;
    issuer.post("/test/claims", &json!({"azp": "another-client"}));

    let start = send(
        &app,
        "GET",
        "/api/auth/oidc/start?link=1",
        None,
        Some(&cookie),
        None,
    )
    .await;
    let location = start.headers.get("location").unwrap().to_str().unwrap();
    let param = |name: &str| {
        location
            .split(['?', '&'])
            .find_map(|p| p.strip_prefix(name)?.strip_prefix('='))
            .unwrap()
            .to_string()
    };
    let code = issuer.post(
        "/test/authorize",
        &json!({
            "nonce": param("nonce"),
            "code_challenge": param("code_challenge"),
            "redirect_uri": format!("{ORIGIN}/api/auth/oidc/callback"),
            "client_id": "formalys-parity-client"
        }),
    );
    let state = param("state");
    let reply = send_cookies(
        &app,
        "GET",
        &format!(
            "/api/auth/oidc/callback?code={}&state={state}",
            code["code"].as_str().unwrap()
        ),
        &format!("__Host-formalys={cookie}; __Host-formalys-oidc={state}"),
    )
    .await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
}

/// Run one OIDC sign-in (or link, when `cookie` is given) up to the callback.
/// Returns the callback path, its cookie header and the reply.
async fn oidc_flow(
    app: &axum::Router,
    issuer: &Loopback,
    cookie: Option<&str>,
    challenge: Option<&str>,
) -> (String, String, Reply) {
    let start_path = if cookie.is_some() {
        "/api/auth/oidc/start?link=1"
    } else {
        "/api/auth/oidc/start"
    };
    let start = send(app, "GET", start_path, None, cookie, None).await;
    let location = start.headers.get("location").unwrap().to_str().unwrap();
    let param = |name: &str| {
        location
            .split(['?', '&'])
            .find_map(|p| p.strip_prefix(name)?.strip_prefix('='))
            .unwrap()
            .to_string()
    };
    let code = issuer.post(
        "/test/authorize",
        &json!({
            "nonce": param("nonce"),
            "code_challenge": challenge.map(str::to_string).unwrap_or_else(|| param("code_challenge")),
            "redirect_uri": format!("{ORIGIN}/api/auth/oidc/callback"),
            "client_id": "formalys-parity-client"
        }),
    )["code"]
        .as_str()
        .unwrap()
        .to_string();
    let state = param("state");
    let path = format!("/api/auth/oidc/callback?code={code}&state={state}");
    let mut header = format!("__Host-formalys-oidc={state}");
    if let Some(cookie) = cookie {
        header = format!("__Host-formalys={cookie}; {header}");
    }
    let reply = send_cookies(app, "GET", &path, &header).await;
    (path, header, reply)
}

async fn ready_oidc(label: &str) -> (Loopback, Dir, axum::Router, String) {
    let issuer = Loopback::start();
    let dir = Dir::new(label);
    init_local_password(dir.path());
    install_loopback_client(dir.path());
    let app = app(dir.path());
    let cookie = login_owner(&app).await;
    enable_oidc(&app, &cookie, &issuer.issuer).await;
    (issuer, dir, app, cookie)
}

#[tokio::test]
async fn oidc_tokens_and_exchanges_that_do_not_verify_are_refused() {
    let (issuer, _dir, app, cookie) = ready_oidc("oidc-claims").await;
    let (_, _, unlinked) = oidc_flow(&app, &issuer, None, None).await;
    assert_eq!(unlinked.status, StatusCode::FORBIDDEN);
    assert_eq!(unlinked.json()["code"], "sso_unlinked");

    link_provider(&app, &cookie, "oidc").await;
    let (path, header, linked) = oidc_flow(&app, &issuer, Some(&cookie), None).await;
    assert_eq!(linked.status, StatusCode::OK);
    let replayed = send_cookies(&app, "GET", &path, &header).await;
    assert_eq!(replayed.status, StatusCode::UNAUTHORIZED);

    for claims in [
        json!({"iss": "https://other.example.test"}),
        json!({"aud": "another-client"}),
        json!({"aud": ["formalys-parity-client", "other"], "azp": "other"}),
        json!({"aud": ["formalys-parity-client", "other"]}),
        json!({"nonce": "another-nonce"}),
        json!({"exp": now() - 120}),
        json!({"nbf": now() + 3600}),
        json!({"_bad_signature": true}),
    ] {
        issuer.post("/test/claims", &claims);
        let (_, _, reply) = oidc_flow(&app, &issuer, None, None).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{claims}");
    }
    issuer.post("/test/claims", &json!({}));

    let (_, _, pkce) = oidc_flow(&app, &issuer, None, Some("not-the-challenge")).await;
    assert_eq!(pkce.status, StatusCode::UNAUTHORIZED);

    issuer.post("/test/rotate", &json!({"kid": "rotated"}));
    let (_, _, rotated) = oidc_flow(&app, &issuer, None, None).await;
    assert_eq!(rotated.status, StatusCode::OK);

    issuer.post("/test/down", &json!({"down": true}));
    let start = send(&app, "GET", "/api/auth/oidc/start", None, None, None).await;
    assert_eq!(start.status, StatusCode::BAD_GATEWAY);
}

#[tokio::test]
async fn an_allowed_link_works_once_and_expires_and_admin_unlink_ends_its_session() {
    let (issuer, dir, app, cookie) = ready_oidc("allow-once").await;
    let db = dir.path().join("web.db");
    let allow = || {
        send(
            &app,
            "POST",
            "/api/system/security/users/1/allow-sso-link",
            Some(json!({"email": "idp-name@example.test"})),
            Some(&cookie),
            None,
        )
    };
    issuer.post("/test/claims", &json!({"email": "idp-name@example.test"}));

    assert_eq!(allow().await.status, StatusCode::OK);
    sqlite_exec(&db, "UPDATE FW_SsoLinkAllow SET expires_at=1");
    let (_, _, expired) = oidc_flow(&app, &issuer, None, None).await;
    assert_eq!(expired.status, StatusCode::FORBIDDEN);

    assert_eq!(allow().await.status, StatusCode::OK);
    let (_, _, linked) = oidc_flow(&app, &issuer, None, None).await;
    assert_eq!(linked.status, StatusCode::OK);
    let sso = linked.cookie().unwrap();

    let list = send(
        &app,
        "GET",
        "/api/account/identities",
        None,
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(list.status, StatusCode::OK);
    assert!(String::from_utf8_lossy(&list.body).contains("idp-name@example.test"));

    let identity = sqlite_i64(&db, "SELECT id FROM FW_Identity");
    let unlinked = send(
        &app,
        "DELETE",
        &format!("/api/system/security/users/1/identities/{identity}"),
        None,
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(unlinked.status, StatusCode::OK);
    let ended = send(&app, "GET", "/api/me", None, Some(&sso), None).await;
    assert_eq!(ended.status, StatusCode::UNAUTHORIZED);

    // The permission was used up, so the same identity cannot link again.
    let (_, _, again) = oidc_flow(&app, &issuer, None, None).await;
    assert_eq!(again.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn sign_in_policy_is_owner_only_fresh_audited_and_keeps_its_secret() {
    use std::os::unix::fs::PermissionsExt;
    let (issuer, dir, app, cookie) = ready_oidc("policy-guard").await;
    let db = dir.path().join("web.db");

    let mode = std::fs::metadata(dir.path().join("oidc-secret"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
    assert!(
        sqlite_i64(
            &db,
            "SELECT count(*) FROM FW_AuthAudit WHERE operation='signin.policy'"
        ) > 0
    );

    let read = |cookie: String| {
        let app = app.clone();
        async move {
            send(
                &app,
                "GET",
                "/api/system/sign-in-policy",
                None,
                Some(&cookie),
                None,
            )
            .await
        }
    };
    let shown = read(cookie.clone()).await;
    assert!(!String::from_utf8_lossy(&shown.body).contains("oidc-client-secret"));

    let change = json!({"oidc": {"enabled": false}});
    let put = |cookie: String| {
        let app = app.clone();
        let change = change.clone();
        async move {
            send(
                &app,
                "PUT",
                "/api/system/sign-in-policy",
                Some(change),
                Some(&cookie),
                None,
            )
            .await
        }
    };

    link_provider(&app, &cookie, "oidc").await;
    let (_, _, linked) = oidc_flow(&app, &issuer, Some(&cookie), None).await;
    let sso = linked.cookie().unwrap();
    let from_sso = put(sso.clone()).await;
    assert_eq!(from_sso.status, StatusCode::FORBIDDEN);
    assert_eq!(from_sso.json()["code"], "reauth_required");

    // A password reset and a new view token ask for the same.
    for (path, body) in [
        (
            "/api/system/security/users/2/reset-password",
            json!({"newPassword": "another-password-12"}),
        ),
        (
            "/api/system/view-tokens",
            json!({"name": "n", "views": ["ERP_View"]}),
        ),
    ] {
        let refused = send(&app, "POST", path, Some(body), Some(&sso), None).await;
        assert_eq!(refused.status, StatusCode::FORBIDDEN, "{path}");
        assert_eq!(refused.json()["code"], "reauth_required", "{path}");
    }

    let stale = login_owner(&app).await;
    sqlite_exec(&db, "UPDATE FW_Session SET signed_in_at=signed_in_at-3600");
    assert_eq!(put(stale).await.json()["code"], "reauth_required");

    let fresh = login_owner(&app).await;
    sqlite_exec(&db, "DELETE FROM FW_InstanceOwner");
    assert_eq!(read(fresh.clone()).await.status, StatusCode::FORBIDDEN);
    assert_eq!(put(fresh.clone()).await.status, StatusCode::FORBIDDEN);
    sqlite_exec(
        &db,
        "INSERT INTO FW_InstanceOwner(id, account_id) VALUES(1,1)",
    );

    assert_eq!(put(fresh.clone()).await.status, StatusCode::OK);
    let off = read(fresh).await;
    assert_eq!(off.json()["oidc"]["enabled"], false);
    assert_eq!(off.json()["oidc"]["issuer"], issuer.issuer.as_str());
    assert_eq!(off.json()["oidc"]["secretSet"], true);
}

async fn put_policy(app: &axum::Router, cookie: &str, body: serde_json::Value) -> Reply {
    send(
        app,
        "PUT",
        "/api/system/sign-in-policy",
        Some(body),
        Some(cookie),
        None,
    )
    .await
}

/// A refused change writes no secret, and a secret file that differs from the
/// saved settings (a crash between commit and write) counts as not tested.
#[tokio::test]
async fn an_untested_client_secret_is_never_written_or_enabled() {
    let issuer = Loopback::start();
    let dir = Dir::new("secret-order");
    init_local_password(dir.path());
    install_loopback_client(dir.path());
    let app = app(dir.path());
    let cookie = login_owner(&app).await;
    enable_oidc(&app, &cookie, &issuer.issuer).await;
    let off = put_policy(&app, &cookie, json!({"oidc": {"enabled": false}})).await;
    assert_eq!(off.status, StatusCode::OK);
    let file = dir.path().join("oidc-secret");
    let refused = put_policy(
        &app,
        &cookie,
        json!({"oidc": {"clientSecret": "new-untested", "enabled": true}}),
    )
    .await;
    assert_eq!(refused.status, StatusCode::CONFLICT);
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "oidc-client-secret"
    );
    std::fs::write(&file, "left-behind").unwrap();
    let enabled = put_policy(&app, &cookie, json!({"oidc": {"enabled": true}})).await;
    assert_eq!(enabled.status, StatusCode::CONFLICT);
    let saved = put_policy(&app, &cookie, json!({"oidc": {"clientSecret": "next"}})).await;
    assert_eq!(saved.status, StatusCode::OK);
    assert!(
        saved.json()["oidc"]["testedAt"].is_null(),
        "{}",
        saved.json()
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "next");
    let body = String::from_utf8_lossy(&saved.body).to_lowercase();
    assert!(!body.contains("digest") && !body.contains("next"), "{body}");
}

/// The secret changes while the test talks to the provider.
#[tokio::test]
async fn a_secret_changed_during_the_test_is_not_marked_tested() {
    use formalys::auth::http::{self, HttpClient, HttpError, LoopbackClient};
    struct ChangeDuringTest(std::path::PathBuf);
    impl HttpClient for ChangeDuringTest {
        fn get(&self, url: &str) -> Result<Vec<u8>, HttpError> {
            LoopbackClient::new().get(url)
        }
        fn post_form(&self, url: &str, body: &str) -> Result<Vec<u8>, HttpError> {
            LoopbackClient::new().post_form(url, body)
        }
        fn post_form_any_status(&self, url: &str, body: &str) -> Result<(u16, Vec<u8>), HttpError> {
            let db = rusqlite::Connection::open(&self.0).unwrap();
            db.execute(
                "UPDATE FW_AuthConfig SET oidc_secret_digest=x'00', oidc_tested_at=NULL",
                [],
            )
            .unwrap();
            LoopbackClient::new().post_form_any_status(url, body)
        }
    }
    let issuer = Loopback::start();
    let dir = Dir::new("secret-race");
    init_local_password(dir.path());
    http::install(
        dir.path(),
        std::sync::Arc::new(ChangeDuringTest(dir.path().join("web.db"))),
    );
    let app = app(dir.path());
    let cookie = login_owner(&app).await;
    let saved = put_policy(
        &app,
        &cookie,
        json!({"oidc": {"issuer": issuer.issuer, "clientId": "formalys-parity-client", "clientSecret": "oidc-client-secret", "enabled": false}}),
    )
    .await;
    assert_eq!(saved.status, StatusCode::OK);
    let tested = send(
        &app,
        "POST",
        "/api/system/sign-in-policy/test",
        Some(json!({"provider": "oidc"})),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(tested.status, StatusCode::CONFLICT);
}

/// Discovery and keys are real; the token endpoint answers as told.
#[tokio::test]
async fn provider_test_accepts_only_proof_of_the_client_secret() {
    use formalys::auth::http::{self, HttpClient, HttpError, LoopbackClient};
    #[derive(Default)]
    struct TokenAnswer(std::sync::Mutex<(u16, &'static str)>);
    impl HttpClient for TokenAnswer {
        fn get(&self, url: &str) -> Result<Vec<u8>, HttpError> {
            LoopbackClient::new().get(url)
        }
        fn post_form(&self, url: &str, body: &str) -> Result<Vec<u8>, HttpError> {
            LoopbackClient::new().post_form(url, body)
        }
        fn post_form_any_status(&self, _: &str, _: &str) -> Result<(u16, Vec<u8>), HttpError> {
            let (status, body) = *self.0.lock().unwrap();
            Ok((status, body.as_bytes().to_vec()))
        }
    }
    let issuer = Loopback::start();
    let dir = Dir::new("token-answers");
    init_local_password(dir.path());
    let answer = std::sync::Arc::new(TokenAnswer::default());
    http::install(dir.path(), answer.clone());
    let app = app(dir.path());
    let cookie = login_owner(&app).await;
    let saved = put_policy(
        &app,
        &cookie,
        json!({"oidc": {"issuer": issuer.issuer, "clientId": "formalys-parity-client", "clientSecret": "oidc-client-secret", "enabled": false}}),
    )
    .await;
    assert_eq!(saved.status, StatusCode::OK);
    let test = || {
        send(
            &app,
            "POST",
            "/api/system/sign-in-policy/test",
            Some(json!({"provider": "oidc"})),
            Some(&cookie),
            None,
        )
    };
    for refused in [
        (200, "<html></html>"),
        (200, r#"{"error":"invalid_grant"}"#),
        (302, ""),
        (404, "not found"),
        (500, r#"{"error":"server_error"}"#),
        (503, ""),
        (400, ""),
        (400, r#"{"error":"invalid_client"}"#),
        (400, r#"{"error":"invalid_request"}"#),
        (400, r#"{"error":"unauthorized_client"}"#),
        (401, r#"{"error":"invalid_grant"}"#),
    ] {
        *answer.0.lock().unwrap() = refused;
        assert_eq!(test().await.status, StatusCode::BAD_GATEWAY, "{refused:?}");
    }
    for accepted in [400, 403] {
        *answer.0.lock().unwrap() = (accepted, r#"{"error":"invalid_grant"}"#);
        assert_eq!(test().await.status, StatusCode::OK, "{accepted}");
    }
}

/// Another connection (a CLI command) writes the conflicting row while the
/// request runs. Check and insert are one transaction, so the answer is 409.
#[tokio::test]
async fn invite_and_link_permission_check_and_insert_together() {
    let dir = Dir::new("immediate");
    init_local_password(dir.path());
    let app = app(dir.path());
    let cookie = login_owner(&app).await;
    let db_path = dir.path().join("web.db");
    let db = rusqlite::Connection::open(&db_path).unwrap();
    db.execute_batch(
        "INSERT INTO FW_Account(id, email, display_name) VALUES(2,'two@example.test','two'), (3,'three@example.test','three');",
    )
    .unwrap();
    for (path, body, rival) in [
        (
            "/api/invites",
            json!({"email": "new@example.test"}),
            "INSERT INTO FW_Invite(email, token_hash, created_by, expires_at) VALUES('new@example.test', x'01', 2, unixepoch()+600)",
        ),
        (
            "/api/system/security/users/2/allow-sso-link",
            json!({"email": "sso@example.test"}),
            "INSERT INTO FW_SsoLinkAllow(account_id, expected_email, expires_at) VALUES(3,'sso@example.test', unixepoch()+600)",
        ),
    ] {
        let path_owned = db_path.clone();
        let (locked, wait) = std::sync::mpsc::channel();
        let other = std::thread::spawn(move || {
            let db = rusqlite::Connection::open(path_owned).unwrap();
            db.execute_batch(&format!(
                "PRAGMA busy_timeout=5000; BEGIN IMMEDIATE; {rival};"
            ))
            .unwrap();
            locked.send(()).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(700));
            db.execute_batch("COMMIT").unwrap();
        });
        wait.recv().unwrap();
        let reply = send(&app, "POST", path, Some(body), Some(&cookie), None).await;
        other.join().unwrap();
        assert_eq!(
            reply.status,
            StatusCode::CONFLICT,
            "{path}: {}",
            String::from_utf8_lossy(&reply.body)
        );
    }
}

/// Both providers' tests refuse a key document without a usable RS256 key.
#[tokio::test]
async fn provider_test_refuses_unusable_keys() {
    use formalys::auth::http::{self, HttpClient, HttpError, LoopbackClient};
    struct BadKeys(&'static str);
    impl HttpClient for BadKeys {
        fn get(&self, url: &str) -> Result<Vec<u8>, HttpError> {
            if url.ends_with("openid-configuration") {
                return LoopbackClient::new().get(url);
            }
            Ok(self.0.as_bytes().to_vec())
        }
        fn post_form(&self, url: &str, body: &str) -> Result<Vec<u8>, HttpError> {
            LoopbackClient::new().post_form(url, body)
        }
        fn post_form_any_status(&self, url: &str, body: &str) -> Result<(u16, Vec<u8>), HttpError> {
            LoopbackClient::new().post_form_any_status(url, body)
        }
    }
    let issuer = Loopback::start();
    for (n, keys) in [r#"{"keys":[]}"#, "not json"].into_iter().enumerate() {
        let dir = Dir::new(&format!("bad-keys-{n}"));
        init_local_password(dir.path());
        http::install(dir.path(), std::sync::Arc::new(BadKeys(keys)));
        let app = app(dir.path());
        let cookie = login_owner(&app).await;
        let saved = put_policy(
            &app,
            &cookie,
            json!({
                "access": {"issuer": issuer.issuer, "aud": AUD},
                "oidc": {"issuer": issuer.issuer, "clientId": "formalys-parity-client", "clientSecret": "oidc-client-secret"}
            }),
        )
        .await;
        assert_eq!(saved.status, StatusCode::OK);
        for provider in ["access", "oidc"] {
            let tested = send(
                &app,
                "POST",
                "/api/system/sign-in-policy/test",
                Some(json!({"provider": provider})),
                Some(&cookie),
                None,
            )
            .await;
            assert_eq!(tested.status, StatusCode::BAD_GATEWAY, "{provider} {keys}");
        }
    }
}

#[tokio::test]
async fn enabled_oidc_settings_cannot_change_until_switched_off() {
    let issuer = Loopback::start();
    let dir = Dir::new("policy-lock-oidc");
    init_local_password(dir.path());
    install_loopback_client(dir.path());
    let app = app(dir.path());
    let cookie = login_owner(&app).await;
    enable_oidc(&app, &cookie, &issuer.issuer).await;
    for change in [
        json!({"clientId": "other-client"}),
        json!({"clientSecret": "other-secret"}),
        json!({"issuer": format!("{}/other", issuer.issuer)}),
    ] {
        let reply = put_policy(&app, &cookie, json!({"oidc": change})).await;
        assert_eq!(reply.status, StatusCode::CONFLICT, "{change}");
    }
    let policy = send(
        &app,
        "GET",
        "/api/system/sign-in-policy",
        None,
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(policy.json()["oidc"]["clientId"], "formalys-parity-client");
    assert_eq!(policy.json()["oidc"]["enabled"], true);
    assert_eq!(policy.json()["oidc"]["tested"], true);
}

/// The header checks on their own: later steps would refuse these too.
#[test]
fn key_id_is_read_only_from_an_rs256_header() {
    use formalys::auth::{crypto::base64_url, jwks::jwt_kid};
    let token = |header: serde_json::Value| {
        format!(
            "{}.{}.{}",
            base64_url(header.to_string().as_bytes()),
            base64_url(b"{}"),
            base64_url(b"signature")
        )
    };
    assert_eq!(
        jwt_kid(&token(json!({"alg": "RS256", "kid": "k"}))).unwrap(),
        "k"
    );
    for header in [
        json!({"alg": "RS256"}),
        json!({"alg": "RS256", "kid": ""}),
        json!({"alg": "HS256", "kid": "k"}),
        json!({"alg": "RS512", "kid": "k"}),
        json!({"alg": "none", "kid": "k"}),
    ] {
        assert!(jwt_kid(&token(header.clone())).is_err(), "{header}");
    }
}

async fn access_link(app: &axum::Router, cookie: &str, token: &str) -> Reply {
    send(
        app,
        "POST",
        "/api/auth/access/session",
        Some(json!({})),
        Some(cookie),
        Some(token),
    )
    .await
}

#[tokio::test]
async fn an_access_link_finishes_only_in_the_session_that_confirmed_it() {
    let (issuer, dir, app, cookie) = ready_access("link-bound").await;
    let token = issuer.issue(access_claims(&issuer.issuer, AUD, OWNER, "access-owner"));
    let db = dir.path().join("web.db");

    // Another session of the same account.
    let other = login_owner(&app).await;
    link_provider(&app, &cookie, "access").await;
    let refused = access_link(&app, &other, &token).await;
    assert_eq!(refused.status, StatusCode::UNAUTHORIZED);
    assert_eq!(sqlite_i64(&db, "select count(*) from FW_Identity"), 0);

    // An intent an earlier release left without a binding.
    sqlite_exec(&db, "delete from FW_LinkBinding");
    let refused = access_link(&app, &cookie, &token).await;
    assert_eq!(refused.status, StatusCode::UNAUTHORIZED);

    // An expired intent.
    link_provider(&app, &cookie, "access").await;
    sqlite_exec(&db, "update FW_LinkIntent set expires_at=1");
    let refused = access_link(&app, &cookie, &token).await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    assert_eq!(refused.json()["code"], "sso_unlinked");

    // A new session after sign-out.
    link_provider(&app, &cookie, "access").await;
    send(
        &app,
        "POST",
        "/api/logout",
        Some(json!({})),
        Some(&cookie),
        None,
    )
    .await;
    let later = login_owner(&app).await;
    let refused = access_link(&app, &later, &token).await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    assert_eq!(sqlite_i64(&db, "select count(*) from FW_Identity"), 0);

    link_provider(&app, &later, "access").await;
    let linked = access_link(&app, &later, &token).await;
    assert_eq!(linked.status, StatusCode::OK);
    assert_eq!(sqlite_i64(&db, "select count(*) from FW_Identity"), 1);
    assert_eq!(sqlite_i64(&db, "select count(*) from FW_LinkBinding"), 0);
}

/// Starts the provider round trip of a link and returns the callback path and its cookie.
async fn oidc_link_round(app: &axum::Router, issuer: &Loopback, cookie: &str) -> (String, String) {
    let start = send(
        app,
        "GET",
        "/api/auth/oidc/start?link=1",
        None,
        Some(cookie),
        None,
    )
    .await;
    assert_eq!(start.status, StatusCode::TEMPORARY_REDIRECT);
    let location = start.headers.get("location").unwrap().to_str().unwrap();
    let query = location.split_once('?').unwrap().1;
    let value = |name: &str| {
        query
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .find(|(key, _)| *key == name)
            .unwrap()
            .1
            .to_string()
    };
    let code = issuer.post(
        "/test/authorize",
        &json!({
            "nonce": value("nonce"),
            "code_challenge": value("code_challenge"),
            "redirect_uri": format!("{ORIGIN}/api/auth/oidc/callback"),
            "client_id": "formalys-parity-client"
        }),
    )["code"]
        .as_str()
        .unwrap()
        .to_string();
    (
        format!(
            "/api/auth/oidc/callback?code={code}&state={}",
            value("state")
        ),
        format!("__Host-formalys-oidc={}", start.oidc_cookie().unwrap()),
    )
}

#[tokio::test]
async fn an_oidc_link_finishes_only_for_the_session_that_confirmed_it() {
    let issuer = Loopback::start();
    let dir = Dir::new("oidc-bound");
    init_local_password(dir.path());
    install_loopback_client(dir.path());
    let app = app(dir.path());
    let cookie = login_owner(&app).await;
    enable_oidc(&app, &cookie, &issuer.issuer).await;
    let db = dir.path().join("web.db");
    let other = login_owner(&app).await;

    // Another session cannot start the round trip.
    link_provider(&app, &cookie, "oidc").await;
    let refused = send(
        &app,
        "GET",
        "/api/auth/oidc/start?link=1",
        None,
        Some(&other),
        None,
    )
    .await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);

    // Another session confirms while the provider is open.
    let (callback, state_cookie) = oidc_link_round(&app, &issuer, &cookie).await;
    link_provider(&app, &other, "oidc").await;
    let refused = send_cookies(&app, "GET", &callback, &state_cookie).await;
    assert_eq!(refused.status, StatusCode::UNAUTHORIZED);

    // Sign-out ends it, also after a new confirmation in a new session.
    let (callback, state_cookie) = oidc_link_round(&app, &issuer, &other).await;
    send(
        &app,
        "POST",
        "/api/logout",
        Some(json!({})),
        Some(&other),
        None,
    )
    .await;
    let later = login_owner(&app).await;
    link_provider(&app, &later, "oidc").await;
    let refused = send_cookies(&app, "GET", &callback, &state_cookie).await;
    assert_eq!(refused.status, StatusCode::UNAUTHORIZED);

    // An expired intent.
    let (callback, state_cookie) = oidc_link_round(&app, &issuer, &later).await;
    sqlite_exec(&db, "update FW_LinkIntent set expires_at=1");
    let refused = send_cookies(&app, "GET", &callback, &state_cookie).await;
    assert_eq!(refused.status, StatusCode::UNAUTHORIZED);
    assert_eq!(sqlite_i64(&db, "select count(*) from FW_Identity"), 0);

    // The callback itself carries no session cookie.
    link_provider(&app, &later, "oidc").await;
    let (callback, state_cookie) = oidc_link_round(&app, &issuer, &later).await;
    let linked = send_cookies(&app, "GET", &callback, &state_cookie).await;
    assert_eq!(
        linked.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&linked.body)
    );
    assert_eq!(sqlite_i64(&db, "select count(*) from FW_Identity"), 1);
}
