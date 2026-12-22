//! Async functions: other people keep saving while a call waits on a service,
//! and rights revoked during the wait stop the call before its next write.
#[path = "common/auth.rs"]
mod auth;
#[path = "common/js.rs"]
mod js;

use auth::*;
use axum::http::StatusCode;
use formalys::js::test_seam;
use js::*;
use serde_json::{Value, json};
use std::{net::TcpListener, thread, time::Duration};

/// Waits on a local server that never answers for about three seconds, then
/// writes one record, as the member's rights allow.
fn wait_then_write() -> Value {
    json!({"kind":"function","name":"SALES_WaitWrite","app":"sales","model":"Base","layer":"DEV",
        "label":"Wait","executionMode":"async",
        "code":"try { await services.http.request(args); } catch (e) {} ctx.newRecord('SALES_Customer', { name: 'late' }).insert(); return { ok: true };"})
}

fn silent_server() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    thread::spawn(move || {
        if let Ok((socket, _)) = listener.accept() {
            thread::sleep(Duration::from_secs(3));
            drop(socket);
        }
    });
    test_seam::map_host("wait.example.test", &[address]);
    test_seam::allow(address);
    format!("http://wait.example.test:{}/", address.port())
}

/// The function, a privilege for it, and a role that also holds the table rights.
async fn publish_wait(app: &axum::Router, owner: &str) {
    publish(app, owner, wait_then_write()).await;
    publish(
        app,
        owner,
        json!({"kind":"privilege","name":"SALES_Wait","app":"sales","model":"Base","layer":"DEV",
            "functions":["SALES_WaitWrite"]}),
    )
    .await;
    publish(
        app,
        owner,
        json!({"kind":"role","name":"SALES_Waiter","app":"sales","model":"Base","layer":"DEV",
            "privileges":["SALES_Wait","SALES_All"]}),
    )
    .await;
}

#[tokio::test]
async fn another_person_saves_while_an_async_call_waits() {
    let (_dir, app, owner) = owner_site("async-parallel").await;
    publish_wait(&app, &owner).await;
    let url = silent_server();
    let (_id, waiting) = member(
        &app,
        &owner,
        "waiter@example.test",
        &["SALES_Waiter"],
        open_access(),
    )
    .await;
    let caller = app.clone();
    let running = tokio::spawn(async move {
        let reply = call(&caller, &waiting, "SALES_WaitWrite", json!({"url": url})).await;
        reply.status
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!running.is_finished(), "the call should still be waiting");
    let saved = record(&app, &owner, "SALES_Customer", json!({"name": "meanwhile"})).await;
    assert_eq!(
        saved.status,
        StatusCode::CREATED,
        "{}",
        String::from_utf8_lossy(&saved.body)
    );
    assert!(
        !running.is_finished(),
        "the save should finish while the call waits"
    );
    assert_eq!(running.await.unwrap(), StatusCode::OK);
}

#[tokio::test]
async fn revoking_the_session_during_a_wait_stops_the_next_write() {
    let (_dir, app, owner) = owner_site("async-revoke").await;
    publish_wait(&app, &owner).await;
    let url = silent_server();
    let (id, waiting) = member(
        &app,
        &owner,
        "revoked@example.test",
        &["SALES_Waiter"],
        open_access(),
    )
    .await;
    let caller = app.clone();
    let running = tokio::spawn({
        let waiting = waiting.clone();
        async move { call(&caller, &waiting, "SALES_WaitWrite", json!({"url": url})).await }
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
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
    let finished = running.await.unwrap();
    assert_eq!(
        finished.status,
        StatusCode::NOT_FOUND,
        "{}",
        String::from_utf8_lossy(&finished.body)
    );
    let list = send(
        &app,
        "GET",
        "/api/data/SALES_Customer",
        None,
        Some(&owner),
        None,
    )
    .await;
    let names: Vec<Value> = list.json()["data"].as_array().cloned().unwrap_or_default();
    assert!(
        names.iter().all(|row| row["name"] != "late"),
        "a write happened after revocation"
    );
}

#[tokio::test]
async fn a_timed_out_transaction_reports_its_limit_and_rolls_back() {
    let (_dir, app, owner) = owner_site("action-timeout").await;
    publish(&app, &owner, json!({
        "kind":"function","name":"SALES_Timeout","app":"sales","model":"Base","layer":"DEV",
        "code":"ctx.newRecord('SALES_Customer', { name: 'discarded' }).insert(); while (true) {}"
    })).await;
    let response = call(&app, &owner, "SALES_Timeout", json!({})).await;
    assert_eq!(response.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(
        response.json(),
        json!({
            "code":"script_timeout",
            "error":"The function exceeded its 2-second CPU time limit. Nothing was saved for this transaction."
        })
    );
    let records = send(
        &app,
        "GET",
        "/api/data/SALES_Customer",
        None,
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(records.status, StatusCode::OK);
    assert!(!records.json().to_string().contains("discarded"));
}
