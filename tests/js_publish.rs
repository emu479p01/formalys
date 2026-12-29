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

async fn preview(app: &axum::Router, owner: &str, artifact: Value) -> Reply {
    let snapshot = send(
        app,
        "GET",
        "/api/designer/snapshot",
        None,
        Some(owner),
        None,
    )
    .await;
    let set = json!({"version":1,"baseRevision":snapshot.json()["revision"],"source":"designer",
        "operations":[{"op":"upsert","kind":artifact["kind"],"name":artifact["name"],"artifact":artifact}]});
    send(
        app,
        "POST",
        "/api/designer/change-sets/validate",
        Some(set),
        Some(owner),
        None,
    )
    .await
}

fn refused_preview(reply: &Reply) {
    let body = reply.json();
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["valid"], false, "{body}");
    assert!(body.get("previewId").is_none(), "{body}");
    assert_eq!(body["diagnostics"][0]["code"], "script_refused", "{body}");
    let message = body["diagnostics"][0]["message"].as_str().unwrap();
    assert!(
        message.contains("SALES_Rules") && message.contains("line 2"),
        "{message}"
    );
}

#[tokio::test]
async fn a_preview_refuses_script_code_that_apply_would_refuse() {
    let (_dir, app, owner) = owner_site("publish-preview").await;
    refused_preview(&preview(&app, &owner, rules("const ok = 1;\nprocess.exit(1);\n")).await);

    let fine = preview(&app, &owner, rules("const ok = 1;")).await;
    assert_eq!(fine.status, StatusCode::OK, "{}", fine.json());
    assert!(fine.json()["previewId"].is_string());
}

#[tokio::test]
async fn a_package_preview_refuses_script_code_that_apply_would_refuse() {
    let (_dir, app, owner) = owner_site("publish-package").await;
    publish(&app, &owner, rules("const ok = 1;")).await;
    let exported = send(
        &app,
        "GET",
        "/api/designer/packages/app/sales/export",
        None,
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(exported.status, StatusCode::OK);
    let mut package = exported.json();
    for artifact in package["artifacts"].as_array_mut().unwrap() {
        if artifact["name"] == "SALES_Rules" {
            artifact["code"] = json!("const ok = 1;\nprocess.exit(1);\n");
        }
    }
    package.as_object_mut().unwrap().remove("checksum");
    let packed = formalys::meta::package::pack(package).unwrap();
    let package: Value = serde_json::from_str(&packed).unwrap();
    let reply = send(
        &app,
        "POST",
        "/api/designer/packages/import/preview",
        Some(package),
        Some(&owner),
        None,
    )
    .await;
    refused_preview(&reply);
}

#[tokio::test]
async fn a_preview_without_executable_changes_does_not_load_scripts() {
    let (dir, app, owner) = owner_site("publish-unrelated").await;
    publish(&app, &owner, rules("const ok = 1;")).await;
    // Stored code that no longer loads is not what an unrelated change is about.
    let db = rusqlite::Connection::open(dir.path().join("web.db")).unwrap();
    db.execute(
        "UPDATE FW_Artifact SET json=json_set(json,'$.code','(') WHERE name='SALES_Rules'",
        [],
    )
    .unwrap();
    db.execute("UPDATE FW_MetaRevision SET revision=revision+1", [])
        .ok();
    let reply = preview(
        &app,
        &owner,
        json!({"kind":"enum","name":"SALES_Kind","app":"sales","model":"Base","layer":"DEV",
            "values":[{"name":"First","value":1}]}),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.json());
}

async fn publish_reply(app: &axum::Router, session: &str, preview_id: &Value) -> Reply {
    send(
        app,
        "POST",
        "/api/designer/change-sets/apply",
        Some(json!({"previewId": preview_id, "confirmation": true, "confirmHighRisk": true})),
        Some(session),
        None,
    )
    .await
}

/// A script of another app that no longer loads stops a publication. Only the Master
/// Admin is told which script and line that is.
#[tokio::test]
async fn a_script_refusal_at_apply_names_the_script_only_to_the_master_admin() {
    let (dir, app, owner) = owner_site("publish-apply-names").await;
    publish(&app, &owner, rules("const ok = 1;")).await;
    publish(
        &app,
        &owner,
        json!({"kind":"app","name":"stock","models":[{"name":"Base","layer":"DEV"}]}),
    )
    .await;
    let (_, author) = member(
        &app,
        &owner,
        "author@example.test",
        &[],
        json!([{"appName":"stock","canOpen":true,"canCustomize":true}]),
    )
    .await;
    let db = rusqlite::Connection::open(dir.path().join("web.db")).unwrap();
    db.execute(
        "UPDATE FW_Artifact SET json=json_set(json,'$.code','(') WHERE name='SALES_Rules'",
        [],
    )
    .unwrap();
    let kind = |name: &str| {
        json!({"kind":"enum","name":name,"app":"stock","model":"Base","layer":"DEV",
            "values":[{"name":"First","value":1}]})
    };
    for (session, master) in [(&owner, true), (&author, false)] {
        let previewed = preview(&app, session, kind("STOCK_Kind")).await;
        assert_eq!(previewed.status, StatusCode::OK, "{}", previewed.json());
        let applied = publish_reply(&app, session, &previewed.json()["previewId"]).await;
        let created = send(
            &app,
            "POST",
            "/api/designer/artifacts",
            Some(kind("STOCK_Other")),
            Some(session),
            None,
        )
        .await;
        for reply in [applied, created] {
            let body = reply.json();
            assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
            assert_eq!(body["code"], "script_refused", "{body}");
            let message = body["error"].as_str().unwrap();
            if master {
                assert!(
                    message.contains("SALES_Rules") && message.contains("line "),
                    "{message}"
                );
            } else {
                assert_eq!(
                    message,
                    "The change conflicts with metadata outside your apps"
                );
            }
        }
    }
}

/// Running out of memory is not a passing trouble: the preview says so, and why.
#[tokio::test]
async fn a_preview_says_when_the_engine_runs_out_of_memory() {
    let (_dir, app, owner) = owner_site("publish-memory").await;
    let code = "const held = [];\nfor (;;) held.push(new ArrayBuffer(8 << 20));";
    let reply = preview(&app, &owner, rules(code)).await;
    let body = reply.json();
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body["diagnostics"][0]["code"], "script_out_of_memory",
        "{body}"
    );
    let message = body["diagnostics"][0]["message"].as_str().unwrap();
    assert!(message.contains("limit is 64 MiB"), "{message}");
}
