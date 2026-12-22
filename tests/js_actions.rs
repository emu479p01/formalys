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
