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
async fn setup_code_exhaustion_and_reissue_and_short_password() {
    let dir = Dir::new("setup-exhaust");
    let code = init_local_code(dir.path());
    let app = app(dir.path());
    for _ in 0..10 {
        let guessed = send(
            &app,
            "POST",
            "/api/setup/complete",
            Some(json!({"code": "AAAAA-BBBBB", "email": OWNER, "password": PASSWORD})),
            None,
            None,
        )
        .await;
        assert!(
            guessed.status == StatusCode::FORBIDDEN || guessed.status == StatusCode::GONE,
            "{}",
            guessed.status
        );
    }
    let exhausted = send(
        &app,
        "POST",
        "/api/setup/complete",
        Some(json!({"code": code, "email": OWNER, "password": PASSWORD})),
        None,
        None,
    )
    .await;
    assert_eq!(exhausted.status, StatusCode::GONE);
    let exhausted_body = String::from_utf8_lossy(&exhausted.body);
    assert!(
        !exhausted_body.contains("setup-code") && !exhausted_body.contains("instance"),
        "{exhausted_body}"
    );
    let checked = run_cmd(&["check", "--state-dir", dir.path().to_str().unwrap()]).unwrap();
    assert!(
        checked.contains("formalys-web instance setup-code --state-dir"),
        "{checked}"
    );
    let reissued = run_cmd(&["setup-code", "--state-dir", dir.path().to_str().unwrap()]).unwrap();
    assert!(!reissued.is_empty());
    let short = send(
        &app,
        "POST",
        "/api/setup/complete",
        Some(json!({"code": reissued, "email": OWNER, "password": "short"})),
        None,
        None,
    )
    .await;
    assert_eq!(short.status, StatusCode::BAD_REQUEST);
    let done = send(
        &app,
        "POST",
        "/api/setup/complete",
        Some(json!({"code": reissued, "email": OWNER, "password": PASSWORD})),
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
}

#[tokio::test]
async fn change_password_rotates_the_session_and_is_audited() {
    let dir = Dir::new("change-password");
    init_local_password(dir.path());
    let app = app(dir.path());
    let first = login_owner(&app).await;
    let second = send(
        &app,
        "POST",
        "/api/login",
        Some(json!({"email": OWNER, "password": PASSWORD})),
        None,
        None,
    )
    .await
    .cookie()
    .unwrap();
    let denied = send(
        &app,
        "POST",
        "/api/account/change-password",
        Some(
            json!({"currentPassword": "wrong-password-value", "newPassword": "new-correct-horse"}),
        ),
        Some(&first),
        None,
    )
    .await;
    assert_eq!(denied.status, StatusCode::FORBIDDEN);
    let changed = send(
        &app,
        "POST",
        "/api/account/change-password",
        Some(json!({"currentPassword": PASSWORD, "newPassword": "new-correct-horse"})),
        Some(&first),
        None,
    )
    .await;
    assert_eq!(
        changed.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&changed.body)
    );
    let rotated = changed.cookie().expect("rotated session");
    assert_ne!(rotated, first);
    let old = send(&app, "GET", "/api/me", None, Some(&first), None).await;
    assert_eq!(old.status, StatusCode::UNAUTHORIZED);
    let other = send(&app, "GET", "/api/me", None, Some(&second), None).await;
    assert_eq!(other.status, StatusCode::UNAUTHORIZED);
    let me = send(&app, "GET", "/api/me", None, Some(&rotated), None).await;
    assert_eq!(me.status, StatusCode::OK);
    assert_eq!(me.json()["capabilities"]["changePassword"], true);
    let old_login = send(
        &app,
        "POST",
        "/api/login",
        Some(json!({"email": OWNER, "password": PASSWORD})),
        None,
        None,
    )
    .await;
    assert_eq!(old_login.status, StatusCode::UNAUTHORIZED);
    let new_login = send(
        &app,
        "POST",
        "/api/login",
        Some(json!({"email": OWNER, "password": "new-correct-horse"})),
        None,
        None,
    )
    .await;
    assert_eq!(new_login.status, StatusCode::OK);
    let db = dir.path().join("web.db");
    let out = std::process::Command::new("python3")
        .args([
            "-c",
            "import sqlite3,sys; c=sqlite3.connect(sys.argv[1]); print(c.execute(\"select count(*) from FW_AuthAudit where operation='password.change' and outcome='success'\").fetchone()[0]); print(c.execute(\"select count(*) from FW_AuthAudit where operation='password.change' and outcome='denied'\").fetchone()[0])",
            db.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines, ["1", "1"], "{text}");
}

#[tokio::test]
async fn change_password_stays_available_when_sso_is_enabled() {
    let issuer = Loopback::start();
    let dir = Dir::new("change-password-sso");
    init_local_password(dir.path());
    install_loopback_client(dir.path());
    let app = app(dir.path());
    let cookie = login_owner(&app).await;
    enable_access(&app, &cookie, &issuer.issuer, "formalys-parity-aud").await;
    let changed = send(
        &app,
        "POST",
        "/api/account/change-password",
        Some(json!({"currentPassword": PASSWORD, "newPassword": "sso-still-has-password"})),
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
}

#[tokio::test]
async fn remote_failures_do_not_lock_the_owner_from_another_source() {
    let dir = Dir::new("pair-lock");
    init_local_password(dir.path());
    let app = app(dir.path());
    for _ in 0..50 {
        let denied = send_from(
            &app,
            "POST",
            "/api/login",
            Some(json!({"email": OWNER, "password": "wrong-password-value"})),
            None,
            None,
            Some("203.0.113.10"),
        )
        .await;
        assert_eq!(denied.status, StatusCode::UNAUTHORIZED);
    }
    let owner_other = send_from(
        &app,
        "POST",
        "/api/login",
        Some(json!({"email": OWNER, "password": PASSWORD})),
        None,
        None,
        Some("198.51.100.20"),
    )
    .await;
    assert_eq!(
        owner_other.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&owner_other.body)
    );
    let owner_same = send_from(
        &app,
        "POST",
        "/api/login",
        Some(json!({"email": OWNER, "password": PASSWORD})),
        None,
        None,
        Some("203.0.113.10"),
    )
    .await;
    assert_eq!(owner_same.status, StatusCode::UNAUTHORIZED);
    let db = dir.path().join("web.db");
    let status = std::process::Command::new("python3")
        .args([
            "-c",
            "import sqlite3,sys; c=sqlite3.connect(sys.argv[1]); c.execute('update FW_LoginLock set locked_until=1'); c.execute('update FW_SourceBackoff set locked_until=1'); c.commit()",
            db.to_str().unwrap(),
        ])
        .status()
        .unwrap();
    assert!(status.success());
    let after_wait = send_from(
        &app,
        "POST",
        "/api/login",
        Some(json!({"email": OWNER, "password": PASSWORD})),
        None,
        None,
        Some("203.0.113.10"),
    )
    .await;
    assert_eq!(
        after_wait.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&after_wait.body)
    );
    let sprayed = std::process::Command::new("python3")
        .args([
            "-c",
            "import sqlite3,sys,time; c=sqlite3.connect(sys.argv[1]); now=int(time.time()); c.execute('insert into FW_LoginLock(email,source,failures,last_failure_at,locked_until) values(?,?,?,?,NULL)', ('spray@example.test','203.0.113.10',1, now-1000)); c.commit(); print(c.execute('select count(*) from FW_LoginLock where email=?', ('spray@example.test',)).fetchone()[0])",
            db.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&sprayed.stdout).trim(), "1");
    let _ = send_from(
        &app,
        "POST",
        "/api/login",
        Some(json!({"email": "nobody@example.test", "password": "wrong-password-value"})),
        None,
        None,
        Some("198.51.100.20"),
    )
    .await;
    let pruned = std::process::Command::new("python3")
        .args([
            "-c",
            "import sqlite3,sys; c=sqlite3.connect(sys.argv[1]); print(c.execute('select count(*) from FW_LoginLock where email=?', ('spray@example.test',)).fetchone()[0])",
            db.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&pruned.stdout).trim(), "0");
}

#[tokio::test]
async fn change_password_and_link_confirm_lock_per_session() {
    let issuer = Loopback::start();
    let dir = Dir::new("confirm-lock");
    init_local_password(dir.path());
    install_loopback_client(dir.path());
    let app = app(dir.path());
    // Linking needs an enabled provider.
    let first = login_owner(&app).await;
    enable_access(&app, &first, &issuer.issuer, "formalys-parity-aud").await;
    let second = login_owner(&app).await;
    let link = |cookie: String, password: &'static str| {
        let app = app.clone();
        async move {
            send(
                &app,
                "POST",
                "/api/account/identities/link",
                Some(json!({"password": password, "provider": "access"})),
                Some(&cookie),
                None,
            )
            .await
            .status
        }
    };
    let change = |cookie: String, password: &'static str| {
        let app = app.clone();
        async move {
            send(
                &app,
                "POST",
                "/api/account/change-password",
                Some(json!({"currentPassword": password, "newPassword": "new-correct-horse"})),
                Some(&cookie),
                None,
            )
            .await
            .status
        }
    };
    let wrong = "wrong-password-value";
    // Wrong link confirmations alone lock this session, for both routes.
    for _ in 0..5 {
        assert_eq!(link(first.clone(), wrong).await, StatusCode::UNAUTHORIZED);
    }
    assert_eq!(
        link(first.clone(), PASSWORD).await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(change(first.clone(), PASSWORD).await, StatusCode::FORBIDDEN);
    // Another session of the same account is not locked.
    assert_eq!(link(second.clone(), PASSWORD).await, StatusCode::OK);
    // Wrong password changes lock linking too.
    for _ in 0..5 {
        assert_eq!(change(second.clone(), wrong).await, StatusCode::FORBIDDEN);
    }
    assert_eq!(
        link(second.clone(), PASSWORD).await,
        StatusCode::UNAUTHORIZED
    );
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

fn source_locked_until(db: &std::path::Path, source: &str) -> Option<i64> {
    use rusqlite::OptionalExtension;
    let conn = rusqlite::Connection::open(db).unwrap();
    conn.query_row(
        "SELECT locked_until FROM FW_SourceBackoff WHERE source=?1",
        [source],
        |row| row.get::<_, Option<i64>>(0),
    )
    .optional()
    .unwrap()
    .flatten()
}

/// Five colleagues behind one address, two mistakes each, do not delay a sixth.
#[tokio::test]
async fn one_office_behind_one_address_is_not_delayed_by_five_colleagues() {
    let dir = Dir::new("office-source");
    init_local_password(dir.path());
    let app = app(dir.path());
    let office = "203.0.113.40";
    for colleague in 1..=5 {
        for attempt in 1..=2 {
            let denied = send_from(
                &app,
                "POST",
                "/api/login",
                Some(json!({
                    "email": format!("colleague{colleague}@example.test"),
                    "password": format!("wrong-password-{attempt}")
                })),
                None,
                None,
                Some(office),
            )
            .await;
            assert_eq!(denied.status, StatusCode::UNAUTHORIZED);
        }
    }
    let sixth = send_from(
        &app,
        "POST",
        "/api/login",
        Some(json!({"email": OWNER, "password": PASSWORD})),
        None,
        None,
        Some(office),
    )
    .await;
    assert_eq!(
        sixth.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&sixth.body)
    );
}

/// One address trying one password on many accounts is slowed from the
/// thirtieth failure. The account lock of five stays per account and address.
#[tokio::test]
async fn one_address_guessing_across_accounts_is_slowed_from_thirty_failures() {
    let dir = Dir::new("spray-source");
    init_local_password(dir.path());
    let app = app(dir.path());
    let db = dir.path().join("web.db");
    let attacker = "203.0.113.41";
    for guess in 1..=29 {
        let denied = send_from(
            &app,
            "POST",
            "/api/login",
            Some(json!({
                "email": format!("guess{guess}@example.test"),
                "password": "wrong-password-value"
            })),
            None,
            None,
            Some(attacker),
        )
        .await;
        assert_eq!(denied.status, StatusCode::UNAUTHORIZED);
    }
    assert_eq!(
        source_locked_until(&db, attacker),
        None,
        "29 failures from one address must not delay it"
    );
    let before_delay = send_from(
        &app,
        "POST",
        "/api/login",
        Some(json!({"email": OWNER, "password": PASSWORD})),
        None,
        None,
        Some(attacker),
    )
    .await;
    assert_eq!(
        before_delay.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&before_delay.body)
    );
    let thirtieth = send_from(
        &app,
        "POST",
        "/api/login",
        Some(json!({"email": "guess30@example.test", "password": "wrong-password-value"})),
        None,
        None,
        Some(attacker),
    )
    .await;
    assert_eq!(thirtieth.status, StatusCode::UNAUTHORIZED);
    assert!(
        source_locked_until(&db, attacker).is_some(),
        "the thirtieth failure starts the address delay"
    );
    // Hold the delay open so this check does not depend on the clock.
    {
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute(
            "UPDATE FW_SourceBackoff SET locked_until=?1 WHERE source=?2",
            rusqlite::params![now() + 600, attacker],
        )
        .unwrap();
    }
    let slowed = send_from(
        &app,
        "POST",
        "/api/login",
        Some(json!({"email": OWNER, "password": PASSWORD})),
        None,
        None,
        Some(attacker),
    )
    .await;
    assert_eq!(
        slowed.status,
        StatusCode::UNAUTHORIZED,
        "a correct password from the slowed address is refused"
    );
    let elsewhere = send_from(
        &app,
        "POST",
        "/api/login",
        Some(json!({"email": OWNER, "password": PASSWORD})),
        None,
        None,
        Some("198.51.100.41"),
    )
    .await;
    assert_eq!(
        elsewhere.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&elsewhere.body)
    );
}
