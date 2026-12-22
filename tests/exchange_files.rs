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
        files::collect_retired(&db, &root, 9, 10).unwrap(),
        0,
        "too recent to collect"
    );
    assert!(files::blob_path(&root, &sha).exists());
    assert_eq!(files::collect_retired(&db, &root, 10, 10).unwrap(), 1);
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
