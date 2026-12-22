//! P7 part 3: data entity export and import (CSV ZIP and XLSX packages, preview, commit, error file).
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

async fn harness() -> Harness {
    let dir = std::env::temp_dir().join(format!(
        "formalys-entity-{:032x}",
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
        json!({"kind":"table","name":"SALES_Order","app":"sales","model":"Custom","layer":"CUS","titleField":"code","fields":[{"name":"code","type":"string","mandatory":true},{"name":"qty","type":"int"}]}),
        json!({"kind":"table","name":"SALES_OrderLine","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"order","type":"reference","reference":{"table":"SALES_Order","onDelete":"cascade"}},{"name":"item","type":"string"},{"name":"qty","type":"int"}]}),
        json!({"kind":"dataEntity","name":"SALES_OrderEntity","app":"sales","model":"Custom","layer":"CUS","rootTable":"SALES_Order","businessKey":["code"],"fields":["code","qty"],"lines":[{"name":"lines","table":"SALES_OrderLine","parentReference":"order","fields":["item","qty"],"lineKeys":["item"]}]}),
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

async fn create_order(h: &Harness, code: &str, item: &str) -> Value {
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Order",
        Some(owner()),
        Some(json!({"code": code, "qty": 2})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["id"].clone();
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/data/SALES_OrderLine",
        Some(owner()),
        Some(json!({"order": id, "item": item, "qty": 1})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    id
}

async fn export_zip(h: &Harness) -> Vec<u8> {
    let (status, _, bytes) = raw(
        &h.app,
        "GET",
        "/api/data-entities/SALES_OrderEntity/export?format=csv",
        Some(owner()),
        None,
        Vec::new(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    bytes
}

async fn preview(h: &Harness, caller: Caller, filename: &str, bytes: &[u8]) -> (StatusCode, Value) {
    let (content_type, body) = multipart(&[("file", Some(filename), bytes)]);
    let (status, _, out) = raw(
        &h.app,
        "POST",
        "/api/data-entities/SALES_OrderEntity/import/preview",
        Some(caller),
        Some(content_type),
        body,
    )
    .await;
    (status, serde_json::from_slice(&out).unwrap_or(Value::Null))
}

#[tokio::test]
async fn csv_package_round_trips_with_formula_safe_keys() {
    let h = harness().await;
    create_order(&h, "=A-1", "pen").await;
    let bytes = export_zip(&h).await;
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes.clone())).unwrap();
    let mut header = String::new();
    std::io::Read::read_to_string(&mut archive.by_name("Header.csv").unwrap(), &mut header)
        .unwrap();
    assert!(
        header.contains("'=A-1"),
        "formula escaped in package: {header}"
    );

    let (status, body) = preview(&h, owner(), "orders.zip", &bytes).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["documents"], 1);
    let preview_id = body["previewId"].as_str().unwrap().to_string();
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/data-entities/SALES_OrderEntity/import/commit",
        Some(owner()),
        Some(json!({"previewId": preview_id})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["updated"], 1, "{body}");
    assert_eq!(body["failed"], 0, "{body}");
    assert!(body["errorFile"].is_null(), "{body}");

    let (status, body) = send(
        &h.app,
        "GET",
        "/api/data/SALES_Order?search=A-1",
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body.to_string().contains("=A-1"),
        "key restored without escape: {body}"
    );
}

#[tokio::test]
async fn a_committed_preview_cannot_be_replayed() {
    let h = harness().await;
    create_order(&h, "R-1", "pen").await;
    let bytes = export_zip(&h).await;
    let (pstatus, body) = preview(&h, owner(), "orders.zip", &bytes).await;
    assert_eq!(pstatus, StatusCode::OK, "{body}");
    let preview_id = body["previewId"].as_str().unwrap().to_string();
    let commit = json!({"previewId": preview_id});
    let (first, _) = send(
        &h.app,
        "POST",
        "/api/data-entities/SALES_OrderEntity/import/commit",
        Some(owner()),
        Some(commit.clone()),
        None,
    )
    .await;
    assert_eq!(first, StatusCode::OK);
    let (second, body) = send(
        &h.app,
        "POST",
        "/api/data-entities/SALES_OrderEntity/import/commit",
        Some(owner()),
        Some(commit),
        None,
    )
    .await;
    assert_eq!(second, StatusCode::GONE, "{body}");
    let (unknown, _) = send(
        &h.app,
        "POST",
        "/api/data-entities/SALES_OrderEntity/import/commit",
        Some(owner()),
        Some(json!({"previewId": "0".repeat(32)})),
        None,
    )
    .await;
    assert_eq!(unknown, StatusCode::GONE);
}

#[tokio::test]
async fn unsafe_package_paths_are_refused() {
    let h = harness().await;
    let manifest = json!({
        "format": "emuframework-data-entity", "schemaVersion": 1, "cellEscape": "apostrophe-v1",
        "entity": "SALES_OrderEntity",
        "sources": [{"name": "Header", "file": "../Header.csv"}]
    })
    .to_string();
    let bytes = zip_of(&[
        ("manifest.json", manifest.as_bytes()),
        ("../Header.csv", b"code\nA\n"),
    ]);
    let (status, body) = preview(&h, owner(), "bad.zip", &bytes).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
}

#[tokio::test]
async fn a_bad_document_is_reported_in_the_error_file() {
    let h = harness().await;
    let manifest = json!({
        "format": "emuframework-data-entity", "schemaVersion": 1, "cellEscape": "apostrophe-v1",
        "entity": "SALES_OrderEntity",
        "sources": [{"name": "Header", "file": "Header.csv"}]
    })
    .to_string();
    let header = "\u{feff}code,qty\nGOOD,2\n,3\n";
    let bytes = zip_of(&[
        ("manifest.json", manifest.as_bytes()),
        ("Header.csv", header.as_bytes()),
    ]);
    let (status, body) = preview(&h, owner(), "mixed.zip", &bytes).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let preview_id = body["previewId"].as_str().unwrap().to_string();
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/data-entities/SALES_OrderEntity/import/commit",
        Some(owner()),
        Some(json!({"previewId": preview_id})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["inserted"], 1, "{body}");
    assert_eq!(body["failed"], 1, "{body}");
    let link = body["errorFile"].as_str().unwrap().to_string();
    let (status, headers, text) = raw(&h.app, "GET", &link, Some(owner()), None, Vec::new()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["content-type"], "text/csv; charset=utf-8");
    let text = String::from_utf8(text).unwrap();
    assert!(text.starts_with("document,key,error"), "{text}");
    let (status, _, _) = raw(
        &h.app,
        "GET",
        &format!("/api/data-entities/jobs/{}/errors", "0".repeat(32)),
        Some(owner()),
        None,
        Vec::new(),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn refused_and_missing_entities_look_the_same() {
    let h = harness().await;
    let (refused, _, _) = raw(
        &h.app,
        "GET",
        "/api/data-entities/SALES_OrderEntity/export?format=csv",
        Some(member()),
        None,
        Vec::new(),
    )
    .await;
    let (missing, _, _) = raw(
        &h.app,
        "GET",
        "/api/data-entities/NOPE/export",
        Some(owner()),
        None,
        Vec::new(),
    )
    .await;
    assert_eq!(refused, StatusCode::NOT_FOUND);
    assert_eq!(missing, StatusCode::NOT_FOUND);
    let (status, _) = preview(&h, member(), "x.zip", b"not a zip").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn xlsx_package_imports_with_header_and_line_sheets() {
    use rust_xlsxwriter::Workbook;
    let h = harness().await;
    let mut workbook = Workbook::new();
    let header = workbook.add_worksheet();
    header.set_name("Header").unwrap();
    header.write_string(0, 0, "code").unwrap();
    header.write_string(0, 1, "qty").unwrap();
    header.write_string(1, 0, "X-9").unwrap();
    header.write_number(1, 1, 4.0).unwrap();
    let lines = workbook.add_worksheet();
    lines.set_name("lines").unwrap();
    lines.write_string(0, 0, "code").unwrap();
    lines.write_string(0, 1, "item").unwrap();
    lines.write_string(0, 2, "qty").unwrap();
    lines.write_string(1, 0, "X-9").unwrap();
    lines.write_string(1, 1, "box").unwrap();
    lines.write_number(1, 2, 3.0).unwrap();
    let bytes = workbook.save_to_buffer().unwrap();
    let (status, body) = preview(&h, owner(), "orders.xlsx", &bytes).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["documents"], 1);
    let preview_id = body["previewId"].as_str().unwrap().to_string();
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/data-entities/SALES_OrderEntity/import/commit",
        Some(owner()),
        Some(json!({"previewId": preview_id})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["inserted"], 1, "{body}");
    assert_eq!(body["linesInserted"], 1, "{body}");
}
