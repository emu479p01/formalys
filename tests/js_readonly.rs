//! Read-only fields: a script's own `insert()` and `update()` may set them.
//! What a client sends to a read-only field stays refused.
#[path = "common/auth.rs"]
mod auth;
#[path = "common/js.rs"]
mod js;

use auth::*;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use js::*;
use serde_json::{Value, json};
use tower::ServiceExt;

/// The fields a client may not set on create, each with a default.
const CLOSED_ON_CREATE: [&str; 3] = ["code", "late", "num"];

async fn site(label: &str) -> (Dir, axum::Router, String) {
    let (dir, app, owner) = owner_site(label).await;
    for artifact in [
        json!({"kind":"table","name":"SALES_Doc","app":"sales","model":"Base","layer":"DEV","fields":[
            {"name":"title","type":"string"},
            {"name":"code","type":"string","readOnly":true,"default":"NEW"},
            {"name":"fixed","type":"string","allowEdit":false,"default":"F"},
            {"name":"late","type":"string","allowEditOnCreate":false,"default":"L"},
            {"name":"num","type":"int","readOnly":true,"default":1}]}),
        json!({"kind":"privilege","name":"SALES_Docs","app":"sales","model":"Base","layer":"DEV",
            "tablePermissions":[{"table":"SALES_Doc","read":true,"create":true,"update":true,"delete":true}]}),
    ] {
        publish(&app, &owner, artifact).await;
    }
    (dir, app, owner)
}

async fn function(app: &axum::Router, owner: &str, name: &str, code: &str) {
    publish(
        app,
        owner,
        json!({"kind":"function","name":name,"app":"sales","model":"Base","layer":"DEV",
            "label":name,"code":code,"executionMode":"transactional"}),
    )
    .await;
}

async fn hooks(app: &axum::Router, owner: &str, code: &str) {
    publish(
        app,
        owner,
        json!({"kind":"script","name":"SALES_Rules","app":"sales","model":"Base","layer":"DEV","code":code}),
    )
    .await;
}

async fn docs(app: &axum::Router, owner: &str) -> Vec<Value> {
    let list = send(app, "GET", "/api/data/SALES_Doc", None, Some(owner), None).await;
    assert_eq!(list.status, StatusCode::OK);
    list.json()["data"].as_array().cloned().unwrap_or_default()
}

fn text(reply: &Reply) -> String {
    String::from_utf8_lossy(&reply.body).into_owned()
}

fn assert_defaults(row: &Value) {
    assert_eq!(row["code"], "NEW", "{row}");
    assert_eq!(row["fixed"], "F", "{row}");
    assert_eq!(row["late"], "L", "{row}");
    assert_eq!(row["num"], 1, "{row}");
}

#[tokio::test]
async fn a_function_inserts_a_row_with_read_only_defaults() {
    let (_dir, app, owner) = site("readonly-function-default").await;
    function(
        &app,
        &owner,
        "SALES_Add",
        "return { id: ctx.newRecord('SALES_Doc', { title: 't' }).insert().id };",
    )
    .await;
    let reply = call(&app, &owner, "SALES_Add", json!({})).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", text(&reply));
    assert_defaults(&docs(&app, &owner).await[0]);
}

#[tokio::test]
async fn an_event_handler_inserts_a_row_with_read_only_defaults() {
    let (_dir, app, owner) = site("readonly-handler-default").await;
    hooks(
        &app,
        &owner,
        "kernel.events.on('SALES_Customer', 'onInserted', (e) => { e.ctx.newRecord('SALES_Doc', { title: 't' }).insert(); });",
    )
    .await;
    let saved = record(&app, &owner, "SALES_Customer", json!({"name": "a"})).await;
    assert_eq!(saved.status, StatusCode::CREATED, "{}", text(&saved));
    assert_defaults(&docs(&app, &owner).await[0]);
}

#[tokio::test]
async fn a_function_sets_read_only_fields_on_insert_and_on_update() {
    let (_dir, app, owner) = site("readonly-function-set").await;
    function(
        &app,
        &owner,
        "SALES_Set",
        "const r = ctx.newRecord('SALES_Doc', { code: 'A', fixed: 'B', late: 'C', num: 2 }).insert();
         const first = [r.get('code'), r.get('fixed'), r.get('late'), r.get('num')];
         const saved = ctx.find('SALES_Doc', r.id);
         saved.set('code', 'D'); saved.set('fixed', 'E'); saved.set('late', 'G'); saved.set('num', 3);
         saved.update();
         return { first };",
    )
    .await;
    let reply = call(&app, &owner, "SALES_Set", json!({})).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", text(&reply));
    assert_eq!(reply.json()["first"], json!(["A", "B", "C", 2]));
    let row = docs(&app, &owner).await.remove(0);
    assert_eq!(row["code"], "D", "{row}");
    assert_eq!(row["fixed"], "E", "{row}");
    assert_eq!(row["late"], "G", "{row}");
    assert_eq!(row["num"], 3, "{row}");
}

/// Sends one CSV import and returns the reply.
async fn import(app: &axum::Router, owner: &str, field: &str) -> Reply {
    let mapping = json!({"title": "title", field: field}).to_string();
    let file = format!("title,{field}\nimported,7\n");
    let mut body = String::new();
    for (name, filename, data) in [
        ("file", "; filename=\"d.csv\"", file.as_str()),
        ("mapping", "", mapping.as_str()),
        ("mode", "", "insert"),
    ] {
        body.push_str(&format!(
            "--x\r\nContent-Disposition: form-data; name=\"{name}\"{filename}\r\n\r\n{data}\r\n"
        ));
    }
    body.push_str("--x--\r\n");
    let mut request = Request::builder()
        .method("POST")
        .uri("/api/data/SALES_Doc/import/commit")
        .header("host", HOST)
        .header("origin", ORIGIN)
        .header(header::COOKIE, format!("__Host-formalys={owner}"))
        .header("content-type", "multipart/form-data; boundary=x")
        .body(Body::from(body))
        .unwrap();
    let address: std::net::SocketAddr = "10.2.0.1:40000".parse().unwrap();
    request
        .extensions_mut()
        .insert(axum::extract::ConnectInfo(address));
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let body = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap()
        .to_vec();
    Reply {
        status,
        headers,
        body,
    }
}

#[tokio::test]
async fn a_client_still_cannot_set_read_only_fields_on_a_table_with_hooks() {
    let (_dir, app, owner) = site("readonly-client").await;
    hooks(
        &app,
        &owner,
        "kernel.events.on('SALES_Doc', 'onInserting', () => {});
         kernel.events.on('SALES_Doc', 'onUpdating', () => {});",
    )
    .await;
    for field in CLOSED_ON_CREATE {
        let value = if field == "num" { json!(7) } else { json!("x") };
        let refused = record(&app, &owner, "SALES_Doc", json!({ field: value })).await;
        assert!(refused.status.is_client_error(), "{}", text(&refused));
        assert!(
            text(&refused).contains("cannot be edited during creation"),
            "{}",
            text(&refused)
        );
        let draft = send(
            &app,
            "POST",
            "/api/data/SALES_Doc/drafts",
            Some(json!({"title": "d"})),
            Some(&owner),
            None,
        )
        .await;
        assert_eq!(draft.status, StatusCode::OK, "{}", text(&draft));
        let token = draft.json()["token"].as_str().unwrap().to_string();
        let refused = send(
            &app,
            "POST",
            &format!("/api/data/SALES_Doc/drafts/{token}/save"),
            Some(json!({"title": "d", field: value})),
            Some(&owner),
            None,
        )
        .await;
        assert!(
            text(&refused).contains("cannot be edited during creation"),
            "{}",
            text(&refused)
        );
        let refused = import(&app, &owner, field).await;
        assert!(
            text(&refused).contains("cannot be edited during creation"),
            "{}",
            text(&refused)
        );
    }
    assert!(docs(&app, &owner).await.is_empty());

    let made = record(&app, &owner, "SALES_Doc", json!({"title": "kept"})).await;
    assert_eq!(made.status, StatusCode::CREATED, "{}", text(&made));
    let id = made.json()["id"].as_i64().unwrap();
    for field in ["code", "fixed", "num"] {
        let value = if field == "num" { json!(7) } else { json!("x") };
        let refused = send(
            &app,
            "PATCH",
            &format!("/api/data/SALES_Doc/{id}"),
            Some(json!({"sys_version": 1, field: value})),
            Some(&owner),
            None,
        )
        .await;
        assert!(
            text(&refused).contains("cannot be edited after creation"),
            "{}",
            text(&refused)
        );
    }
    assert_defaults(&docs(&app, &owner).await[0]);
}

#[tokio::test]
async fn a_script_keeps_type_checks_and_table_rights() {
    let (_dir, app, owner) = site("readonly-script-limits").await;
    function(
        &app,
        &owner,
        "SALES_Wrong",
        "ctx.newRecord('SALES_Doc', { num: 'abc' }).insert(); return {};",
    )
    .await;
    function(
        &app,
        &owner,
        "SALES_Add",
        "ctx.newRecord('SALES_Doc', { code: 'A' }).insert(); return {};",
    )
    .await;
    let wrong = call(&app, &owner, "SALES_Wrong", json!({})).await;
    assert!(wrong.status.is_client_error(), "{}", text(&wrong));
    assert!(text(&wrong).contains("num"), "{}", text(&wrong));

    publish(
        &app,
        &owner,
        json!({"kind":"privilege","name":"SALES_Run","app":"sales","model":"Base","layer":"DEV",
            "functions":["SALES_Add"]}),
    )
    .await;
    publish(
        &app,
        &owner,
        json!({"kind":"role","name":"SALES_Runner","app":"sales","model":"Base","layer":"DEV",
            "privileges":["SALES_Run", "SALES_All"]}),
    )
    .await;
    let (_, cookie) = member(
        &app,
        &owner,
        "runner@example.test",
        &["SALES_Runner"],
        open_access(),
    )
    .await;
    let refused = call(&app, &cookie, "SALES_Add", json!({})).await;
    assert!(refused.status.is_client_error(), "{}", text(&refused));
    assert!(docs(&app, &owner).await.is_empty());
}
