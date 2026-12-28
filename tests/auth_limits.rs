//! Password checks take turns for each lock key, wrong setup codes are counted
//! per address, and an owner's password reset needs a recent password sign-in.
#[path = "common/auth.rs"]
mod auth;

use auth::*;
use axum::http::StatusCode;
use formalys::auth::recheck::seam;
use rusqlite::Connection;
use serde_json::{Value, json};

const WRONG: &str = "wrong-password-value";
const PARALLEL: usize = 16;

fn count(dir: &Dir, sql: &str) -> i64 {
    Connection::open(dir.path().join("web.db"))
        .unwrap()
        .query_row(sql, [], |row| row.get(0))
        .unwrap()
}

/// The same request sent many times at once from one address.
async fn at_once(
    app: &axum::Router,
    path: &'static str,
    body: Value,
    cookie: Option<&str>,
    source: &'static str,
) -> Vec<Reply> {
    let requests: Vec<_> = (0..PARALLEL)
        .map(|_| {
            let app = app.clone();
            let body = body.clone();
            let cookie = cookie.map(str::to_string);
            tokio::spawn(async move {
                send_from(
                    &app,
                    "POST",
                    path,
                    Some(body),
                    cookie.as_deref(),
                    None,
                    Some(source),
                )
                .await
            })
        })
        .collect();
    let mut replies = Vec::new();
    for request in requests {
        replies.push(request.await.unwrap());
    }
    replies
}

#[tokio::test]
async fn parallel_wrong_passwords_stop_at_the_lock() {
    let dir = Dir::new("parallel-wrong");
    init_local_password(dir.path());
    let app = app(dir.path());
    let body = json!({"email": OWNER, "password": WRONG});
    for reply in at_once(&app, "/api/login", body, None, "192.0.2.10").await {
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    }
    assert_eq!(count(&dir, "SELECT failures FROM FW_LoginLock"), 5);
    assert_eq!(count(&dir, "SELECT failures FROM FW_AccountBackoff"), 5);
    assert_eq!(count(&dir, "SELECT failures FROM FW_SourceBackoff"), 5);
}

#[tokio::test]
async fn parallel_correct_sign_ins_all_succeed() {
    let dir = Dir::new("parallel-right");
    init_local_password(dir.path());
    let app = app(dir.path());
    let body = json!({"email": OWNER, "password": PASSWORD});
    for reply in at_once(&app, "/api/login", body, None, "192.0.2.11").await {
        assert_eq!(reply.status, StatusCode::OK);
    }
    assert_eq!(count(&dir, "SELECT count(*) FROM FW_LoginLock"), 0);
}

#[tokio::test]
async fn parallel_wrong_current_passwords_stop_at_the_lock() {
    let dir = Dir::new("parallel-confirm");
    init_local_password(dir.path());
    let app = app(dir.path());
    let session = login_owner(&app).await;
    let body = json!({"currentPassword": WRONG, "newPassword": "another-password-12"});
    for reply in at_once(
        &app,
        "/api/account/change-password",
        body,
        Some(&session),
        "192.0.2.12",
    )
    .await
    {
        assert_eq!(reply.status, StatusCode::FORBIDDEN);
        assert_eq!(reply.json()["code"], "wrong_password");
    }
    assert_eq!(count(&dir, "SELECT failures FROM FW_ConfirmLock"), 5);
}

#[tokio::test]
async fn wrong_setup_codes_block_only_their_own_address() {
    const FIRST: &str = "192.0.2.20";
    const SECOND: &str = "192.0.2.21";
    let dir = Dir::new("setup-address");
    let code = init_local_code(dir.path());
    let app = app(dir.path());
    let complete = |code: String, source: &'static str| {
        let app = app.clone();
        async move {
            let body = json!({"code": code, "email": OWNER, "password": PASSWORD});
            send_from(
                &app,
                "POST",
                "/api/setup/complete",
                Some(body),
                None,
                None,
                Some(source),
            )
            .await
        }
    };
    for _ in 0..10 {
        let wrong = complete("AAAAA-BBBBB".into(), FIRST).await;
        assert_eq!(wrong.json()["code"], "invalid_code");
    }
    for code in ["AAAAA-BBBBB".to_string(), code.clone()] {
        let blocked = complete(code, FIRST).await;
        assert_eq!(blocked.status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(blocked.json()["code"], "setup_blocked");
    }
    assert_eq!(
        count(&dir, "SELECT setup_failures FROM FW_PendingSetup"),
        10
    );
    let wrong = complete("AAAAA-BBBBB".into(), SECOND).await;
    assert_eq!(wrong.json()["code"], "invalid_code");

    // A new code starts with clean counts.
    let reissued = run_cmd(&["setup-code", "--state-dir", dir.path().to_str().unwrap()]).unwrap();
    assert_eq!(count(&dir, "SELECT count(*) FROM FW_LoginLock"), 0);
    for _ in 0..10 {
        complete("AAAAA-BBBBB".into(), FIRST).await;
    }
    let done = complete(reissued, SECOND).await;
    assert_eq!(done.status, StatusCode::OK);
    assert_eq!(count(&dir, "SELECT count(*) FROM FW_LoginLock"), 0);
}

#[tokio::test]
async fn owner_password_reset_needs_a_recent_password_and_another_account() {
    let dir = Dir::new("reset-fresh");
    init_local_password(dir.path());
    let app = app(dir.path());
    let owner = login_owner(&app).await;
    let made = send(
        &app,
        "POST",
        "/api/system/security/users",
        Some(json!({"email": "member@example.test", "password": "member-password-12"})),
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(made.status, StatusCode::CREATED);
    let member = made.json()["id"].as_i64().unwrap();
    let reset = |id: i64, cookie: String| {
        let app = app.clone();
        async move {
            send(
                &app,
                "POST",
                &format!("/api/system/security/users/{id}/reset-password"),
                Some(json!({"newPassword": "another-password-12"})),
                Some(&cookie),
                None,
            )
            .await
        }
    };

    let own = reset(1, owner.clone()).await;
    assert_eq!(own.status, StatusCode::CONFLICT);
    assert_eq!(own.json()["code"], "owner_password");
    assert!(
        own.json()["error"]
            .as_str()
            .unwrap()
            .contains("Change password")
    );
    // Nothing changed: the session lives and the password still signs in.
    let me = send(&app, "GET", "/api/me", None, Some(&owner), None).await;
    assert_eq!(me.status, StatusCode::OK);
    login_owner(&app).await;

    Connection::open(dir.path().join("web.db"))
        .unwrap()
        .execute("UPDATE FW_Session SET signed_in_at=signed_in_at-3600", [])
        .unwrap();
    let stale = reset(member, owner).await;
    assert_eq!(stale.status, StatusCode::FORBIDDEN);
    assert_eq!(stale.json()["code"], "reauth_required");

    let fresh = login_owner(&app).await;
    assert_eq!(reset(member, fresh).await.status, StatusCode::OK);
}

#[tokio::test]
async fn a_session_that_ended_while_the_request_waited_changes_nothing() {
    let dir = Dir::new("ended-session");
    init_local_password(dir.path());
    let app = app(dir.path());
    let owner = login_owner(&app).await;
    let made = send(
        &app,
        "POST",
        "/api/system/security/users",
        Some(json!({"email": "member@example.test", "password": "member-password-12"})),
        Some(&owner),
        None,
    )
    .await;
    let member = made.json()["id"].as_i64().unwrap();
    let before: String = Connection::open(dir.path().join("web.db"))
        .unwrap()
        .query_row(
            "SELECT password_hash FROM FW_Credential WHERE account_id=?",
            [member],
            |row| row.get(0),
        )
        .unwrap();
    for (point, path, body) in [
        (
            "users.reset_password",
            format!("/api/system/security/users/{member}/reset-password"),
            json!({"newPassword": "another-password-12"}),
        ),
        (
            "view_token.create",
            "/api/system/view-tokens".to_string(),
            json!({"name": "n", "views": ["ANY_View"]}),
        ),
    ] {
        let session = login_owner(&app).await;
        seam::set(dir.path(), move |at, db| {
            if at == point {
                db.execute("DELETE FROM FW_Session", []).unwrap();
            }
        });
        let reply = send(&app, "POST", &path, Some(body), Some(&session), None).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{point}");
    }
    let after: String = Connection::open(dir.path().join("web.db"))
        .unwrap()
        .query_row(
            "SELECT password_hash FROM FW_Credential WHERE account_id=?",
            [member],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(after, before);
    assert_eq!(count(&dir, "SELECT count(*) FROM FW_ViewToken"), 0);
}
