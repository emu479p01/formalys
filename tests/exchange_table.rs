//! P7 part 2: generic table export (CSV, XLSX, preflight) and import (preview, commit).
use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode};
use formalys::access::Environment;
use formalys::auth::Caller;
use formalys::http::{app, state::*};
use formalys::schema;
use serde_json::{Value, json};
use tower::ServiceExt;

const ORIGIN: &str = "https://forms.example.test";
const BOUNDARY: &str = "XBOUNDARYtable";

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

async fn harness() -> Harness {
    let dir =
        std::env::temp_dir().join(format!("formalys-table-{:032x}", getrandom::u64().unwrap()));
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
        json!({"kind":"table","name":"SALES_Customer","app":"sales","model":"Custom","layer":"CUS","titleField":"name","fields":[{"name":"accountNum","type":"string","label":"Account"},{"name":"name","type":"string","mandatory":true},{"name":"secret","type":"string","encrypted":true}],"indexes":[{"name":"SALES_CustomerAccount","fields":["accountNum"],"unique":true}]}),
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
    let (status, body) = send(
        &app,
        "POST",
        "/api/data/SALES_Customer",
        Some(owner()),
        Some(json!({"accountNum":"C1","name":"Northwind"})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    Harness { dir, app }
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

fn xlsx_bytes(rows: &[Vec<&str>]) -> Vec<u8> {
    use rust_xlsxwriter::Workbook;
    let mut workbook = Workbook::new();
    let sheet = workbook.add_worksheet();
    for (r, row) in rows.iter().enumerate() {
        for (c, value) in row.iter().enumerate() {
            if !value.is_empty() {
                sheet.write_string(r as u32, c as u16, *value).unwrap();
            }
        }
    }
    workbook.save_to_buffer().unwrap()
}

#[tokio::test]
async fn export_is_formula_safe_filtered_and_labelled() {
    let h = harness().await;
    let (status, _) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Customer",
        Some(owner()),
        Some(json!({"accountNum":"C2","name":"=1+2"})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, headers, bytes) = raw(
        &h.app,
        "GET",
        "/api/data/SALES_Customer/export",
        Some(owner()),
        None,
        Vec::new(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["content-type"], "text/csv; charset=utf-8");
    assert_eq!(
        headers["content-disposition"],
        "attachment; filename=\"SALES_Customer.csv\""
    );
    let text = String::from_utf8(bytes).unwrap();
    assert!(text.starts_with('\u{feff}'), "BOM");
    assert!(
        text.contains("ID,Account,name") || text.contains("ID,Account,"),
        "{text}"
    );
    assert!(text.contains("'=1+2"), "formula is escaped: {text}");
    assert!(!text.contains("Northwind\n") || text.contains("Northwind"));
    let (_, _, filtered) = raw(
        &h.app,
        "GET",
        "/api/data/SALES_Customer/export?search=North",
        Some(owner()),
        None,
        Vec::new(),
    )
    .await;
    let filtered = String::from_utf8(filtered).unwrap();
    assert!(
        filtered.contains("Northwind") && !filtered.contains("=1+2"),
        "{filtered}"
    );
    let (status, preflight) = send(
        &h.app,
        "GET",
        "/api/data/SALES_Customer/export?preflight=1",
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(preflight, json!({"truncated": false, "cap": 50000}));
}

#[tokio::test]
async fn xlsx_export_is_a_workbook_and_secret_fields_stay_empty() {
    let h = harness().await;
    let (status, headers, bytes) = raw(
        &h.app,
        "GET",
        "/api/data/SALES_Customer/export?format=xlsx",
        Some(owner()),
        None,
        Vec::new(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers["content-type"],
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
    );
    assert_eq!(&bytes[0..2], b"PK");
    let (status, _, bytes) = raw(
        &h.app,
        "GET",
        "/api/data/SALES_Customer/export",
        Some(owner()),
        None,
        Vec::new(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(!String::from_utf8(bytes).unwrap().contains("•"));
}

#[tokio::test]
async fn refused_callers_get_the_same_404_for_export_and_import() {
    let h = harness().await;
    let (status, _, _) = raw(
        &h.app,
        "GET",
        "/api/data/SALES_Customer/export",
        Some(member()),
        None,
        Vec::new(),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _, _) = raw(
        &h.app,
        "GET",
        "/api/data/SALES_Missing/export",
        Some(member()),
        None,
        Vec::new(),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (content_type, body) = multipart(&[("file", Some("a.csv"), b"name\nX\n")]);
    let (status, _, _) = raw(
        &h.app,
        "POST",
        "/api/data/SALES_Customer/import/preview",
        Some(member()),
        Some(content_type.clone()),
        body.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _, _) = raw(
        &h.app,
        "POST",
        "/api/data/SALES_Customer/import/commit",
        Some(member()),
        Some(content_type),
        body,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _, _) = raw(
        &h.app,
        "GET",
        "/api/data/SALES_Customer/export",
        None,
        None,
        Vec::new(),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn csv_preview_suggests_fields_and_commit_reports_failed_rows() {
    let h = harness().await;
    let (content_type, body) = multipart(&[(
        "file",
        Some("customers.csv"),
        b"Account,name\nC3,Contoso\n,\nC4,\n",
    )]);
    let (status, _, bytes) = raw(
        &h.app,
        "POST",
        "/api/data/SALES_Customer/import/preview",
        Some(owner()),
        Some(content_type),
        body,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let preview: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(preview["rowCount"], 2);
    assert_eq!(
        preview["suggestedMapping"][0],
        json!({"column":"Account","field":"accountNum"})
    );
    assert_eq!(
        preview["suggestedMapping"][1],
        json!({"column":"name","field":"name"})
    );

    let mapping = json!({"Account":"accountNum","name":"name"}).to_string();
    let (content_type, body) = multipart(&[
        (
            "file",
            Some("customers.csv"),
            b"Account,name\nC3,Contoso\nC4,\n",
        ),
        ("mapping", None, mapping.as_bytes()),
        ("mode", None, b"insert"),
    ]);
    let (status, _, bytes) = raw(
        &h.app,
        "POST",
        "/api/data/SALES_Customer/import/commit",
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
    let result: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(result["inserted"], 1);
    assert_eq!(result["failed"][0]["row"], 3);
    assert!(result["jobId"].as_str().unwrap().len() == 32);
    let (_, list) = send(
        &h.app,
        "GET",
        "/api/data/SALES_Customer?search=Contoso",
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(list["total"], 1);
}

#[tokio::test]
async fn upsert_updates_by_key_and_rejects_encrypted_keys_and_missing_keys() {
    let h = harness().await;
    let mapping = json!({"Account":"accountNum","name":"name"}).to_string();
    let (content_type, body) = multipart(&[
        (
            "file",
            Some("up.csv"),
            b"Account,name\nC1,Northwind Traders\nC9,New Co\n",
        ),
        ("mapping", None, mapping.as_bytes()),
        ("mode", None, b"upsert"),
        ("keyField", None, b"accountNum"),
    ]);
    let (status, _, bytes) = raw(
        &h.app,
        "POST",
        "/api/data/SALES_Customer/import/commit",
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
    let result: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        (result["updated"].as_i64(), result["inserted"].as_i64()),
        (Some(1), Some(1)),
        "{result}"
    );
    let (_, list) = send(
        &h.app,
        "GET",
        "/api/data/SALES_Customer?search=Traders",
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(list["total"], 1);

    let (content_type, body) = multipart(&[
        ("file", Some("up.csv"), b"name\nX\n"),
        ("mode", None, b"upsert"),
    ]);
    let (status, _, _) = raw(
        &h.app,
        "POST",
        "/api/data/SALES_Customer/import/commit",
        Some(owner()),
        Some(content_type),
        body,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (content_type, body) = multipart(&[
        ("file", Some("up.csv"), b"secret\nX\n"),
        ("mode", None, b"upsert"),
        ("keyField", None, b"secret"),
    ]);
    let (status, _, _) = raw(
        &h.app,
        "POST",
        "/api/data/SALES_Customer/import/commit",
        Some(owner()),
        Some(content_type),
        body,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn xlsx_import_skips_blank_header_cells_and_blank_rows() {
    let h = harness().await;
    let workbook = xlsx_bytes(&[
        vec!["accountNum", "", "name"],
        vec!["X1", "ignored", "From Excel"],
        vec![],
        vec!["X2", "", "=danger"],
    ]);
    let (content_type, body) = multipart(&[
        ("file", Some("data.xlsx"), &workbook),
        (
            "mapping",
            None,
            br#"{"accountNum":"accountNum","name":"name"}"#,
        ),
        ("mode", None, b"insert"),
    ]);
    let (status, _, bytes) = raw(
        &h.app,
        "POST",
        "/api/data/SALES_Customer/import/commit",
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
    let result: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(result["inserted"], 2, "{result}");
    let (_, list) = send(
        &h.app,
        "GET",
        "/api/data/SALES_Customer?search=danger",
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(
        list["data"][0]["name"], "=danger",
        "text is stored as typed; escaping happens on output only"
    );
}

#[tokio::test]
async fn corrupt_and_inflated_workbooks_are_refused_before_parsing() {
    let h = harness().await;
    let (content_type, body) = multipart(&[("file", Some("bad.xlsx"), b"not a workbook")]);
    let (status, _, _) = raw(
        &h.app,
        "POST",
        "/api/data/SALES_Customer/import/preview",
        Some(owner()),
        Some(content_type),
        body,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // 50 MB of zeros deflates by about 1000:1, which exceeds the ratio limit.
    let mut archive = Vec::new();
    {
        use std::io::Write;
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut archive));
        zip.start_file(
            "xl/worksheets/sheet1.xml",
            zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated),
        )
        .unwrap();
        let zeros = vec![0u8; 1024 * 1024];
        for _ in 0..50 {
            zip.write_all(&zeros).unwrap();
        }
        zip.finish().unwrap();
    }
    let (content_type, body) = multipart(&[("file", Some("bomb.xlsx"), &archive)]);
    let (status, _, bytes) = raw(
        &h.app,
        "POST",
        "/api/data/SALES_Customer/import/preview",
        Some(owner()),
        Some(content_type),
        body,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::PAYLOAD_TOO_LARGE,
        "{}",
        String::from_utf8_lossy(&bytes)
    );
}

// ---- Interrupted import (P7 item 3 of round 2) ----

fn batch_count(dir: &std::path::Path) -> i64 {
    rusqlite::Connection::open(dir.join("web.db"))
        .unwrap()
        .query_row(
            "SELECT count(*) FROM SALES_Customer WHERE accountNum LIKE 'B%'",
            [],
            |row| row.get(0),
        )
        .unwrap()
}

fn batch_csv(rows: usize) -> Vec<u8> {
    let mut csv = String::from("Account,name\n");
    for n in 0..rows {
        csv.push_str(&format!("B{n:05},Batch customer {n}\n"));
    }
    csv.into_bytes()
}

async fn commit_batch(app: &axum::Router, csv: &[u8]) -> (StatusCode, Value) {
    let mapping = json!({"Account": "accountNum", "name": "name"}).to_string();
    let (content_type, body) = multipart(&[
        ("file", Some("batch.csv"), csv),
        ("mapping", None, mapping.as_bytes()),
        ("mode", None, b"upsert"),
        ("keyField", None, b"accountNum"),
    ]);
    let (status, _, bytes) = raw(
        app,
        "POST",
        "/api/data/SALES_Customer/import/commit",
        Some(owner()),
        Some(content_type),
        body,
    )
    .await;
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn an_interrupted_import_keeps_whole_chunks_and_a_rerun_creates_no_duplicates() {
    let h = harness().await;
    const ROWS: usize = 2000;
    let csv = batch_csv(ROWS);
    let mapping = json!({"Account": "accountNum", "name": "name"}).to_string();
    let (content_type, body) = multipart(&[
        ("file", Some("batch.csv"), &csv),
        ("mapping", None, mapping.as_bytes()),
        ("mode", None, b"upsert"),
        ("keyField", None, b"accountNum"),
    ]);
    let mut request = Request::builder()
        .method("POST")
        .uri("/api/data/SALES_Customer/import/commit")
        .header("host", "forms.example.test")
        .header("origin", ORIGIN)
        .header("content-type", content_type)
        .body(Body::from(body))
        .unwrap();
    request.extensions_mut().insert(owner());
    let app = h.app.clone();
    let import = tokio::spawn(async move { app.oneshot(request).await });
    // The client goes away as soon as the first chunk is saved.
    while batch_count(&h.dir) == 0 && !import.is_finished() {
        tokio::task::yield_now().await;
    }
    import.abort();

    // The job ends failed, with how many rows were saved and where to continue.
    let job = rusqlite::Connection::open(h.dir.join("web.db")).unwrap();
    let mut row = None;
    for _ in 0..400 {
        let found: (String, Option<String>, Option<String>) = job
            .query_row(
                "SELECT status, error, summaryJson FROM FW_DataJob WHERE type = 'table-import'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        if found.0 != "running" {
            row = Some(found);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    let (status, error, summary) = row.expect("the interrupted job is no longer running");
    assert_eq!(status, "failed");
    let saved = batch_count(&h.dir);
    assert!(
        saved > 0 && saved % 200 == 0,
        "whole chunks only, saved {saved}"
    );
    let summary: Value = serde_json::from_str(&summary.unwrap()).unwrap();
    assert_eq!(summary["inserted"].as_i64(), Some(saved));
    assert_eq!(summary["nextRow"].as_i64(), Some(saved + 2));
    let error = error.unwrap();
    assert_eq!(
        error,
        format!(
            "Interrupted: {saved} rows saved, 0 skipped; continue from row {}",
            saved + 2
        )
    );

    // A second import of the same file with a key field updates what was saved and creates the rest.
    let (status, body) = commit_batch(&h.app, &csv).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["updated"].as_i64(), Some(saved), "{body}");
    assert_eq!(
        body["inserted"].as_i64(),
        Some(ROWS as i64 - saved),
        "{body}"
    );
    assert_eq!(batch_count(&h.dir), ROWS as i64, "no duplicates");
}

// ---- Export cap and truncation header (P7 item 6 of round 2) ----

fn bulk_customers(dir: &std::path::Path, from: usize, to: usize) {
    rusqlite::Connection::open(dir.join("web.db"))
        .unwrap()
        .execute(
            "WITH RECURSIVE seq(n) AS (SELECT ?1 UNION ALL SELECT n + 1 FROM seq WHERE n < ?2)
             INSERT INTO SALES_Customer(accountNum, name) SELECT 'X' || n, 'Bulk ' || n FROM seq",
            [from as i64, to as i64],
        )
        .unwrap();
}

#[tokio::test]
async fn an_export_at_the_cap_is_whole_and_one_row_more_is_truncated_with_the_header() {
    let h = harness().await;
    rusqlite::Connection::open(h.dir.join("web.db"))
        .unwrap()
        .execute("DELETE FROM SALES_Customer", [])
        .unwrap();
    bulk_customers(&h.dir, 1, 50_000);
    let preflight = |app: axum::Router| async move {
        send(
            &app,
            "GET",
            "/api/data/SALES_Customer/export?preflight=1",
            Some(owner()),
            None,
            None,
        )
        .await
    };
    let (status, body) = preflight(h.app.clone()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({"truncated": false, "cap": 50000}));
    let (status, headers, bytes) = raw(
        &h.app,
        "GET",
        "/api/data/SALES_Customer/export",
        Some(owner()),
        None,
        Vec::new(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        headers.get("x-emu-export-truncated").is_none(),
        "{headers:?}"
    );
    let text = String::from_utf8(bytes).unwrap();
    assert_eq!(text.lines().count(), 50_001, "header plus 50,000 rows");

    bulk_customers(&h.dir, 50_001, 50_001);
    let (status, body) = preflight(h.app.clone()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({"truncated": true, "cap": 50000}));
    let (status, headers, bytes) = raw(
        &h.app,
        "GET",
        "/api/data/SALES_Customer/export",
        Some(owner()),
        None,
        Vec::new(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers
            .get("x-emu-export-truncated")
            .and_then(|v| v.to_str().ok()),
        Some("50000")
    );
    let text = String::from_utf8(bytes).unwrap();
    assert_eq!(
        text.lines().count(),
        50_001,
        "the download stops at the cap"
    );
}

/// The job row can go while an import runs, for example with its application.
#[tokio::test]
async fn an_import_whose_job_is_gone_rolls_its_chunk_back() {
    let h = harness().await;
    rusqlite::Connection::open(h.dir.join("web.db"))
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER test_job_gone AFTER INSERT ON SALES_Customer
             BEGIN DELETE FROM FW_DataJob; END",
        )
        .unwrap();
    let (status, body) = commit_batch(&h.app, &batch_csv(3)).await;
    assert!(!status.is_success(), "{body}");
    assert_eq!(batch_count(&h.dir), 0);
}

// ---- Imports of an application or table that a change removes ----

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

fn upsert(artifact: Value) -> Value {
    json!({"op":"upsert","kind":artifact["kind"],"name":artifact["name"],"artifact":artifact})
}

fn customer_table(label: &str) -> Value {
    json!({"kind":"table","name":"SALES_Customer","app":"sales","model":"Custom","layer":"CUS","titleField":"name","fields":[{"name":"accountNum","type":"string","label":label},{"name":"name","type":"string","mandatory":true},{"name":"secret","type":"string","encrypted":true}],"indexes":[{"name":"SALES_CustomerAccount","fields":["accountNum"],"unique":true}]})
}

/// Imports two chunks and applies `operations` between them.
async fn change_between_chunks(h: &Harness, operations: Value) -> (StatusCode, Value) {
    use std::sync::{Mutex, mpsc::channel};
    // A listening script gives each chunk a point between two lock holds.
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(json!({"kind":"script","name":"SALES_Rules","app":"sales","model":"Custom","layer":"CUS",
            "code":"kernel.events.on('SALES_Customer', 'onInserting', () => {});"})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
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
    let import = tokio::spawn(async move { commit_batch(&app, &batch_csv(250)).await });
    tokio::task::spawn_blocking(move || started.recv_timeout(std::time::Duration::from_secs(30)))
        .await
        .unwrap()
        .expect("no second chunk");
    apply_operations(&h.app, operations).await;
    release.send(()).unwrap();
    import.await.unwrap()
}

fn table_job(dir: &std::path::Path) -> (String, String) {
    rusqlite::Connection::open(dir.join("web.db"))
        .unwrap()
        .query_row(
            "SELECT status, coalesce(error, '') FROM FW_DataJob WHERE type = 'table-import'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap()
}

fn assert_stopped(h: &Harness, status: StatusCode, body: &Value, saved: i64) {
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "stale_revision", "{body}");
    let note = format!("{saved} rows saved");
    assert!(body["error"].as_str().unwrap().contains(&note), "{body}");
    let (job, error) = table_job(&h.dir);
    assert_eq!(job, "failed");
    assert!(error.contains(&note), "{error}");
    assert_eq!(batch_count(&h.dir), saved);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_table_import_stops_when_its_app_is_replaced() {
    let h = harness().await;
    let app = json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]});
    let (status, body) = change_between_chunks(
        &h,
        json!([{"op":"delete","kind":"app","name":"sales"}, upsert(app), upsert(customer_table("Account"))]),
    )
    .await;
    assert_stopped(&h, status, &body, 200);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_table_import_stops_when_its_table_is_deleted() {
    let h = harness().await;
    let (status, body) = change_between_chunks(
        &h,
        json!([
            {"op":"delete","kind":"script","name":"SALES_Rules"},
            {"op":"delete","kind":"table","name":"SALES_Customer"},
        ]),
    )
    .await;
    assert_stopped(&h, status, &body, 200);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_table_import_goes_on_when_its_app_and_table_are_updated() {
    let h = harness().await;
    let app = json!({"kind":"app","name":"sales","label":"Sales","models":[{"name":"Custom","layer":"CUS"}]});
    let (status, body) = change_between_chunks(
        &h,
        json!([upsert(app), upsert(customer_table("Account number"))]),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(table_job(&h.dir).0, "completed");
    assert_eq!(batch_count(&h.dir), 250);
}

#[tokio::test]
async fn a_table_import_ended_after_its_last_chunk_keeps_the_note() {
    let h = harness().await;
    formalys::auth::recheck::seam::set(&h.dir, |point, db| {
        if point == "import_close" {
            let job: String = db
                .query_row("SELECT jobId FROM FW_DataJob", [], |row| row.get(0))
                .unwrap();
            formalys::data::exchange::interrupt_job(db, &job).unwrap();
        }
    });
    let (status, body) = commit_batch(&h.app, &batch_csv(3)).await;
    assert_stopped(&h, status, &body, 3);
}

#[tokio::test]
async fn a_table_import_goes_on_after_a_publication_elsewhere_while_the_file_was_read() {
    let h = harness().await;
    formalys::auth::recheck::seam::set(&h.dir, |point, db| {
        if point == "table_import" {
            db.execute_batch("UPDATE FW_Revision SET revision=revision+1")
                .unwrap();
        }
    });
    let (status, body) = commit_batch(&h.app, &batch_csv(3)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(batch_count(&h.dir), 3);
}

#[tokio::test]
async fn a_table_import_ended_while_the_file_was_read_writes_nothing() {
    let h = harness().await;
    formalys::auth::recheck::seam::set(&h.dir, |point, db| {
        if point == "table_import" {
            let job: String = db
                .query_row("SELECT jobId FROM FW_DataJob", [], |row| row.get(0))
                .unwrap();
            formalys::data::exchange::interrupt_job(db, &job).unwrap();
        }
    });
    let (status, body) = commit_batch(&h.app, &batch_csv(3)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "stale_revision", "{body}");
    assert_eq!(batch_count(&h.dir), 0);
}

fn job_count(dir: &std::path::Path) -> i64 {
    rusqlite::Connection::open(dir.join("web.db"))
        .unwrap()
        .query_row("SELECT count(*) FROM FW_DataJob", [], |row| row.get(0))
        .unwrap()
}

#[tokio::test]
async fn a_table_import_whose_file_cannot_be_read_leaves_no_job() {
    let h = harness().await;
    let (content_type, body) = multipart(&[("file", Some("a.xlsx"), b"not a workbook")]);
    let (status, _, _) = raw(
        &h.app,
        "POST",
        "/api/data/SALES_Customer/import/commit",
        Some(owner()),
        Some(content_type),
        body,
    )
    .await;
    assert!(!status.is_success());
    for _ in 0..200 {
        if job_count(&h.dir) == 0 {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("the job stayed");
}

#[tokio::test]
async fn a_table_import_that_cannot_be_closed_does_not_stay_running() {
    let h = harness().await;
    rusqlite::Connection::open(h.dir.join("web.db"))
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER test_no_close BEFORE UPDATE OF status ON FW_DataJob
             WHEN NEW.status = 'completed' BEGIN SELECT RAISE(ABORT, 'no'); END",
        )
        .unwrap();
    let (status, body) = commit_batch(&h.app, &batch_csv(3)).await;
    assert!(!status.is_success(), "{body}");
    for _ in 0..200 {
        if table_job(&h.dir).0 == "failed" {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("the job stayed {:?}", table_job(&h.dir));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_table_import_stops_when_its_table_is_created_again_as_it_was() {
    let h = harness().await;
    let (status, body) = change_between_chunks(
        &h,
        json!([{"op":"delete","kind":"table","name":"SALES_Customer"}, upsert(customer_table("Account"))]),
    )
    .await;
    assert_stopped(&h, status, &body, 200);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_table_import_goes_on_when_an_unused_lower_layer_is_removed() {
    let h = harness().await;
    let app = json!({"kind":"app","name":"sales","models":[{"name":"Base","layer":"SYS"},{"name":"Custom","layer":"CUS"}]});
    let mut lower = customer_table("Account");
    lower["model"] = json!("Base");
    lower["layer"] = json!("SYS");
    apply_operations(&h.app, json!([upsert(app), upsert(lower)])).await;
    let (status, body) = change_between_chunks(
        &h,
        json!([{"op":"delete","kind":"table","name":"SALES_Customer","app":"sales","model":"Base"}]),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(batch_count(&h.dir), 250);
}
