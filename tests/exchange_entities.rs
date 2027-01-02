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

/// Deletes the app and creates it again in one change. `more` is only deleted.
async fn replace_sales(app: &axum::Router, more: &[(&str, &str)]) {
    let (_, snapshot) = send(
        app,
        "GET",
        "/api/designer/snapshot",
        Some(owner()),
        None,
        None,
    )
    .await;
    let artifacts = [
        json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
        json!({"kind":"table","name":"SALES_Order","app":"sales","model":"Custom","layer":"CUS","titleField":"code","fields":[{"name":"code","type":"string","mandatory":true},{"name":"qty","type":"int"}]}),
        json!({"kind":"table","name":"SALES_OrderLine","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"order","type":"reference","reference":{"table":"SALES_Order","onDelete":"cascade"}},{"name":"item","type":"string"},{"name":"qty","type":"int"}]}),
        json!({"kind":"dataEntity","name":"SALES_OrderEntity","app":"sales","model":"Custom","layer":"CUS","rootTable":"SALES_Order","businessKey":["code"],"fields":["code","qty"],"lines":[{"name":"lines","table":"SALES_OrderLine","parentReference":"order","fields":["item","qty"],"lineKeys":["item"]}]}),
    ];
    let mut operations: Vec<Value> = more
        .iter()
        .map(|(kind, name)| json!({"op":"delete","kind":kind,"name":name}))
        .collect();
    operations.extend(
        artifacts
            .iter()
            .rev()
            .map(|artifact| json!({"op":"delete","kind":artifact["kind"],"name":artifact["name"]})),
    );
    operations.extend(artifacts.iter().map(
        |artifact| json!({"op":"upsert","kind":artifact["kind"],"name":artifact["name"],"artifact":artifact}),
    ));
    let (status, checked) = send(
        app,
        "POST",
        "/api/designer/change-sets/validate",
        Some(owner()),
        Some(json!({"version": 1, "baseRevision": snapshot["revision"], "source": "designer", "operations": operations})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{checked}");
    let (status, applied) = send(
        app,
        "POST",
        "/api/designer/change-sets/apply",
        Some(owner()),
        Some(json!({"previewId": checked["previewId"], "confirmation": true, "confirmHighRisk": true})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{applied}");
}

#[tokio::test]
async fn a_staged_import_ends_when_its_app_is_replaced() {
    let h = harness().await;
    create_order(&h, "R-1", "pen").await;
    let bytes = export_zip(&h).await;
    let (status, body) = preview(&h, owner(), "orders.zip", &bytes).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let preview_id = body["previewId"].clone();
    replace_sales(&h.app, &[]).await;
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/data-entities/SALES_OrderEntity/import/commit",
        Some(owner()),
        Some(json!({"previewId": preview_id})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::GONE, "{body}");
}

#[tokio::test]
async fn a_preview_made_while_the_workspace_changes_is_not_staged() {
    let h = harness().await;
    create_order(&h, "R-1", "pen").await;
    let bytes = export_zip(&h).await;
    formalys::auth::recheck::seam::set(&h.dir, |point, db| {
        if point == "entity_stage" {
            db.execute_batch("UPDATE FW_Revision SET revision=revision+1")
                .unwrap();
        }
    });
    let (status, body) = preview(&h, owner(), "orders.zip", &bytes).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "stale_revision", "{body}");
    let db = rusqlite::Connection::open(h.dir.join("web.db")).unwrap();
    let staged: i64 = db
        .query_row("SELECT count(*) FROM FW_DataJob", [], |row| row.get(0))
        .unwrap();
    assert_eq!(staged, 0);
}

/// Starts an import of 25 documents and holds it before its second batch.
async fn held_import(h: &Harness) -> HeldImport {
    use rust_xlsxwriter::Workbook;
    use std::sync::{Mutex, mpsc::channel};
    // A listening script gives each batch a point between two lock holds.
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(json!({"kind":"script","name":"SALES_Rules","app":"sales","model":"Custom","layer":"CUS",
            "code":"kernel.events.on('SALES_Order', 'onInserting', () => {});"})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let mut workbook = Workbook::new();
    let header = workbook.add_worksheet();
    header.set_name("Header").unwrap();
    header.write_string(0, 0, "code").unwrap();
    for row in 1..=25 {
        header.write_string(row, 0, format!("B-{row}")).unwrap();
    }
    let bytes = workbook.save_to_buffer().unwrap();
    let (status, body) = preview(h, owner(), "orders.xlsx", &bytes).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let preview_id = body["previewId"].as_str().unwrap().to_string();

    let (started_in, started) = channel();
    let (release, release_in) = channel::<()>();
    let held = Mutex::new((0, started_in, release_in));
    formalys::js::test_seam::on_ready(&h.dir, move || {
        let mut held = held.lock().unwrap();
        held.0 += 1;
        if held.0 == 2 {
            held.1.send(()).unwrap();
            let _ = held.2.recv_timeout(std::time::Duration::from_secs(30));
        }
    });
    let app = h.app.clone();
    let id = preview_id.clone();
    let import = tokio::spawn(async move {
        send(
            &app,
            "POST",
            "/api/data-entities/SALES_OrderEntity/import/commit",
            Some(owner()),
            Some(json!({"previewId": id})),
            None,
        )
        .await
    });
    tokio::task::spawn_blocking(move || started.recv_timeout(std::time::Duration::from_secs(30)))
        .await
        .unwrap()
        .expect("no second batch");
    (release, import, preview_id)
}

type HeldImport = (
    std::sync::mpsc::Sender<()>,
    tokio::task::JoinHandle<(StatusCode, Value)>,
    String,
);

#[tokio::test(flavor = "multi_thread")]
async fn a_running_import_stops_when_its_app_is_replaced() {
    let h = harness().await;
    let (release, import, preview_id) = held_import(&h).await;
    replace_sales(&h.app, &[("script", "SALES_Rules")]).await;
    release.send(()).unwrap();
    let (status, body) = import.await.unwrap();
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "stale_revision", "{body}");
    assert!(
        body["error"]
            .as_str()
            .unwrap()
            .contains("20 documents saved"),
        "{body}"
    );
    let db = rusqlite::Connection::open(h.dir.join("web.db")).unwrap();
    let (status, error): (String, String) = db
        .query_row(
            "SELECT status, error FROM FW_DataJob WHERE jobId=?1",
            [&preview_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(status, "failed");
    assert!(error.contains("20 documents saved"), "{error}");
    let rows: i64 = db
        .query_row("SELECT count(*) FROM SALES_Order", [], |row| row.get(0))
        .unwrap();
    assert_eq!(rows, 20);
}

/// Applies one change set of these operations.
async fn apply_operations(app: &axum::Router, operations: Value) {
    let (_, snapshot) = send(
        app,
        "GET",
        "/api/designer/snapshot",
        Some(owner()),
        None,
        None,
    )
    .await;
    let (status, checked) = send(
        app,
        "POST",
        "/api/designer/change-sets/validate",
        Some(owner()),
        Some(json!({"version": 1, "baseRevision": snapshot["revision"], "source": "designer", "operations": operations})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{checked}");
    let (status, applied) = send(
        app,
        "POST",
        "/api/designer/change-sets/apply",
        Some(owner()),
        Some(json!({"previewId": checked["previewId"], "confirmation": true, "confirmHighRisk": true})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{applied}");
}

fn delete_entity() -> Value {
    json!([{"op":"delete","kind":"dataEntity","name":"SALES_OrderEntity"}])
}

#[tokio::test(flavor = "multi_thread")]
async fn a_running_import_stops_when_its_entity_is_deleted() {
    let h = harness().await;
    let (release, import, _) = held_import(&h).await;
    apply_operations(&h.app, delete_entity()).await;
    release.send(()).unwrap();
    let (status, body) = import.await.unwrap();
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "stale_revision", "{body}");
    let db = rusqlite::Connection::open(h.dir.join("web.db")).unwrap();
    let rows: i64 = db
        .query_row("SELECT count(*) FROM SALES_Order", [], |row| row.get(0))
        .unwrap();
    assert_eq!(rows, 20);
}

#[tokio::test]
async fn a_staged_import_ends_when_its_entity_is_deleted() {
    let h = harness().await;
    create_order(&h, "R-1", "pen").await;
    let bytes = export_zip(&h).await;
    let (status, body) = preview(&h, owner(), "orders.zip", &bytes).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    apply_operations(&h.app, delete_entity()).await;
    let db = rusqlite::Connection::open(h.dir.join("web.db")).unwrap();
    let job: String = db
        .query_row("SELECT status FROM FW_DataJob", [], |row| row.get(0))
        .unwrap();
    assert_eq!(job, "expired");
}

#[tokio::test]
async fn an_import_ended_after_its_last_batch_keeps_the_note() {
    let h = harness().await;
    create_order(&h, "R-1", "pen").await;
    let bytes = export_zip(&h).await;
    let (status, body) = preview(&h, owner(), "orders.zip", &bytes).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let preview_id = body["previewId"].as_str().unwrap().to_string();
    formalys::auth::recheck::seam::set(&h.dir, |point, db| {
        if point == "import_close" {
            let job: String = db
                .query_row("SELECT jobId FROM FW_DataJob", [], |row| row.get(0))
                .unwrap();
            formalys::data::exchange::interrupt_job(db, &job).unwrap();
        }
    });
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/data-entities/SALES_OrderEntity/import/commit",
        Some(owner()),
        Some(json!({"previewId": preview_id})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "stale_revision", "{body}");
    let db = rusqlite::Connection::open(h.dir.join("web.db")).unwrap();
    let (status, error, input): (String, String, Option<String>) = db
        .query_row(
            "SELECT status, error, inputPath FROM FW_DataJob WHERE jobId=?1",
            [&preview_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(status, "failed");
    assert!(error.contains("1 documents saved"), "{error}");
    assert_eq!(input, None);
    assert!(
        !h.dir
            .join("jobs")
            .join(format!("{preview_id}.json"))
            .exists()
    );
}

fn upsert(artifact: Value) -> Value {
    json!({"op":"upsert","kind":artifact["kind"],"name":artifact["name"],"artifact":artifact})
}

fn line_table() -> Value {
    json!({"kind":"table","name":"SALES_OrderLine","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"order","type":"reference","reference":{"table":"SALES_Order","onDelete":"cascade"}},{"name":"item","type":"string"},{"name":"qty","type":"int"}]})
}

/// A workbook that holds only the header sheet.
fn workbook_of(rows: &[&[&str]]) -> Vec<u8> {
    let mut workbook = rust_xlsxwriter::Workbook::new();
    let sheet = workbook.add_worksheet();
    sheet.set_name("Header").unwrap();
    for (row, cells) in rows.iter().enumerate() {
        for (column, cell) in cells.iter().enumerate() {
            sheet
                .write_string(row as u32, column as u16, *cell)
                .unwrap();
        }
    }
    workbook.save_to_buffer().unwrap()
}

fn job_statuses(h: &Harness) -> Vec<(String, String)> {
    let db = rusqlite::Connection::open(h.dir.join("web.db")).unwrap();
    let mut stmt = db
        .prepare("SELECT entityName, status FROM FW_DataJob ORDER BY entityName")
        .unwrap();
    stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

async fn staged(h: &Harness) {
    create_order(h, "R-1", "pen").await;
    let bytes = export_zip(h).await;
    let (status, body) = preview(h, owner(), "orders.zip", &bytes).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_running_import_stops_when_a_line_table_is_created_again() {
    let h = harness().await;
    let (release, import, _) = held_import(&h).await;
    apply_operations(
        &h.app,
        json!([{"op":"delete","kind":"table","name":"SALES_OrderLine"}, upsert(line_table())]),
    )
    .await;
    release.send(()).unwrap();
    let (status, body) = import.await.unwrap();
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "stale_revision", "{body}");
}

#[tokio::test]
async fn a_staged_import_stays_when_a_line_table_is_updated() {
    let h = harness().await;
    staged(&h).await;
    let mut table = line_table();
    table["label"] = json!("Lines");
    apply_operations(&h.app, json!([upsert(table)])).await;
    assert_eq!(job_statuses(&h)[0].1, "staged");
}

#[tokio::test]
async fn a_staged_import_ends_when_the_app_of_its_root_table_is_replaced() {
    let h = harness().await;
    let base = json!({"kind":"app","name":"base","models":[{"name":"Custom","layer":"CUS"}]});
    let item = json!({"kind":"table","name":"BASE_Item","app":"base","model":"Custom","layer":"CUS","fields":[{"name":"code","type":"string","mandatory":true}],"indexes":[{"name":"BASE_ItemCode","fields":["code"],"unique":true}]});
    let sales = json!({"kind":"app","name":"sales","dependsOn":["base"],"models":[{"name":"Custom","layer":"CUS"}]});
    let entity = json!({"kind":"dataEntity","name":"SALES_ItemEntity","app":"sales","model":"Custom","layer":"CUS","rootTable":"BASE_Item","businessKey":["code"],"fields":["code"]});
    apply_operations(
        &h.app,
        json!([
            upsert(base.clone()),
            upsert(item.clone()),
            upsert(sales),
            upsert(entity)
        ]),
    )
    .await;
    let bytes = workbook_of(&[&["code"], &["A"]]);
    let (content_type, body) = multipart(&[("file", Some("items.xlsx"), &bytes)]);
    let (status, _, bytes) = raw(
        &h.app,
        "POST",
        "/api/data-entities/SALES_ItemEntity/import/preview",
        Some(owner()),
        Some(content_type),
        body,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&bytes)
    );
    apply_operations(
        &h.app,
        json!([{"op":"delete","kind":"app","name":"base"}, upsert(base), upsert(item)]),
    )
    .await;
    assert_eq!(job_statuses(&h)[0].1, "expired");
}

#[tokio::test]
async fn a_staged_import_stays_when_an_unused_lower_layer_of_its_entity_is_removed() {
    let h = harness().await;
    let app = json!({"kind":"app","name":"sales","models":[{"name":"Base","layer":"SYS"},{"name":"Custom","layer":"CUS"}]});
    let lower = json!({"kind":"dataEntity","name":"SALES_OrderEntity","app":"sales","model":"Base","layer":"SYS","rootTable":"SALES_Order","businessKey":["code"],"fields":["code"]});
    apply_operations(&h.app, json!([upsert(app), upsert(lower)])).await;
    staged(&h).await;
    apply_operations(
        &h.app,
        json!([{"op":"delete","kind":"dataEntity","name":"SALES_OrderEntity","app":"sales","model":"Base"}]),
    )
    .await;
    assert_eq!(job_statuses(&h)[0].1, "staged");
}

#[tokio::test]
async fn an_import_that_cannot_write_its_error_file_does_not_stay_running() {
    let h = harness().await;
    let bytes = workbook_of(&[&["code", "qty"], &["A", "nope"]]);
    let (status, preview) = preview(&h, owner(), "orders.xlsx", &bytes).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let id = preview["previewId"].as_str().unwrap();
    // A directory in its place: the error file cannot be written.
    std::fs::create_dir(h.dir.join("jobs").join(format!("{id}-errors.csv"))).unwrap();
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/data-entities/SALES_OrderEntity/import/commit",
        Some(owner()),
        Some(json!({"previewId": id})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
    for _ in 0..200 {
        if job_statuses(&h)[0].1 == "failed" {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("the job stayed {:?}", job_statuses(&h));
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

// ---- Interrupted data entity import (P7 item 3 of round 2) ----

#[tokio::test]
async fn an_interrupted_entity_import_says_where_to_continue_and_a_rerun_creates_no_duplicates() {
    use axum::http::Request;
    use tower::ServiceExt;
    let h = harness().await;
    const DOCS: usize = 400;
    let mut header = String::from("code,qty\n");
    for n in 0..DOCS {
        header.push_str(&format!("E{n:04},1\n"));
    }
    let manifest = json!({
        "format": "emuframework-data-entity",
        "schemaVersion": 1,
        "cellEscape": "apostrophe-v1",
        "entity": "SALES_OrderEntity",
        "exportedAt": "2026-12-22T00:00:00Z",
        "sources": [{"name": "Header", "file": "Header.csv"}]
    })
    .to_string();
    let package = zip_of(&[
        ("manifest.json", manifest.as_bytes()),
        ("Header.csv", header.as_bytes()),
    ]);
    let saved = || {
        rusqlite::Connection::open(h.dir.join("web.db"))
            .unwrap()
            .query_row(
                "SELECT count(*) FROM SALES_Order WHERE code LIKE 'E%'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap()
    };

    let (status, body) = preview(&h, owner(), "orders.zip", &package).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let preview_id = body["previewId"].as_str().unwrap().to_string();
    let commit = |id: &str| {
        let mut request = Request::builder()
            .method("POST")
            .uri("/api/data-entities/SALES_OrderEntity/import/commit")
            .header("host", "forms.example.test")
            .header("origin", ORIGIN)
            .header("content-type", "application/json")
            .body(axum::body::Body::from(json!({"previewId": id}).to_string()))
            .unwrap();
        request.extensions_mut().insert(owner());
        request
    };
    let app = h.app.clone();
    let request = commit(&preview_id);
    let import = tokio::spawn(async move { app.oneshot(request).await });
    // The client goes away as soon as the first chunk is saved.
    while saved() == 0 && !import.is_finished() {
        tokio::task::yield_now().await;
    }
    import.abort();

    let job = rusqlite::Connection::open(h.dir.join("web.db")).unwrap();
    let mut found = None;
    for _ in 0..400 {
        let row: (String, Option<String>) = job
            .query_row(
                "SELECT status, error FROM FW_DataJob WHERE jobId = ?1",
                [&preview_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        if row.0 != "running" {
            found = Some(row);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    let (status, error) = found.expect("the interrupted job is no longer running");
    assert_eq!(status, "failed");
    let saved_docs = saved();
    assert!(
        saved_docs > 0 && saved_docs % 20 == 0,
        "whole chunks only: {saved_docs}"
    );
    assert_eq!(
        error.unwrap(),
        format!(
            "Interrupted: {saved_docs} documents saved, 0 skipped; continue from document {}",
            saved_docs + 1
        )
    );

    // A new preview of the same package updates what was saved and creates the rest.
    let (status, body) = preview(&h, owner(), "orders.zip", &package).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let rerun = body["previewId"].as_str().unwrap().to_string();
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/data-entities/SALES_OrderEntity/import/commit",
        Some(owner()),
        Some(json!({"previewId": rerun})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["updated"].as_i64(), Some(saved_docs), "{body}");
    assert_eq!(
        body["inserted"].as_i64(),
        Some(DOCS as i64 - saved_docs),
        "{body}"
    );
    assert_eq!(saved(), DOCS as i64, "no duplicates");
}

/// A preview made by someone else looks exactly like a missing one: same status, same text.
#[tokio::test]
async fn another_persons_entity_preview_looks_missing() {
    let h = harness().await;
    create_order(&h, "ONE", "pen").await;
    let bytes = export_zip(&h).await;
    let (status, body) = preview(&h, owner(), "orders.zip", &bytes).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let preview_id = body["previewId"].as_str().unwrap().to_string();
    let other = Caller {
        account_id: 1,
        email: "other@example.test".into(),
        is_owner: true,
        signed_in_at: 1,
    };
    let (other_status, other_body) = send(
        &h.app,
        "POST",
        "/api/data-entities/SALES_OrderEntity/import/commit",
        Some(other),
        Some(json!({"previewId": preview_id})),
        None,
    )
    .await;
    let (missing_status, missing_body) = send(
        &h.app,
        "POST",
        "/api/data-entities/SALES_OrderEntity/import/commit",
        Some(owner()),
        Some(json!({"previewId": "0".repeat(32)})),
        None,
    )
    .await;
    assert_eq!(other_status, StatusCode::GONE, "{other_body}");
    assert_eq!(other_status, missing_status);
    assert_eq!(other_body, missing_body);
}
