//! Password hashing limits. One test: the hashing slots are process-wide, so
//! these checks live in their own binary and run one after another.
#[path = "common/auth.rs"]
mod common;

use axum::http::StatusCode;
use common::*;
use formalys::{auth::crypto, server};
use serde_json::json;
use std::time::Duration;

#[test]
fn hashing_is_bounded_and_runs_after_the_setup_code_check() {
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
        for _ in 0..crypto::HASH_MAX_WAITERS {
            waiters.push(tokio::spawn(crypto::hash_password_async(PASSWORD.into())));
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
