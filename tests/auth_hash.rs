//! Password hashing limits. The hashing slots are process-wide, so these
//! checks live in their own binary and run one after another.
#[path = "common/auth.rs"]
mod common;

use axum::http::StatusCode;
use common::*;
use formalys::{
    auth::crypto::{self, HashClient},
    server,
};
use serde_json::json;
use std::time::Duration;

static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn hashing_is_bounded_and_runs_after_the_setup_code_check() {
    let _serial = SERIAL.lock().unwrap_or_else(|err| err.into_inner());
    let dir = Dir::new("hash");
    let code = init_local_code(dir.path());
    // One blocking thread: a queue that parks blocking threads would stop the database.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(1)
        .build()
        .unwrap();
    runtime.block_on(async {
        let state = server::load_app(dir.path()).unwrap();
        let app = app(dir.path());
        let held = crypto::hold_hash_slots().await;
        let body = |code: &str| json!({"code": code, "email": OWNER, "password": PASSWORD});

        let wrong = tokio::time::timeout(
            Duration::from_secs(5),
            send(
                &app,
                "POST",
                "/api/setup/complete",
                Some(body("AAAAA-BBBBB")),
                None,
                None,
            ),
        )
        .await
        .expect("a wrong code is refused without hashing");
        assert_eq!(wrong.status, StatusCode::FORBIDDEN);

        let mut waiters = Vec::new();
        for n in 0..crypto::HASH_MAX_WAITERS {
            waiters.push(tokio::spawn(crypto::hash_password_async(
                HashClient::source(&format!("192.0.2.{n}")),
                PASSWORD.into(),
            )));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        tokio::time::timeout(Duration::from_secs(5), state.db(|_| Ok(())))
            .await
            .expect("queued hashing leaves the database usable")
            .unwrap();

        let full = tokio::time::timeout(
            Duration::from_secs(5),
            send(
                &app,
                "POST",
                "/api/setup/complete",
                Some(body(&code)),
                None,
                None,
            ),
        )
        .await
        .expect("a full queue answers at once");
        assert_eq!(full.status, StatusCode::SERVICE_UNAVAILABLE);

        // A dropped request leaves the queue.
        for waiter in waiters {
            waiter.abort();
            let _ = waiter.await;
        }
        drop(held);
        let done = send(
            &app,
            "POST",
            "/api/setup/complete",
            Some(body(&code)),
            None,
            None,
        )
        .await;
        assert_eq!(done.status, StatusCode::OK);
    });
}

/// Source A floods sign-in while every shared slot is busy. The owner still
/// signs in from source B, and a signed-in person can still change the password.
#[test]
fn one_source_cannot_starve_the_others() {
    let _serial = SERIAL.lock().unwrap_or_else(|err| err.into_inner());
    let dir = Dir::new("hash-flood");
    init_local_password(dir.path());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let app = app(dir.path());
        let session = login_owner(&app).await;
        let held = crypto::hold_hash_slots().await;
        let flood: Vec<_> = (0..80)
            .map(|n| {
                let app = app.clone();
                tokio::spawn(async move {
                    send_from(
                        &app,
                        "POST",
                        "/api/login",
                        Some(json!({"email": format!("x{n}@example.test"), "password": "wrong-password-value"})),
                        None,
                        None,
                        Some("203.0.113.10"),
                    )
                    .await
                    .status
                })
            })
            .collect();
        tokio::time::sleep(Duration::from_millis(500)).await;
        let turned_away = flood.iter().filter(|task| task.is_finished()).count();
        assert_eq!(turned_away, 80 - crypto::HASH_PER_CLIENT);

        let changed = tokio::time::timeout(
            Duration::from_secs(10),
            send(
                &app,
                "POST",
                "/api/account/change-password",
                Some(json!({"currentPassword": PASSWORD, "newPassword": PASSWORD})),
                Some(&session),
                None,
            ),
        )
        .await
        .expect("a signed-in person has reserved capacity");
        assert_eq!(changed.status, StatusCode::OK);

        let owner = {
            let app = app.clone();
            tokio::spawn(async move {
                send_from(
                    &app,
                    "POST",
                    "/api/login",
                    Some(json!({"email": OWNER, "password": PASSWORD})),
                    None,
                    None,
                    Some("198.51.100.20"),
                )
                .await
            })
        };
        tokio::time::sleep(Duration::from_millis(200)).await;
        drop(held);
        assert_eq!(owner.await.unwrap().status, StatusCode::OK);
        for task in flood {
            let status = task.await.unwrap();
            assert!(
                status == StatusCode::UNAUTHORIZED || status == StatusCode::SERVICE_UNAVAILABLE,
                "{status}"
            );
        }
    });
}

/// A locked source is answered exactly like a wrong password, without hashing.
#[test]
fn a_locked_source_takes_no_hashing_slot() {
    let _serial = SERIAL.lock().unwrap_or_else(|err| err.into_inner());
    let dir = Dir::new("hash-locked");
    init_local_password(dir.path());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let app = app(dir.path());
        let attempt = || {
            send_from(
                &app,
                "POST",
                "/api/login",
                Some(json!({"email": OWNER, "password": "wrong-password-value"})),
                None,
                None,
                Some("203.0.113.10"),
            )
        };
        let mut wrong = None;
        for _ in 0..crypto::LOGIN_MAX_FAILURES {
            wrong = Some(attempt().await);
        }
        let wrong = wrong.unwrap();
        let held = crypto::hold_hash_slots().await;
        let locked = tokio::time::timeout(Duration::from_secs(5), attempt())
            .await
            .expect("a locked source is refused without a hashing slot");
        assert_eq!(locked.status, wrong.status);
        assert_eq!(locked.body, wrong.body);
        drop(held);
    });
}
