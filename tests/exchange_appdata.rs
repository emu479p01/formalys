//! P7 part 4: app data export, validated preview, replace and delete (Master Admin only).
use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode};
use formalys::access::Environment;
use formalys::auth::Caller;
use formalys::http::{app, state::*};
use formalys::schema;
use serde_json::{Value, json};
use std::io::Write;
use tower::ServiceExt;

const ORIGIN: &str = "https://forms.example.test";
const BOUNDARY: &str = "XBOUNDARYentity";

fn owner() -> Caller {
    Caller {
        account_id: 1,
        email: "owner@example.test".into(),
        is_owner: true,
        signed_in_at: 1,
    }
}

fn member() -> Caller {
    Caller {
        account_id: 2,
        email: "member@example.test".into(),
        is_owner: false,
        signed_in_at: 1,
    }
}

struct Harness {
    dir: std::path::PathBuf,
    app: axum::Router,
}

impl Drop for Harness {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

async fn raw(
    app: &axum::Router,
    method: &str,
    path: &str,
    caller: Option<Caller>,
    content_type: Option<String>,
    body: Vec<u8>,
) -> (StatusCode, HeaderMap, Vec<u8>) {
    let mut builder = Request::builder()
        .method(method)
        .uri(path)
        .header("host", "forms.example.test");
    if method != "GET" {
        builder = builder.header("origin", ORIGIN);
    }
    if let Some(content_type) = content_type {
        builder = builder.header("content-type", content_type);
    }
    let mut request = builder.body(Body::from(body)).unwrap();
    if let Some(caller) = caller {
        request.extensions_mut().insert(caller);
    }
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024 * 1024)
        .await
        .unwrap()
        .to_vec();
    (status, headers, bytes)
}

async fn send(
    app: &axum::Router,
    method: &str,
    path: &str,
    caller: Option<Caller>,
    body: Option<Value>,
    _: Option<()>,
) -> (StatusCode, Value) {
    let (content_type, bytes) = match body {
        Some(value) => (
            Some("application/json".to_string()),
            value.to_string().into_bytes(),
        ),
        None => (None, Vec::new()),
    };
    let (status, _, bytes) = raw(app, method, path, caller, content_type, bytes).await;
    (
        status,
        if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        },
    )
}

fn multipart(parts: &[(&str, Option<&str>, &[u8])]) -> (String, Vec<u8>) {
    let mut body = Vec::new();
    for (name, filename, data) in parts {
        body.extend_from_slice(format!("--{BOUNDARY}\r\n").as_bytes());
        match filename {
            Some(filename) => body.extend_from_slice(format!("Content-Disposition: form-data; name=\"{name}\"; filename=\"{filename}\"\r\nContent-Type: application/octet-stream\r\n\r\n").as_bytes()),
            None => body.extend_from_slice(format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n").as_bytes()),
        }
        body.extend_from_slice(data);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{BOUNDARY}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={BOUNDARY}"), body)
}

fn stranger() -> Caller {
    Caller {
        account_id: 3,
        email: "other@example.test".into(),
        is_owner: true,
        signed_in_at: 1,
    }
}

async fn harness() -> Harness {
    let dir = std::env::temp_dir().join(format!(
        "formalys-appdata-{:032x}",
        getrandom::u64().unwrap()
    ));
    std::fs::create_dir(&dir).unwrap();
    let db = schema::initialize(
        &dir.join("web.db"),
        schema::Instance { name: "test", environment: "DEV", origin: ORIGIN },
        |tx| {
            tx.execute_batch(
                "INSERT INTO FW_Account(id, email, display_name) VALUES(1,'owner@example.test','Owner');
                 INSERT INTO FW_Account(id, email, display_name) VALUES(2,'member@example.test','Member');
                 INSERT INTO FW_Account(id, email, display_name) VALUES(3,'other@example.test','Other');
                 INSERT INTO FW_InstanceOwner(id, account_id) VALUES(1,1);
                 INSERT INTO FW_AuthConfig(id, owner_email) VALUES(1,'owner@example.test');",
            )
        },
    )
    .unwrap();
    let app = app::build(AppState::new(
        InstanceInfo {
            name: "test".into(),
            environment: Environment::Dev,
            origin: ORIGIN.into(),
            state_dir: dir.clone(),
        },
        db,
    ));
    for artifact in [
        json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
        json!({"kind":"app","name":"other","dependsOn":["sales"],"models":[{"name":"Custom","layer":"CUS"}]}),
        json!({"kind":"table","name":"SALES_Order","app":"sales","model":"Custom","layer":"CUS","titleField":"code","fields":[{"name":"code","type":"string","mandatory":true},{"name":"qty","type":"int"}]}),
        json!({"kind":"table","name":"SALES_OrderLine","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"order","type":"reference","reference":{"table":"SALES_Order","onDelete":"cascade"}},{"name":"item","type":"string"},{"name":"qty","type":"int"}]}),
        json!({"kind":"table","name":"OTHER_Ref","app":"other","model":"Custom","layer":"CUS","fields":[{"name":"order","type":"reference","reference":{"table":"SALES_Order","onDelete":"restrict"}},{"name":"note","type":"string"}]}),
    ] {
        let (status, body) = send(
            &app,
            "POST",
            "/api/designer/artifacts",
            Some(owner()),
            Some(artifact),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    Harness { dir, app }
}

fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, data) in entries {
        writer
            .start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(data).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

async fn make_order(h: &Harness, code: &str) -> Value {
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Order",
        Some(owner()),
        Some(json!({"code": code, "qty": 1})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["id"].clone()
}

async fn export(h: &Harness) -> Vec<u8> {
    let (status, _, bytes) = raw(
        &h.app,
        "GET",
        "/api/system/app-data/sales/export",
        Some(owner()),
        None,
        Vec::new(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    bytes
}

async fn preview(h: &Harness, caller: Caller, bytes: &[u8]) -> (StatusCode, Value) {
    let (content_type, body) = multipart(&[("file", Some("sales.emuappdata"), bytes)]);
    let (status, _, out) = raw(
        &h.app,
        "POST",
        "/api/system/app-data/sales/import/preview",
        Some(caller),
        Some(content_type),
        body,
    )
    .await;
    (status, serde_json::from_slice(&out).unwrap_or(Value::Null))
}

async fn count_orders(h: &Harness) -> i64 {
    let (status, body) = send(
        &h.app,
        "GET",
        "/api/data/SALES_Order",
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["total"].as_i64().unwrap_or_else(|| {
        body["items"]
            .as_array()
            .map(|items| items.len() as i64)
            .unwrap_or(-1)
    })
}

#[tokio::test]
async fn owner_lists_and_exports_an_app_with_an_audit_row() {
    let h = harness().await;
    make_order(&h, "A").await;
    let (status, body) = send(
        &h.app,
        "GET",
        "/api/system/app-data",
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let sales = body["apps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|app| app["name"] == "sales")
        .unwrap()
        .clone();
    assert_eq!(sales["totalRows"], 1, "{body}");
    let bytes = export(&h).await;
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut manifest = String::new();
    std::io::Read::read_to_string(
        &mut archive.by_name("manifest.json").unwrap(),
        &mut manifest,
    )
    .unwrap();
    assert!(manifest.contains("emuframework-app-data"), "{manifest}");
    assert!(archive.by_name("tables/SALES_Order.ndjson").is_ok());
    let (_, body) = send(
        &h.app,
        "GET",
        "/api/system/app-data",
        Some(owner()),
        None,
        None,
    )
    .await;
    let sales = body["apps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|app| app["name"] == "sales")
        .unwrap()
        .clone();
    assert_eq!(sales["lastOperation"]["action"], "export");
}

#[tokio::test]
async fn preview_then_replace_restores_the_package_data() {
    let h = harness().await;
    make_order(&h, "KEEP").await;
    let bytes = export(&h).await;
    make_order(&h, "EXTRA").await;
    assert_eq!(count_orders(&h).await, 2);
    let (status, body) = preview(&h, owner(), &bytes).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let id = body["previewId"].as_str().unwrap().to_string();
    let replace = |confirmation: &str| json!({"previewId": id, "confirmation": confirmation});
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/system/app-data/sales/import/replace",
        Some(owner()),
        Some(replace("yes")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, _) = send(
        &h.app,
        "POST",
        "/api/system/app-data/sales/import/replace",
        Some(stranger()),
        Some(replace("sales")),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "only the instance owner reaches app data"
    );
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/system/app-data/sales/import/replace",
        Some(owner()),
        Some(replace("sales")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(count_orders(&h).await, 1);
    let (status, _) = send(
        &h.app,
        "POST",
        "/api/system/app-data/sales/import/replace",
        Some(owner()),
        Some(replace("sales")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::GONE, "a used preview is gone");
}

#[tokio::test]
async fn corrupt_and_unsafe_packages_are_refused_with_422() {
    let h = harness().await;
    let manifest = json!({"format":"emuframework-app-data","schemaVersion":1,"app":"sales","frameworkVersion":"0.1.0","tables":[]}).to_string();
    let traversal = zip_of(&[
        ("manifest.json", manifest.as_bytes()),
        ("../evil.ndjson", b""),
    ]);
    let (status, body) = preview(&h, owner(), &traversal).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let (status, body) = preview(&h, owner(), b"not a zip at all").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let wrong_app = zip_of(&[(
        "manifest.json",
        json!({"format":"emuframework-app-data","schemaVersion":1,"app":"other","tables":[]})
            .to_string()
            .as_bytes(),
    )]);
    let (status, body) = preview(&h, owner(), &wrong_app).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(body.to_string().contains("belongs to app"), "{body}");
    let tampered = zip_of(&[
        ("manifest.json", json!({"format":"emuframework-app-data","schemaVersion":1,"app":"sales","frameworkVersion":"0.1.0","tables":[
            {"name":"SALES_Order","schemaHash":"x","rowCount":0,"sha256":"x","bytes":0},
            {"name":"SALES_OrderLine","schemaHash":"x","rowCount":0,"sha256":"x","bytes":0}]}).to_string().as_bytes()),
        ("tables/SALES_Order.ndjson", b""),
        ("tables/SALES_OrderLine.ndjson", b""),
    ]);
    let (status, body) = preview(&h, owner(), &tampered).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(body.to_string().contains("Schema mismatch"), "{body}");
}

async fn apply_operations(h: &Harness, operations: Value) {
    let (_, snapshot) = send(
        &h.app,
        "GET",
        "/api/designer/snapshot",
        Some(owner()),
        None,
        None,
    )
    .await;
    let (status, checked) = send(
        &h.app,
        "POST",
        "/api/designer/change-sets/validate",
        Some(owner()),
        Some(json!({"version": 1, "baseRevision": snapshot["revision"], "source": "designer", "operations": operations})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{checked}");
    let (status, applied) = send(
        &h.app,
        "POST",
        "/api/designer/change-sets/apply",
        Some(owner()),
        Some(json!({"previewId": checked["previewId"], "confirmation": true, "confirmHighRisk": true})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{applied}");
}

/// Previews data for `other`, changes the app as told, and confirms the old preview.
async fn confirm_after(changes: &[Value]) -> (StatusCode, Value, i64) {
    let h = harness().await;
    let (status, _, bytes) = raw(
        &h.app,
        "GET",
        "/api/system/app-data/other/export",
        Some(owner()),
        None,
        Vec::new(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (content_type, body) = multipart(&[("file", Some("other.emuappdata"), &bytes)]);
    let (status, _, out) = raw(
        &h.app,
        "POST",
        "/api/system/app-data/other/import/preview",
        Some(owner()),
        Some(content_type),
        body,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let preview_id = serde_json::from_slice::<Value>(&out).unwrap()["previewId"].clone();
    for operations in changes {
        apply_operations(&h, operations.clone()).await;
    }
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/data/OTHER_Ref",
        Some(owner()),
        Some(json!({"note": "new"})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/system/app-data/other/import/replace",
        Some(owner()),
        Some(json!({"previewId": preview_id, "confirmation": "other"})),
        None,
    )
    .await;
    let (_, rows) = send(
        &h.app,
        "GET",
        "/api/data/OTHER_Ref",
        Some(owner()),
        None,
        None,
    )
    .await;
    let total = rows["total"].as_i64().unwrap_or_else(|| {
        rows["items"]
            .as_array()
            .map_or(-1, |items| items.len() as i64)
    });
    (status, body, total)
}

fn remove_other() -> Vec<Value> {
    vec![
        json!({"op":"delete","kind":"table","name":"OTHER_Ref"}),
        json!({"op":"delete","kind":"app","name":"other"}),
    ]
}

fn create_other() -> Vec<Value> {
    [
        json!({"kind":"app","name":"other","dependsOn":["sales"],"models":[{"name":"Custom","layer":"CUS"}]}),
        json!({"kind":"table","name":"OTHER_Ref","app":"other","model":"Custom","layer":"CUS","fields":[{"name":"order","type":"reference","reference":{"table":"SALES_Order","onDelete":"restrict"}},{"name":"note","type":"string"}]}),
    ]
    .into_iter()
    .map(|artifact| json!({"op":"upsert","kind":artifact["kind"],"name":artifact["name"],"artifact":artifact}))
    .collect()
}

#[tokio::test]
async fn a_preview_ends_when_its_app_is_deleted_and_created_again() {
    let (status, body, rows) = confirm_after(&[json!(remove_other()), json!(create_other())]).await;
    assert_eq!(status, StatusCode::GONE, "{body}");
    assert_eq!(body["code"], "gone", "{body}");
    assert_eq!(rows, 1);
}

#[tokio::test]
async fn a_preview_ends_when_its_app_is_replaced_in_one_change() {
    let both: Vec<Value> = remove_other().into_iter().chain(create_other()).collect();
    let (status, body, rows) = confirm_after(&[json!(both)]).await;
    assert_eq!(status, StatusCode::GONE, "{body} rows={rows}");
    assert_eq!(rows, 1);
}

#[tokio::test]
async fn delete_needs_typed_confirmation_and_respects_other_apps() {
    let h = harness().await;
    let order_id = make_order(&h, "B").await;
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/data/OTHER_Ref",
        Some(owner()),
        Some(json!({"order": order_id, "note": "x"})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = send(
        &h.app,
        "DELETE",
        "/api/system/app-data/sales",
        Some(owner()),
        Some(json!({"confirmation": "x"})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = send(
        &h.app,
        "DELETE",
        "/api/system/app-data/sales",
        Some(owner()),
        Some(json!({"confirmation": "sales"})),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "other app still references the orders: {body}"
    );
}

#[tokio::test]
async fn non_owners_and_unknown_apps_are_refused_alike() {
    let h = harness().await;
    let (member_status, _, _) = raw(
        &h.app,
        "GET",
        "/api/system/app-data",
        Some(member()),
        None,
        Vec::new(),
    )
    .await;
    assert!(
        member_status == StatusCode::FORBIDDEN || member_status == StatusCode::NOT_FOUND,
        "{member_status}"
    );
    let (unknown, _) = send(
        &h.app,
        "GET",
        "/api/system/app-data/nope/export",
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(unknown, StatusCode::NOT_FOUND);
}

// ---- Packages from another instance (P7 item 4 of round 2) ----

async fn secret_customers(h: &Harness) {
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(json!({"kind":"table","name":"SALES_Customer","app":"sales","model":"Custom","layer":"CUS","titleField":"name","fields":[{"name":"name","type":"string","mandatory":true},{"name":"secret","type":"string","encrypted":true}]})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

async fn make_customer(h: &Harness, name: &str, secret: &str) {
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Customer",
        Some(owner()),
        Some(json!({"name": name, "secret": secret})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

fn secret_values(h: &Harness) -> Vec<Option<String>> {
    let db = rusqlite::Connection::open(h.dir.join("web.db")).unwrap();
    let mut stmt = db
        .prepare("SELECT secret FROM SALES_Customer ORDER BY id")
        .unwrap();
    stmt.query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

#[tokio::test]
async fn a_package_from_another_instance_names_the_unreadable_fields_and_stores_them_empty() {
    let source = harness().await;
    secret_customers(&source).await;
    make_customer(&source, "Acme", "classified value").await;
    let bytes = export(&source).await;
    // The manifest names the key, never the key itself.
    let manifest = String::from_utf8_lossy(&zip_entry(&bytes, "manifest.json")).to_string();
    assert!(manifest.contains("encryptionKeyId"), "{manifest}");
    assert!(!manifest.contains("classified value"));

    let target = harness().await;
    secret_customers(&target).await;
    make_customer(&target, "Local", "local value").await;
    let (status, body) = preview(&target, owner(), &bytes).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["encryptionKeyMatches"], false, "{body}");
    assert_eq!(
        body["unreadableFields"],
        json!(["SALES_Customer.secret"]),
        "{body}"
    );
    let id = body["previewId"].as_str().unwrap().to_string();

    // A replace needs the extra confirmation, and a refused replace keeps the preview.
    let (status, body) = send(
        &target.app,
        "POST",
        "/api/system/app-data/sales/import/replace",
        Some(owner()),
        Some(json!({"previewId": id, "confirmation": "sales"})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(body.to_string().contains("stored empty"), "{body}");
    let (status, body) = send(
        &target.app,
        "POST",
        "/api/system/app-data/sales/import/replace",
        Some(owner()),
        Some(json!({"previewId": id, "confirmation": "sales", "clearUnreadableFields": true})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // Nothing that nobody can read is stored: the field is empty, not ciphertext.
    assert_eq!(
        secret_values(&target),
        vec![None],
        "the imported row has an empty secret"
    );
}

#[tokio::test]
async fn a_package_from_the_same_instance_restores_encrypted_fields_without_extra_confirmation() {
    let h = harness().await;
    secret_customers(&h).await;
    make_customer(&h, "Acme", "classified value").await;
    let bytes = export(&h).await;
    let (status, body) = preview(&h, owner(), &bytes).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["encryptionKeyMatches"], true, "{body}");
    assert_eq!(body["unreadableFields"], json!([]), "{body}");
    let id = body["previewId"].as_str().unwrap().to_string();
    make_customer(&h, "Later", "later value").await;
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/system/app-data/sales/import/replace",
        Some(owner()),
        Some(json!({"previewId": id, "confirmation": "sales"})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(secret_values(&h).len(), 1);
    assert!(
        secret_values(&h)[0].is_some(),
        "the encrypted value came back"
    );
}

fn zip_entry(bytes: &[u8], name: &str) -> Vec<u8> {
    use std::io::Read;
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes.to_vec())).unwrap();
    let mut out = Vec::new();
    archive
        .by_name(name)
        .unwrap()
        .read_to_end(&mut out)
        .unwrap();
    out
}
