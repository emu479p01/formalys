//! Named encrypted fields for functions ("the middle way"). A function reads
//! or writes an encrypted field only when the Master Admin named it for that
//! function, the caller holds the table right, and each use is audited. The
//! value never leaves the server in a result, an error or a log.
#[path = "common/auth.rs"]
mod auth;
#[path = "common/js.rs"]
mod js;

use auth::*;
use axum::http::StatusCode;
use js::*;
use serde_json::{Value, json};

const READ: &str = "SALES_Read";
const SET: &str = "SALES_Set";
const SECRET: &str = "private-key-123";
const RUN: &str = "SALES_SecretRun";

/// Vault table with a second encrypted field, so "other field" and "other
/// table" refusals can be tested against a real encrypted column.
fn vault_artifacts() -> Vec<Value> {
    vec![
        json!({"kind":"table","name":"SALES_Vault","app":"sales","model":"Base","layer":"DEV",
            "fields":[{"name":"label","type":"string"},
                      {"name":"token","type":"string","encrypted":true}]}),
    ]
}

fn function(name: &str, code: &str) -> Value {
    json!({"kind":"function","name":name,"app":"sales","model":"Base","layer":"DEV",
        "label":name,"code":code,"executionMode":"transactional"})
}

/// Returns the clear value only as a boolean, so the test can tell that the
/// function saw it without the value appearing in the result.
fn read_function() -> Value {
    function(
        READ,
        "const r = ctx.find('SALES_Customer', args.id); \
         return { present: r ? r.f.secret !== null : false, same: r ? r.f.secret === args.expect : false };",
    )
}

/// Returns the plaintext itself, which the safety net must mask.
fn echo_function() -> Value {
    function(
        "SALES_Echo",
        "const r = ctx.find('SALES_Customer', args.id); return { v: r.f.secret };",
    )
}

fn set_function() -> Value {
    function(
        SET,
        "const r = ctx.find(args.table, args.id); r.set(args.field, args.value).update(); return { ok: true };",
    )
}

/// A role that may run the function and holds the table rights it needs.
async fn runner_role(app: &axum::Router, owner: &str, privileges: &[&str]) {
    publish(
        app,
        owner,
        json!({"kind":"privilege","name":RUN,"app":"sales","model":"Base","layer":"DEV",
            "functions":[READ, SET, "SALES_Echo"]}),
    )
    .await;
    let mut all = vec![RUN];
    all.extend_from_slice(privileges);
    publish(
        app,
        owner,
        json!({"kind":"role","name":"SALES_SecretRunner","app":"sales","model":"Base","layer":"DEV",
            "privileges": all}),
    )
    .await;
}

async fn seed_customer(app: &axum::Router, owner: &str) -> i64 {
    let made = record(
        app,
        owner,
        "SALES_Customer",
        json!({"name": "Acme", "secret": SECRET}),
    )
    .await;
    assert_eq!(
        made.status,
        StatusCode::CREATED,
        "{}",
        String::from_utf8_lossy(&made.body)
    );
    made.json()["id"].as_i64().unwrap()
}

async fn grant(app: &axum::Router, owner: &str, function: &str, table: &str, field: &str) -> Reply {
    send(
        app,
        "POST",
        &format!("/api/system/functions/{function}/secret-fields"),
        Some(json!({"table": table, "field": field})),
        Some(owner),
        None,
    )
    .await
}

async fn revoke(
    app: &axum::Router,
    owner: &str,
    function: &str,
    table: &str,
    field: &str,
) -> Reply {
    send(
        app,
        "DELETE",
        &format!("/api/system/functions/{function}/secret-fields/{table}/{field}"),
        None,
        Some(owner),
        None,
    )
    .await
}

async fn site_with_functions(label: &str) -> (Dir, axum::Router, String, i64) {
    let (dir, app, owner) = owner_site(label).await;
    for artifact in vault_artifacts() {
        publish(&app, &owner, artifact).await;
    }
    publish(
        &app,
        &owner,
        function(READ, read_function()["code"].as_str().unwrap()),
    )
    .await;
    publish(
        &app,
        &owner,
        function("SALES_Echo", echo_function()["code"].as_str().unwrap()),
    )
    .await;
    publish(&app, &owner, set_function()).await;
    let id = seed_customer(&app, &owner).await;
    (dir, app, owner, id)
}

#[tokio::test]
async fn default_refusal_gives_a_function_no_clear_value() {
    let (_dir, app, owner, id) = site_with_functions("secret-default").await;
    let reply = call(&app, &owner, READ, json!({"id": id, "expect": SECRET})).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.json(), json!({"present": false, "same": false}));
}

#[tokio::test]
async fn a_named_field_gives_the_clear_value_and_the_result_is_masked() {
    let (_dir, app, owner, id) = site_with_functions("secret-named").await;
    let granted = grant(&app, &owner, READ, "SALES_Customer", "secret").await;
    assert_eq!(
        granted.status,
        StatusCode::CREATED,
        "{}",
        String::from_utf8_lossy(&granted.body)
    );
    grant(&app, &owner, "SALES_Echo", "SALES_Customer", "secret").await;

    let read = call(&app, &owner, READ, json!({"id": id, "expect": SECRET})).await;
    assert_eq!(read.json(), json!({"present": true, "same": true}));

    let echoed = call(&app, &owner, "SALES_Echo", json!({"id": id})).await;
    assert_eq!(echoed.status, StatusCode::OK);
    assert_eq!(echoed.json(), json!({"v": "••••••••"}));
    assert!(!String::from_utf8_lossy(&echoed.body).contains(SECRET));
}

#[tokio::test]
async fn the_mask_replaces_a_clear_value_in_an_error_message() {
    let (_dir, app, owner, id) = site_with_functions("secret-error").await;
    grant(&app, &owner, "SALES_Echo", "SALES_Customer", "secret").await;
    publish(
        &app,
        &owner,
        function(
            "SALES_Leak",
            "class SecurityError extends Error {}; const r = ctx.find('SALES_Customer', args.id); \
             throw new SecurityError('leak ' + r.f.secret);",
        ),
    )
    .await;
    grant(&app, &owner, "SALES_Leak", "SALES_Customer", "secret").await;
    let reply = call(&app, &owner, "SALES_Leak", json!({"id": id})).await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    let body = String::from_utf8_lossy(&reply.body).to_string();
    assert!(body.contains("••••••••"), "{body}");
    assert!(!body.contains(SECRET), "{body}");
}

#[tokio::test]
async fn grant_routes_refuse_unknown_and_unencrypted_fields_and_are_owner_only() {
    let (_dir, app, owner, _id) = site_with_functions("secret-routes").await;
    let not_encrypted = grant(&app, &owner, READ, "SALES_Customer", "name").await;
    assert_eq!(not_encrypted.status, StatusCode::BAD_REQUEST);
    let no_field = grant(&app, &owner, READ, "SALES_Customer", "nope").await;
    assert_eq!(no_field.status, StatusCode::BAD_REQUEST);
    let no_table = grant(&app, &owner, READ, "SALES_Nope", "secret").await;
    assert_eq!(no_table.status, StatusCode::BAD_REQUEST);
    let no_function = grant(&app, &owner, "SALES_NoSuch", "SALES_Customer", "secret").await;
    assert_eq!(no_function.status, StatusCode::NOT_FOUND);

    let (_, member_cookie) = member(
        &app,
        &owner,
        "member@example.test",
        &["SALES_Role"],
        open_access(),
    )
    .await;
    let refused = grant(&app, &member_cookie, READ, "SALES_Customer", "secret").await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);

    let made = grant(&app, &owner, READ, "SALES_Customer", "secret").await;
    assert_eq!(made.status, StatusCode::CREATED);
    let listed = send(
        &app,
        "GET",
        &format!("/api/system/functions/{READ}/secret-fields"),
        None,
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(listed.status, StatusCode::OK);
    let items = listed.json()["items"].clone();
    assert_eq!(items.as_array().unwrap().len(), 1);
    assert_eq!(items[0]["table"], "SALES_Customer");
    assert_eq!(items[0]["field"], "secret");
    assert!(
        listed.json()["note"]
            .as_str()
            .unwrap()
            .contains("extension")
    );
}

#[tokio::test]
async fn writes_to_a_named_field_encrypt_and_other_fields_are_refused() {
    let (_dir, app, owner, id) = site_with_functions("secret-write").await;
    grant(&app, &owner, SET, "SALES_Customer", "secret").await;
    let written = call(
        &app,
        &owner,
        SET,
        json!({"table": "SALES_Customer", "id": id, "field": "secret", "value": "rotated-999"}),
    )
    .await;
    assert_eq!(
        written.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&written.body)
    );
    let shown = send(
        &app,
        "GET",
        &format!("/api/data/SALES_Customer/{id}"),
        None,
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(shown.json()["secret"], "••••••••");

    // A different encrypted field, on a different table, is refused for the owner
    // with the missing grant named; a member gets the same answer as for a missing name.
    let vault = record(
        &app,
        &owner,
        "SALES_Vault",
        json!({"label": "v", "token": "tok-abc-1"}),
    )
    .await;
    let vault_id = vault.json()["id"].as_i64().unwrap();
    let other = call(
        &app,
        &owner,
        SET,
        json!({"table": "SALES_Vault", "id": vault_id, "field": "token", "value": "x-changed"}),
    )
    .await;
    assert_eq!(other.status, StatusCode::FORBIDDEN);
    assert!(String::from_utf8_lossy(&other.body).contains("SALES_Vault.token"));

    let (_, member_cookie) = member(
        &app,
        &owner,
        "writer@example.test",
        &["SALES_Role"],
        open_access(),
    )
    .await;
    let member_other = call(
        &app,
        &member_cookie,
        SET,
        json!({"table": "SALES_Customer", "id": id, "field": "secret", "value": "from-member"}),
    )
    .await;
    assert_eq!(member_other.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_caller_without_read_on_the_table_gets_the_missing_answer() {
    let (_dir, app, owner, id) = site_with_functions("secret-no-read").await;
    grant(&app, &owner, READ, "SALES_Customer", "secret").await;
    runner_role(&app, &owner, &[]).await;
    let (_, runner) = member(
        &app,
        &owner,
        "norread@example.test",
        &["SALES_SecretRunner"],
        open_access(),
    )
    .await;
    let refused = call(&app, &runner, READ, json!({"id": id, "expect": SECRET})).await;
    let unknown = call(&app, &runner, "SALES_NoSuchFunction", json!({})).await;
    assert_eq!(refused.status, StatusCode::NOT_FOUND);
    assert_eq!(refused.body, unknown.body);
}

#[tokio::test]
async fn a_hook_fired_by_the_function_never_sees_the_clear_value() {
    let (_dir, app, owner, _id) = site_with_functions("secret-hook").await;
    publish(
        &app,
        &owner,
        json!({"kind":"script","name":"SALES_Guard","app":"sales","model":"Base","layer":"DEV",
            "code":"kernel.events.on('SALES_Customer','onInserting', (e) => { if (e.record.get('secret') !== null) throw new Error('hook saw a value'); });"}),
    )
    .await;
    publish(
        &app,
        &owner,
        function(
            "SALES_Insert",
            "ctx.newRecord('SALES_Customer', { name: 'Beta', secret: args.value }).insert(); return { ok: true };",
        ),
    )
    .await;
    grant(&app, &owner, "SALES_Insert", "SALES_Customer", "secret").await;
    let reply = call(
        &app,
        &owner,
        "SALES_Insert",
        json!({"value": "fresh-value-1"}),
    )
    .await;
    assert_eq!(
        reply.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&reply.body)
    );
}

#[tokio::test]
async fn revoking_the_grant_refuses_the_next_call() {
    let (_dir, app, owner, id) = site_with_functions("secret-revoke").await;
    grant(&app, &owner, READ, "SALES_Customer", "secret").await;
    let before = call(&app, &owner, READ, json!({"id": id, "expect": SECRET})).await;
    assert_eq!(before.json(), json!({"present": true, "same": true}));
    let removed = revoke(&app, &owner, READ, "SALES_Customer", "secret").await;
    assert_eq!(removed.status, StatusCode::OK);
    let after = call(&app, &owner, READ, json!({"id": id, "expect": SECRET})).await;
    assert_eq!(after.json(), json!({"present": false, "same": false}));
}

#[tokio::test]
async fn a_re_created_function_with_the_same_name_starts_without_the_grant() {
    let (_dir, app, owner, id) = site_with_functions("secret-recreate").await;
    grant(&app, &owner, READ, "SALES_Customer", "secret").await;
    let removed = send(
        &app,
        "DELETE",
        &format!("/api/designer/artifacts/function/{READ}"),
        None,
        Some(&owner),
        None,
    )
    .await;
    assert!(
        removed.status.is_success(),
        "{}",
        String::from_utf8_lossy(&removed.body)
    );
    publish(
        &app,
        &owner,
        function(READ, read_function()["code"].as_str().unwrap()),
    )
    .await;
    let reply = call(&app, &owner, READ, json!({"id": id, "expect": SECRET})).await;
    assert_eq!(reply.json(), json!({"present": false, "same": false}));
    let listed = send(
        &app,
        "GET",
        &format!("/api/system/functions/{READ}/secret-fields"),
        None,
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(listed.json()["items"], json!([]));
}

#[tokio::test]
async fn every_disclosure_is_audited_once_without_the_value() {
    let (dir, app, owner, id) = site_with_functions("secret-audit").await;
    grant(&app, &owner, READ, "SALES_Customer", "secret").await;
    call(&app, &owner, READ, json!({"id": id, "expect": SECRET})).await;
    let db = rusqlite::Connection::open(dir.path().join("web.db")).unwrap();
    let rows: i64 = db
        .query_row(
            "SELECT count(*) FROM FW_Audit WHERE operation LIKE 'function.secret.read:SALES_Read:SALES_Customer:secret:%'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(rows, 1);
    let leaked: i64 = db
        .query_row(
            "SELECT count(*) FROM FW_Audit WHERE operation LIKE ?1 OR outcome LIKE ?1",
            [format!("%{SECRET}%")],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(leaked, 0);
}

#[tokio::test]
async fn the_stored_value_is_ciphertext_after_a_named_write() {
    let (dir, app, owner, id) = site_with_functions("secret-cipher").await;
    grant(&app, &owner, SET, "SALES_Customer", "secret").await;
    call(
        &app,
        &owner,
        SET,
        json!({"table": "SALES_Customer", "id": id, "field": "secret", "value": "rotated-999"}),
    )
    .await;
    let db = rusqlite::Connection::open(dir.path().join("web.db")).unwrap();
    let stored: String = db
        .query_row(
            "SELECT secret FROM SALES_Customer WHERE id=?1",
            [id],
            |row| row.get(0),
        )
        .unwrap();
    assert!(stored.starts_with("v1:"));
    assert!(!stored.contains("rotated-999"));
}

#[tokio::test]
async fn a_change_of_a_function_with_named_fields_is_high_risk_and_names_them() {
    let (_dir, app, owner, _id) = site_with_functions("secret-preview").await;
    grant(&app, &owner, READ, "SALES_Customer", "secret").await;
    let snapshot = send(
        &app,
        "GET",
        "/api/designer/snapshot",
        None,
        Some(&owner),
        None,
    )
    .await
    .json();
    let change = json!({
        "version": 1,
        "baseRevision": snapshot["revision"],
        "source": "designer",
        "operations": [{
            "op": "upsert",
            "kind": "function",
            "name": READ,
            "artifact": function(READ, "return { changed: true };"),
        }]
    });
    let preview = send(
        &app,
        "POST",
        "/api/designer/change-sets/validate",
        Some(change),
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(
        preview.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&preview.body)
    );
    let body = preview.json();
    let diff = body["diff"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == READ)
        .expect("function diff");
    assert_eq!(diff["highRisk"], true);
    let warned = body["warnings"].as_array().unwrap().iter().any(|item| {
        item["code"] == "secret_field_function"
            && item["message"]
                .as_str()
                .unwrap()
                .contains("SALES_Customer.secret")
    });
    assert!(warned, "{body}");
}

/// Previews a change of `READ`: a designer change set, or an import of the
/// app's own package with other code in the function.
async fn preview_of_read(app: &axum::Router, owner: &str, package: bool) -> String {
    let (path, body) = if package {
        let exported = send(
            app,
            "GET",
            "/api/designer/packages/app/sales/export",
            None,
            Some(owner),
            None,
        )
        .await;
        let mut bundle = exported.json();
        bundle.as_object_mut().unwrap().remove("checksum");
        for artifact in bundle["artifacts"].as_array_mut().unwrap() {
            if artifact["name"] == READ {
                artifact["code"] = json!("return { changed: true };");
            }
        }
        let packed = formalys::meta::package::pack(bundle).unwrap();
        (
            "/api/designer/packages/import/preview",
            serde_json::from_str(&packed).unwrap(),
        )
    } else {
        let snapshot = send(
            app,
            "GET",
            "/api/designer/snapshot",
            None,
            Some(owner),
            None,
        )
        .await
        .json();
        (
            "/api/designer/change-sets/validate",
            json!({"version": 1, "baseRevision": snapshot["revision"], "source": "designer",
                "operations": [{"op": "upsert", "kind": "function", "name": READ,
                    "artifact": function(READ, "return { changed: true };")}]}),
        )
    };
    let preview = send(app, "POST", path, Some(body), Some(owner), None).await;
    assert_eq!(preview.status, StatusCode::OK, "{}", preview.json());
    preview.json()["previewId"].as_str().unwrap().to_string()
}

async fn confirm(app: &axum::Router, owner: &str, preview: &str) -> Reply {
    send(
        app,
        "POST",
        "/api/designer/change-sets/apply",
        Some(json!({"previewId": preview, "confirmation": true, "confirmHighRisk": true})),
        Some(owner),
        None,
    )
    .await
}

#[tokio::test]
async fn a_confirmation_asks_again_when_the_named_fields_changed() {
    for (label, package) in [("secret-moved-set", false), ("secret-moved-pkg", true)] {
        let (_dir, app, owner, _id) = site_with_functions(label).await;
        // No field at the preview, one at the confirmation.
        let preview = preview_of_read(&app, &owner, package).await;
        grant(&app, &owner, READ, "SALES_Customer", "secret").await;
        let reply = confirm(&app, &owner, &preview).await;
        assert_eq!(reply.status, StatusCode::CONFLICT, "{}", reply.json());
        assert_eq!(reply.json()["code"], "stale_revision");
        assert!(!reply.json().to_string().contains("secret"), "{label}");
        // Another one added.
        let preview = preview_of_read(&app, &owner, package).await;
        grant(&app, &owner, READ, "SALES_Vault", "token").await;
        let reply = confirm(&app, &owner, &preview).await;
        assert_eq!(reply.json()["code"], "stale_revision", "{label}");
        // One taken away.
        let preview = preview_of_read(&app, &owner, package).await;
        revoke(&app, &owner, READ, "SALES_Vault", "token").await;
        let reply = confirm(&app, &owner, &preview).await;
        assert_eq!(reply.json()["code"], "stale_revision", "{label}");
        // The same fields as shown.
        let preview = preview_of_read(&app, &owner, package).await;
        let reply = confirm(&app, &owner, &preview).await;
        assert_eq!(reply.status, StatusCode::OK, "{}", reply.json());
    }
}

#[tokio::test]
async fn an_extension_carries_the_fields_of_the_function_it_extends() {
    let (_dir, app, owner, _id) = site_with_functions("secret-extension").await;
    grant(&app, &owner, READ, "SALES_Customer", "secret").await;
    let extension = |code: &str| {
        json!({"kind":"functionExtension","name":"SALES_Custom_SALES_Read_Extension","app":"sales","model":"Custom",
            "layer":"CUS","function":READ,"code":code})
    };
    let upsert = |code: &str| json!({"op":"upsert","kind":"functionExtension","name":"SALES_Custom_SALES_Read_Extension","artifact":extension(code)});
    let remove = json!({"op":"delete","kind":"functionExtension","name":"SALES_Custom_SALES_Read_Extension"});
    // Created, changed and removed.
    for (step, operation) in [upsert("return 1;"), upsert("return 2;"), remove]
        .into_iter()
        .enumerate()
    {
        let check = async || {
            let snapshot = send(
                &app,
                "GET",
                "/api/designer/snapshot",
                None,
                Some(&owner),
                None,
            )
            .await
            .json();
            let preview = send(
                &app,
                "POST",
                "/api/designer/change-sets/validate",
                Some(json!({"version": 1, "baseRevision": snapshot["revision"],
                    "source": "designer", "operations": [operation]})),
                Some(&owner),
                None,
            )
            .await;
            assert_eq!(preview.status, StatusCode::OK, "{}", preview.json());
            preview.json()
        };
        let preview = check().await;
        assert_eq!(preview["diff"][0]["highRisk"], true, "{step}: {preview}");
        assert!(
            preview["warnings"].as_array().unwrap().iter().any(|item| {
                item["code"] == "secret_field_function"
                    && item["message"]
                        .as_str()
                        .unwrap()
                        .contains("SALES_Customer.secret")
            }),
            "{step}: {preview}"
        );
        // Another field since the preview.
        grant(&app, &owner, READ, "SALES_Vault", "token").await;
        let reply = confirm(&app, &owner, preview["previewId"].as_str().unwrap()).await;
        assert_eq!(reply.json()["code"], "stale_revision", "{step}");
        revoke(&app, &owner, READ, "SALES_Vault", "token").await;
        let preview = check().await;
        let reply = confirm(&app, &owner, preview["previewId"].as_str().unwrap()).await;
        assert_eq!(reply.status, StatusCode::OK, "{}", reply.json());
    }
}
