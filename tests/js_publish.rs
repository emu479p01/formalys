//! Publishing script code: a program that does not load, a banned global, and
//! reloading a new revision without registering the old handlers again.
#[path = "common/auth.rs"]
mod auth;
#[path = "common/js.rs"]
mod js;

use auth::*;
use axum::http::StatusCode;
use js::*;
use serde_json::{Value, json};

fn rules(code: &str) -> Value {
    json!({"kind":"script","name":"SALES_Rules","app":"sales","model":"Base","layer":"DEV","code":code})
}

/// The publish must be refused, and the refusal names the artifact and the line.
async fn refused(label: &str, code: &str) -> String {
    let (_dir, app, owner) = owner_site(label).await;
    let made = send(
        &app,
        "POST",
        "/api/designer/artifacts",
        Some(rules(code)),
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(
        made.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        String::from_utf8_lossy(&made.body)
    );
    assert_eq!(made.json()["code"], "script_refused");
    made.json()["error"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn a_script_with_a_syntax_error_is_refused_with_its_line() {
    let message = refused("publish-syntax", "const ok = 1;\nconst broken = ;\n").await;
    assert!(
        message.contains("SALES_Rules") && message.contains("line 2"),
        "{message}"
    );
}

#[tokio::test]
async fn kernel_db_is_refused_at_publication_with_the_line() {
    let message = refused(
        "publish-kernel-db",
        "const x = 1;\nkernel.db.query('SELECT 1');\n",
    )
    .await;
    assert!(
        message.contains("SALES_Rules")
            && message.contains("line 2")
            && message.contains("kernel.db"),
        "{message}"
    );
}

#[tokio::test]
async fn node_modules_and_network_globals_are_refused_at_publication() {
    for code in [
        "const fs = require('fs');",
        "process.exit(1);",
        "fetch('https://example.test/');",
        "const b = Buffer.from('x');",
    ] {
        let message = refused("publish-banned", code).await;
        assert!(
            message.contains("SALES_Rules") && message.contains("line 1"),
            "{code}: {message}"
        );
    }
}

#[tokio::test]
async fn a_new_revision_replaces_the_old_handlers_and_does_not_add_to_them() {
    let (_dir, app, owner) = owner_site("publish-reload").await;
    publish(
        &app,
        &owner,
        rules("kernel.events.on('SALES_Customer', 'onInserting', (e) => { e.record.set('name', e.record.get('name') + '!'); });"),
    )
    .await;
    let first = record(&app, &owner, "SALES_Customer", json!({"name": "a"})).await;
    assert_eq!(
        first.json()["name"],
        "a!",
        "{}",
        String::from_utf8_lossy(&first.body)
    );

    let replaced = send(
        &app,
        "PUT",
        "/api/designer/artifacts/script/SALES_Rules?app=sales&model=Base",
        Some(rules("kernel.events.on('SALES_Customer', 'onInserting', (e) => { e.record.set('name', e.record.get('name') + '?'); });")),
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(
        replaced.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&replaced.body)
    );

    let second = record(&app, &owner, "SALES_Customer", json!({"name": "b"})).await;
    assert_eq!(
        second.json()["name"],
        "b?",
        "{}",
        String::from_utf8_lossy(&second.body)
    );
}

#[tokio::test]
async fn an_async_event_handler_is_refused_at_publication() {
    let message = refused(
        "publish-async-event",
        "kernel.events.on('SALES_Customer', 'onInserting', async (e) => { });",
    )
    .await;
    assert!(
        message.contains("SALES_Rules") && message.contains("line"),
        "{message}"
    );
}
