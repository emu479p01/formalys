//! P7 part 1: attachments as content-addressed files, notes and links.
use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode};
use formalys::access::Environment;
use formalys::auth::Caller;
use formalys::data::files;
use formalys::http::{app, state::*};
use formalys::schema;
use serde_json::{Value, json};
use tower::ServiceExt;

const ORIGIN: &str = "https://forms.example.test";
const BOUNDARY: &str = "XBOUNDARY7f3a";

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
        std::env::temp_dir().join(format!("formalys-files-{:032x}", getrandom::u64().unwrap()));
    std::fs::create_dir(&dir).unwrap();
    let db = schema::initialize(
        &dir.join("web.db"),
        schema::Instance {
            name: "test",
            environment: "DEV",
            origin: ORIGIN,
        },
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
    let harness = Harness { dir, app };
    seed(&harness.app).await;
    harness
}

async fn seed(app: &axum::Router) {
    for artifact in [
        json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
        json!({"kind":"table","name":"SALES_Customer","app":"sales","model":"Custom","layer":"CUS","titleField":"name","fields":[{"name":"accountNum","type":"string"},{"name":"name","type":"string","mandatory":true}]}),
    ] {
        let (status, body) = send(
            app,
            "POST",
            "/api/designer/artifacts",
            Some(owner()),
            Some(artifact),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let (status, record) = send(
        app,
        "POST",
        "/api/data/SALES_Customer",
        Some(owner()),
        Some(json!({"accountNum":"C1","name":"Northwind"})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{record}");
}

/// Sends a request and returns the status, headers and raw body.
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
    _unused: Option<()>,
) -> (StatusCode, Value) {
    let (content_type, bytes) = match body {
        Some(value) => (
            Some("application/json".to_string()),
            value.to_string().into_bytes(),
        ),
        None => (None, Vec::new()),
    };
    let (status, _, bytes) = raw(app, method, path, caller, content_type, bytes).await;
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, value)
}

fn multipart(filename: &str, mime: &str, data: &[u8]) -> (String, Vec<u8>) {
    let mut body = format!(
        "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\nContent-Type: {mime}\r\n\r\n"
    )
    .into_bytes();
    body.extend_from_slice(data);
    body.extend_from_slice(format!("\r\n--{BOUNDARY}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={BOUNDARY}"), body)
}

async fn upload(
    app: &axum::Router,
    caller: Option<Caller>,
    record: i64,
    filename: &str,
    mime: &str,
    data: &[u8],
) -> (StatusCode, Value) {
    let (content_type, body) = multipart(filename, mime, data);
    let (status, _, bytes) = raw(
        app,
        "POST",
        &format!("/api/attachments/SALES_Customer/{record}/file"),
        caller,
        Some(content_type),
        body,
    )
    .await;
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn png() -> Vec<u8> {
    let mut data = b"\x89PNG\r\n\x1a\n".to_vec();
    data.extend_from_slice(b"synthetic image bytes");
    data
}

#[tokio::test]
async fn files_notes_and_links_round_trip_with_the_parent_grant() {
    let h = harness().await;
    let (status, created) = upload(
        &h.app,
        Some(owner()),
        1,
        "../../quote.txt",
        "text/plain",
        b"hello file",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["name"], "quote.txt");
    assert_eq!(created["bytes"], 10);
    let file_id = created["id"].as_str().unwrap().to_string();

    let (status, note) = send(
        &h.app,
        "POST",
        "/api/attachments/SALES_Customer/1/note",
        Some(owner()),
        Some(json!({"text": "  call back  "})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{note}");
    assert_eq!(note["name"], "Note");
    assert_eq!(note["text"], "call back");

    let (status, link) = send(
        &h.app,
        "POST",
        "/api/attachments/SALES_Customer/1/url",
        Some(owner()),
        Some(json!({"url": "https://example.test/a"})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{link}");

    let (status, list) = send(
        &h.app,
        "GET",
        "/api/attachments/SALES_Customer/1",
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["items"].as_array().unwrap().len(), 3);
    assert!(
        list["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["kind"] == "file" && item["sha256"].as_str().unwrap().len() == 64)
    );
    // Each entry carries the author's current display name, if there is such an account.
    let author = list["items"][0]["createdBy"].as_str().unwrap().to_string();
    let db = rusqlite::Connection::open(h.dir.join("web.db")).unwrap();
    db.execute(
        "UPDATE FW_Account SET display_name='Alex Morgan' WHERE email=?1",
        [&author],
    )
    .unwrap();
    db.execute(
        "UPDATE FW_Attachment SET createdBy='gone@example.test' WHERE kind='url'",
        [],
    )
    .unwrap();
    let (_, named) = send(
        &h.app,
        "GET",
        "/api/attachments/SALES_Customer/1",
        Some(owner()),
        None,
        None,
    )
    .await;
    for item in named["items"].as_array().unwrap() {
        let expected = if item["kind"] == "url" {
            Value::Null
        } else {
            json!("Alex Morgan")
        };
        assert_eq!(item["createdByName"], expected, "{item}");
    }

    let (status, headers, bytes) = raw(
        &h.app,
        "GET",
        &format!("/api/attachments/{file_id}/download"),
        Some(owner()),
        None,
        Vec::new(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bytes, b"hello file");
    assert_eq!(headers["content-type"], "text/plain");
    assert!(
        headers["content-disposition"]
            .to_str()
            .unwrap()
            .starts_with("attachment; filename*=UTF-8''quote.txt")
    );
    assert_eq!(headers["x-content-type-options"], "nosniff");

    let (status, _) = send(
        &h.app,
        "DELETE",
        &format!("/api/attachments/{file_id}"),
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, _) = raw(
        &h.app,
        "GET",
        &format!("/api/attachments/{file_id}/download"),
        Some(owner()),
        None,
        Vec::new(),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn images_preview_inline_only_when_the_signature_matches() {
    let h = harness().await;
    let (status, image) = upload(&h.app, Some(owner()), 1, "pic.png", "image/png", &png()).await;
    assert_eq!(status, StatusCode::CREATED, "{image}");
    let id = image["id"].as_str().unwrap().to_string();
    let (status, headers, bytes) = raw(
        &h.app,
        "GET",
        &format!("/api/attachments/{id}/preview"),
        Some(owner()),
        None,
        Vec::new(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bytes, png());
    assert_eq!(headers["content-type"], "image/png");
    assert_eq!(headers["content-disposition"], "inline");
    assert_eq!(headers["x-content-type-options"], "nosniff");

    let (status, _) = upload(
        &h.app,
        Some(owner()),
        1,
        "mask.png",
        "image/png",
        b"<svg onload=alert(1)>",
    )
    .await;
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    let (status, _) = upload(
        &h.app,
        Some(owner()),
        1,
        "drawing.svg",
        "image/svg+xml",
        b"<svg/>",
    )
    .await;
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);

    let (status, text) = upload(
        &h.app,
        Some(owner()),
        1,
        "readme.txt",
        "text/plain",
        b"plain",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let text_id = text["id"].as_str().unwrap().to_string();
    let (status, _, _) = raw(
        &h.app,
        "GET",
        &format!("/api/attachments/{text_id}/preview"),
        Some(owner()),
        None,
        Vec::new(),
    )
    .await;
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
}

#[tokio::test]
async fn oversized_and_unsafe_links_are_refused() {
    let h = harness().await;
    let big = vec![b'a'; (files::MAX_FILE_BYTES as usize) + 1];
    let (status, body) = upload(&h.app, Some(owner()), 1, "big.txt", "text/plain", &big).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{body}");
    assert_eq!(
        body["error"],
        "Attachment exceeds the configured size limit"
    );
    let (status, _) = send(
        &h.app,
        "POST",
        "/api/attachments/SALES_Customer/1/url",
        Some(owner()),
        Some(json!({"url":"javascript:alert(1)"})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = send(
        &h.app,
        "POST",
        "/api/attachments/SALES_Customer/1/note",
        Some(owner()),
        Some(json!({"text":"   "})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn refused_and_missing_parents_look_the_same_and_need_a_session() {
    let h = harness().await;
    let (status, created) =
        upload(&h.app, Some(owner()), 1, "a.txt", "text/plain", b"secret").await;
    assert_eq!(status, StatusCode::CREATED);
    let id = created["id"].as_str().unwrap().to_string();
    // The member has no grant on the app: every route is refused, as if missing.
    let refused = [
        raw(
            &h.app,
            "GET",
            "/api/attachments/SALES_Customer/1",
            Some(member()),
            None,
            Vec::new(),
        )
        .await
        .0,
        raw(
            &h.app,
            "GET",
            "/api/attachments/SALES_Customer/999",
            Some(member()),
            None,
            Vec::new(),
        )
        .await
        .0,
        raw(
            &h.app,
            "GET",
            &format!("/api/attachments/{id}/download"),
            Some(member()),
            None,
            Vec::new(),
        )
        .await
        .0,
        raw(
            &h.app,
            "GET",
            &format!("/api/attachments/{id}/preview"),
            Some(member()),
            None,
            Vec::new(),
        )
        .await
        .0,
        raw(
            &h.app,
            "DELETE",
            &format!("/api/attachments/{id}"),
            Some(member()),
            None,
            Vec::new(),
        )
        .await
        .0,
        upload(&h.app, Some(member()), 1, "b.txt", "text/plain", b"x")
            .await
            .0,
    ];
    assert!(
        refused
            .iter()
            .all(|status| *status == StatusCode::NOT_FOUND),
        "{refused:?}"
    );
    let (status, _, _) = raw(
        &h.app,
        "GET",
        "/api/attachments/SALES_Customer/1",
        None,
        None,
        Vec::new(),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _, _) = raw(
        &h.app,
        "GET",
        &format!("/api/attachments/{id}/download"),
        None,
        None,
        Vec::new(),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _, _) = raw(
        &h.app,
        "GET",
        "/api/attachments/SALES_Customer/0",
        Some(owner()),
        None,
        Vec::new(),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[test]
fn blobs_are_content_addressed_and_retired_files_are_collected_after_retention() {
    let dir = std::env::temp_dir().join(format!("formalys-gc-{:032x}", getrandom::u64().unwrap()));
    std::fs::create_dir(&dir).unwrap();
    let root = files::root(&dir);
    let db = schema::initialize(
        &dir.join("web.db"),
        schema::Instance {
            name: "test",
            environment: "DEV",
            origin: ORIGIN,
        },
        |_| Ok(()),
    )
    .unwrap();
    std::fs::create_dir_all(files::tmp_dir(&root)).unwrap();
    let content = b"retained content";
    let sha = files::hex(&sha2_digest(content));
    let tmp = files::tmp_dir(&root).join("one.upload");
    std::fs::write(&tmp, content).unwrap();
    files::adopt_file(&db, &root, &tmp, &sha, content.len() as i64).unwrap();
    assert!(files::blob_path(&root, &sha).exists());
    // Adopting identical content again keeps one file.
    let again = files::tmp_dir(&root).join("two.upload");
    std::fs::write(&again, content).unwrap();
    files::adopt_file(&db, &root, &again, &sha, content.len() as i64).unwrap();
    assert!(!again.exists());
    db.execute(
        "INSERT INTO FW_BlobRetired(sha256, retiredAt) VALUES(?1, 10)",
        [&sha],
    )
    .unwrap();
    assert_eq!(
        files::collect_retired(&db, &root, 9, 10, &Default::default())
            .unwrap()
            .removed,
        0,
        "too recent to collect"
    );
    assert!(files::blob_path(&root, &sha).exists());
    assert_eq!(
        files::collect_retired(&db, &root, 10, 10, &Default::default())
            .unwrap()
            .removed,
        1
    );
    assert!(!files::blob_path(&root, &sha).exists());
    let rows: i64 = db
        .query_row("SELECT count(*) FROM FW_Blob", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rows, 0);
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

fn sha2_digest(data: &[u8]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    Sha256::digest(data).into()
}

// ---- Record delete takes its attachments (P7 item 2 of round 2) ----

async fn order_tables(app: &axum::Router) {
    for artifact in [
        json!({"kind":"table","name":"SALES_Order","app":"sales","model":"Custom","layer":"CUS","titleField":"code","fields":[{"name":"code","type":"string","mandatory":true}]}),
        json!({"kind":"table","name":"SALES_OrderLine","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"order","type":"reference","reference":{"table":"SALES_Order","onDelete":"cascade"}},{"name":"item","type":"string"}]}),
        // Sorts after SALES_OrderLine, so a delete reaches it only after the cascade ran.
        json!({"kind":"table","name":"SALES_OrderNote","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"order","type":"reference","reference":{"table":"SALES_Order","onDelete":"restrict"}},{"name":"text","type":"string"}]}),
    ] {
        let (status, body) = send(
            app,
            "POST",
            "/api/designer/artifacts",
            Some(owner()),
            Some(artifact),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
}

async fn create_row(app: &axum::Router, table: &str, body: Value) -> i64 {
    let (status, row) = send(
        app,
        "POST",
        &format!("/api/data/{table}"),
        Some(owner()),
        Some(body),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{row}");
    row["id"].as_i64().unwrap()
}

async fn attach(app: &axum::Router, table: &str, id: i64, name: &str, data: &[u8]) {
    let (content_type, body) = multipart(name, "text/plain", data);
    let (status, _, bytes) = raw(
        app,
        "POST",
        &format!("/api/attachments/{table}/{id}/file"),
        Some(owner()),
        Some(content_type),
        body,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "{}",
        String::from_utf8_lossy(&bytes)
    );
}

fn count(dir: &std::path::Path, sql: &str) -> i64 {
    rusqlite::Connection::open(dir.join("web.db"))
        .unwrap()
        .query_row(sql, [], |row| row.get(0))
        .unwrap()
}

#[tokio::test]
async fn deleting_a_record_takes_its_attachments_and_retires_their_files() {
    let h = harness().await;
    order_tables(&h.app).await;
    let order = create_row(&h.app, "SALES_Order", json!({"code": "O-1"})).await;
    let line = create_row(
        &h.app,
        "SALES_OrderLine",
        json!({"order": order, "item": "pen"}),
    )
    .await;
    attach(&h.app, "SALES_Order", order, "head.txt", b"header file").await;
    attach(&h.app, "SALES_OrderLine", line, "line.txt", b"line file").await;
    assert_eq!(count(&h.dir, "SELECT count(*) FROM FW_Attachment"), 2);

    // The header delete cascades to the line; both attachments go in the same transaction.
    let (status, body) = send(
        &h.app,
        "DELETE",
        &format!("/api/data/SALES_Order/{order}"),
        Some(owner()),
        None,
        None,
    )
    .await;
    assert!(status.is_success(), "{status} {body}");
    assert_eq!(count(&h.dir, "SELECT count(*) FROM FW_Attachment"), 0);
    assert_eq!(count(&h.dir, "SELECT count(*) FROM FW_BlobRetired"), 2);
    // The bytes stay on disk until the retention period has passed.
    let shas: Vec<String> = {
        let db = rusqlite::Connection::open(h.dir.join("web.db")).unwrap();
        let mut stmt = db.prepare("SELECT sha256 FROM FW_Blob").unwrap();
        stmt.query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    assert_eq!(shas.len(), 2);
    for sha in shas {
        assert!(h.dir.join("files").join(&sha[0..2]).join(&sha).exists());
    }
}

#[tokio::test]
async fn a_refused_delete_keeps_the_attachments_it_had_already_reached() {
    let h = harness().await;
    order_tables(&h.app).await;
    let order = create_row(&h.app, "SALES_Order", json!({"code": "O-2"})).await;
    let line = create_row(
        &h.app,
        "SALES_OrderLine",
        json!({"order": order, "item": "pad"}),
    )
    .await;
    create_row(
        &h.app,
        "SALES_OrderNote",
        json!({"order": order, "text": "blocks the delete"}),
    )
    .await;
    attach(
        &h.app,
        "SALES_OrderLine",
        line,
        "kept.txt",
        b"kept line file",
    )
    .await;
    attach(
        &h.app,
        "SALES_Order",
        order,
        "kept-head.txt",
        b"kept header file",
    )
    .await;

    // The cascade removes the line's attachment first; the restricted note then refuses the
    // delete, and the rollback must put the attachment back.
    let (status, body) = send(
        &h.app,
        "DELETE",
        &format!("/api/data/SALES_Order/{order}"),
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(count(&h.dir, "SELECT count(*) FROM FW_Attachment"), 2);
    assert_eq!(count(&h.dir, "SELECT count(*) FROM FW_BlobRetired"), 0);
    let (status, list) = send(
        &h.app,
        "GET",
        &format!("/api/attachments/SALES_OrderLine/{line}"),
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["items"].as_array().map(Vec::len), Some(1), "{list}");
}
