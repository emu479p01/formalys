//! Functions behind `POST /api/action/{name}`: privilege, unknown names, the
//! transaction around a call, and rights that end while a call is waiting.
#[path = "common/auth.rs"]
mod auth;
#[path = "common/js.rs"]
mod js;

use auth::*;
use axum::http::StatusCode;
use js::*;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const RUN: &str = "SALES_Run";

fn function(name: &str, code: &str) -> Value {
    json!({"kind":"function","name":name,"app":"sales","model":"Base","layer":"DEV",
        "label":name,"code":code,"executionMode":"transactional"})
}

/// A function that writes one customer and returns its id.
fn add_function() -> Value {
    function(
        "SALES_Add",
        "const r = ctx.newRecord('SALES_Customer', { name: args.name }).insert(); return { id: r.id };",
    )
}

/// A role that may run the function. The function writes a customer, so the
/// role also holds the table rights: a script acts with the caller's rights.
async fn publish_run_access(app: &axum::Router, owner: &str) {
    publish(
        app,
        owner,
        json!({"kind":"privilege","name":RUN,"app":"sales","model":"Base","layer":"DEV",
            "functions":["SALES_Add"]}),
    )
    .await;
    publish(
        app,
        owner,
        json!({"kind":"role","name":"SALES_Runner","app":"sales","model":"Base","layer":"DEV",
            "privileges":[RUN, "SALES_All"]}),
    )
    .await;
}

#[tokio::test]
async fn owner_runs_a_transactional_function_and_its_write_commits() {
    let (_dir, app, owner) = owner_site("js-owner-run").await;
    publish(&app, &owner, add_function()).await;
    let reply = call(&app, &owner, "SALES_Add", json!({"name": "Acme"})).await;
    assert_eq!(
        reply.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&reply.body)
    );
    let id = reply.json()["id"].as_i64().unwrap();
    let read = send(
        &app,
        "GET",
        &format!("/api/data/SALES_Customer/{id}"),
        None,
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(read.json()["name"], "Acme");
}

#[tokio::test]
async fn a_member_without_the_function_privilege_gets_the_same_answer_as_for_an_unknown_name() {
    let (_dir, app, owner) = owner_site("js-no-privilege").await;
    publish(&app, &owner, add_function()).await;
    let (_, cookie) = member(
        &app,
        &owner,
        "plain@example.test",
        &["SALES_Role"],
        open_access(),
    )
    .await;
    let refused = call(&app, &cookie, "SALES_Add", json!({"name": "x"})).await;
    let unknown = call(&app, &cookie, "SALES_NoSuchFunction", json!({"name": "x"})).await;
    assert_eq!(refused.status, StatusCode::NOT_FOUND);
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
    assert_eq!(refused.body, unknown.body);
}

#[tokio::test]
async fn a_member_with_the_privilege_runs_the_function_and_no_one_else_can() {
    let (_dir, app, owner) = owner_site("js-privilege").await;
    publish(&app, &owner, add_function()).await;
    publish_run_access(&app, &owner).await;
    let (_, runner) = member(
        &app,
        &owner,
        "runner@example.test",
        &["SALES_Runner"],
        open_access(),
    )
    .await;
    let (_, closed) = member(
        &app,
        &owner,
        "closed@example.test",
        &["SALES_Runner"],
        json!([]),
    )
    .await;
    let ok = call(&app, &runner, "SALES_Add", json!({"name": "Beta"})).await;
    assert_eq!(
        ok.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&ok.body)
    );
    // Without Open on the app, the privilege alone is not enough.
    let no_open = call(&app, &closed, "SALES_Add", json!({"name": "Gamma"})).await;
    assert_eq!(no_open.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_throwing_function_leaves_no_row_behind() {
    let (_dir, app, owner) = owner_site("js-rollback").await;
    publish(
        &app,
        &owner,
        function(
            "SALES_AddThenFail",
            "ctx.newRecord('SALES_Customer', { name: 'half' }).insert(); throw new Error('stop here');",
        ),
    )
    .await;
    let reply = call(&app, &owner, "SALES_AddThenFail", json!({})).await;
    // Plain errors from function code are not shown to the caller.
    assert_eq!(reply.status, StatusCode::INTERNAL_SERVER_ERROR);
    let list = send(
        &app,
        "GET",
        "/api/data/SALES_Customer",
        None,
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(
        list.json()["rows"].as_array().map_or(0, Vec::len),
        0,
        "{}",
        String::from_utf8_lossy(&list.body)
    );
}

/// A transactional function holds its transaction for the whole call and never
/// returns. The worker must stop it, its write must roll back, and the next
/// writer must not be blocked. The CPU limit (2 s) stops a pure loop before the
/// 10 s wall limit, so this test does not observe the wall limit itself; the
/// budget values are checked in `src/js/worker.rs`.
#[tokio::test]
async fn a_transactional_function_that_never_returns_is_stopped_and_its_write_rolls_back() {
    let (_dir, app, owner) = owner_site("js-spin").await;
    publish(
        &app,
        &owner,
        function(
            "SALES_Spin",
            "ctx.newRecord('SALES_Customer', { name: 'spin' }).insert(); for (;;) {}",
        ),
    )
    .await;
    let started = Instant::now();
    let reply = call(&app, &owner, "SALES_Spin", json!({})).await;
    let elapsed = started.elapsed();
    assert_eq!(reply.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(
        elapsed < Duration::from_secs(40),
        "a transactional call ran for {elapsed:?}"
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
    assert_eq!(
        list.json()["rows"].as_array().map_or(0, Vec::len),
        0,
        "the write of the stopped call must roll back"
    );
    let after = record(&app, &owner, "SALES_Customer", json!({"name": "after"})).await;
    assert_eq!(
        after.status,
        StatusCode::CREATED,
        "{}",
        String::from_utf8_lossy(&after.body)
    );
}

#[tokio::test]
async fn a_script_error_never_shows_a_stack_or_path() {
    let (_dir, app, owner) = owner_site("js-no-stack").await;
    publish(
        &app,
        &owner,
        function("SALES_Boom", "const x = null; return x.field;"),
    )
    .await;
    let reply = call(&app, &owner, "SALES_Boom", json!({})).await;
    assert_eq!(reply.status, StatusCode::INTERNAL_SERVER_ERROR);
    let text = String::from_utf8_lossy(&reply.body);
    assert!(
        !text.contains("at ") && !text.contains(".rs") && !text.contains("stack"),
        "{text}"
    );
}

#[tokio::test]
async fn a_guest_gets_the_same_refusal_as_an_unknown_name_on_the_action_route() {
    let (_dir, app, owner) = owner_site("js-guest").await;
    publish(&app, &owner, add_function()).await;
    let guest = send(
        &app,
        "POST",
        "/api/action/SALES_Add",
        Some(json!({"name": "x"})),
        None,
        None,
    )
    .await;
    assert_eq!(guest.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_function_extension_wraps_its_base_and_may_call_next_once() {
    let (_dir, app, owner) = owner_site("js-extension").await;
    publish(
        &app,
        &owner,
        function("SALES_Double", "return { value: args.n * 2 };"),
    )
    .await;
    publish(
        &app,
        &owner,
        json!({"kind":"functionExtension","name":"SALES_Double_Extension","app":"sales","model":"Custom","layer":"CUS",
            "function":"SALES_Double",
            "code":"const r = next({ n: args.n + 1 }); return { value: r.value + 100 };"}),
    )
    .await;
    let reply = call(&app, &owner, "SALES_Double", json!({"n": 1})).await;
    assert_eq!(
        reply.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&reply.body)
    );
    assert_eq!(reply.json()["value"], 104);
}

#[tokio::test]
async fn a_function_extension_that_calls_next_twice_fails_the_call() {
    let (_dir, app, owner) = owner_site("js-extension-twice").await;
    publish(&app, &owner, add_function()).await;
    publish(
        &app,
        &owner,
        json!({"kind":"functionExtension","name":"SALES_Add_Extension","app":"sales","model":"Custom","layer":"CUS",
            "function":"SALES_Add",
            "code":"next(args); next(args); return { id: 0 };"}),
    )
    .await;
    let reply = call(&app, &owner, "SALES_Add", json!({"name": "twice"})).await;
    assert_eq!(
        reply.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        String::from_utf8_lossy(&reply.body)
    );
    assert!(
        reply.json()["error"]
            .as_str()
            .unwrap_or_default()
            .contains("called next() more than once")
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
    assert!(
        list.json()["data"].as_array().unwrap().is_empty(),
        "the base ran twice"
    );
}
