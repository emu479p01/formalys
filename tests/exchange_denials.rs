//! P7 item 7: one denial test per route of the exchange area. Every one of the 30 routes
//! is listed below with a request a signed-in person without grants (or without the Master
//! Admin role) sends. Data routes answer 404, the same as a missing record; Master Admin
//! routes answer 403. The list is checked against the declared routes.
use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode};
use formalys::access::{Environment, RouteStatus, declared_routes};
use formalys::auth::Caller;
use formalys::http::{app, state::*};
use formalys::schema;
use serde_json::{Value, json};
use tower::ServiceExt;

const ORIGIN: &str = "https://forms.example.test";
const BOUNDARY: &str = "XBOUNDARYdenials";

fn owner() -> Caller {
    Caller {
        account_id: 1,
        email: "owner@example.test".into(),
        is_owner: true,
        signed_in_at: 1,
    }
}

/// Signed in, enabled, owns nothing and has no grants.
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
    /// The attachment that the owner created on SALES_Customer record 1.
    attachment: String,
}

impl Drop for Harness {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

async fn harness() -> Harness {
    let dir = std::env::temp_dir().join(format!(
        "formalys-denials-{:032x}",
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
    let state = AppState::new(
        InstanceInfo {
            name: "test".into(),
            environment: Environment::Dev,
            origin: ORIGIN.into(),
            state_dir: dir.clone(),
        },
        db,
    );
    let app = app::build(state);
    let h = Harness {
        dir,
        app,
        attachment: String::new(),
    };
    for artifact in [
        json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
        json!({"kind":"table","name":"SALES_Customer","app":"sales","model":"Custom","layer":"CUS","titleField":"name","fields":[{"name":"name","type":"string","mandatory":true}]}),
        json!({"kind":"table","name":"SALES_Order","app":"sales","model":"Custom","layer":"CUS","titleField":"code","fields":[{"name":"code","type":"string","mandatory":true},{"name":"orderDate","type":"date"}]}),
        json!({"kind":"table","name":"SALES_OrderLine","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"order","type":"reference","reference":{"table":"SALES_Order","onDelete":"cascade"}},{"name":"item","type":"string"}]}),
        json!({"kind":"dataEntity","name":"SALES_OrderEntity","app":"sales","model":"Custom","layer":"CUS","rootTable":"SALES_Order","businessKey":["code"],"fields":["code","orderDate"],"lines":[{"name":"lines","table":"SALES_OrderLine","parentReference":"order","fields":["item"],"lineKeys":["item"]}],"archiveEligible":true,"businessDateField":"orderDate"}),
    ] {
        let (status, body) = send(
            &h.app,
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
        &h.app,
        "POST",
        "/api/data/SALES_Customer",
        Some(owner()),
        Some(json!({"name": "Acme"})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, _, body) = raw(
        &h.app,
        "POST",
        "/api/attachments/SALES_Customer/1/note",
        Some(owner()),
        Some("application/json".into()),
        json!({"text": "seed"}).to_string().into_bytes(),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "{}",
        String::from_utf8_lossy(&body)
    );
    let attachment = serde_json::from_slice::<Value>(&body).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let mut h = h;
    h.attachment = attachment;
    h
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

fn multipart(name: &str, filename: &str, data: &[u8]) -> (String, Vec<u8>) {
    let mut body = format!(
        "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{name}\"; filename=\"{filename}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
    )
    .into_bytes();
    body.extend_from_slice(data);
    body.extend_from_slice(format!("\r\n--{BOUNDARY}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={BOUNDARY}"), body)
}

/// Data-scope refusal: the same 404 that a missing record gets.
const DATA: StatusCode = StatusCode::NOT_FOUND;
/// Master Admin refusal, for a signed-in person who is not the owner.
const OWNER_ONLY: StatusCode = StatusCode::FORBIDDEN;

/// One row per route: its method and path, the request sent, and the refusal expected.
/// The 30 routes of the exchange area, in the order of the router.
type Case = (
    &'static str,
    String,
    Option<(String, Vec<u8>)>,
    StatusCode,
    &'static str,
);

fn cases(attachment: &str) -> Vec<Case> {
    let file = multipart("file", "note.txt", b"denied bytes");
    let csv = multipart("file", "rows.csv", b"code\nA1\n");
    let zip = multipart("file", "package.zip", b"not a zip");
    let json_body = |value: Value| {
        Some((
            "application/json".to_string(),
            value.to_string().into_bytes(),
        ))
    };
    vec![
        ("GET", "/api/attachments/SALES_Customer/1".into(), None, DATA, "denial_attachments_list"),
        ("POST", "/api/attachments/SALES_Customer/1/file".into(), Some(file), DATA, "denial_attachments_upload"),
        ("POST", "/api/attachments/SALES_Customer/1/note".into(), json_body(json!({"text": "x"})), DATA, "denial_attachments_note"),
        ("POST", "/api/attachments/SALES_Customer/1/url".into(), json_body(json!({"url": "https://example.test/x"})), DATA, "denial_attachments_url"),
        ("GET", format!("/api/attachments/{attachment}/download"), None, DATA, "denial_attachments_download"),
        ("GET", format!("/api/attachments/{attachment}/preview"), None, DATA, "denial_attachments_preview"),
        ("DELETE", format!("/api/attachments/{attachment}"), None, DATA, "denial_attachments_delete"),
        ("GET", "/api/data/SALES_Customer/export".into(), None, DATA, "denial_table_export"),
        ("GET", "/api/data-entities/SALES_OrderEntity/export".into(), None, DATA, "denial_entity_export"),
        ("POST", "/api/data-entities/SALES_OrderEntity/import/preview".into(), Some(zip.clone()), DATA, "denial_entity_preview"),
        ("POST", "/api/data-entities/SALES_OrderEntity/import/commit".into(), json_body(json!({"previewId": "0123456789abcdef0123456789abcdef"})), DATA, "denial_entity_commit"),
        ("GET", "/api/data-entities/jobs/0123456789abcdef0123456789abcdef/errors".into(), None, DATA, "denial_entity_errors"),
        ("GET", "/api/system/app-data".into(), None, OWNER_ONLY, "denial_app_data_list"),
        ("GET", "/api/system/app-data/sales/export".into(), None, OWNER_ONLY, "denial_app_data_export"),
        ("POST", "/api/system/app-data/sales/import/preview".into(), Some(zip.clone()), OWNER_ONLY, "denial_app_data_preview"),
        ("POST", "/api/system/app-data/sales/import/replace".into(), json_body(json!({"previewId": "0123456789abcdef0123456789abcdef", "confirmation": "sales"})), OWNER_ONLY, "denial_app_data_replace"),
        ("DELETE", "/api/system/app-data/sales".into(), None, OWNER_ONLY, "denial_app_data_delete"),
        ("GET", "/api/system/archive/policies".into(), None, OWNER_ONLY, "denial_archive_policies"),
        ("GET", "/api/system/data-jobs".into(), None, OWNER_ONLY, "denial_data_jobs"),
        ("PUT", "/api/system/archive/policies/SALES_OrderEntity".into(), json_body(json!({"ageDays": 0})), OWNER_ONLY, "denial_policy_put"),
        ("DELETE", "/api/system/archive/policies/SALES_OrderEntity".into(), None, OWNER_ONLY, "denial_policy_delete"),
        ("GET", "/api/system/archive/SALES_OrderEntity/preview".into(), None, OWNER_ONLY, "denial_archive_preview"),
        ("POST", "/api/system/archive/SALES_OrderEntity/run".into(), None, OWNER_ONLY, "denial_archive_run"),
        ("GET", "/api/system/archive/documents".into(), None, OWNER_ONLY, "denial_archive_documents"),
        ("GET", "/api/system/archive/documents/0123456789abcdef0123456789abcdef".into(), None, OWNER_ONLY, "denial_archive_document"),
        ("GET", "/api/system/archive/documents/0123456789abcdef0123456789abcdef/files/0123456789abcdef0123456789abcdef".into(), None, OWNER_ONLY, "denial_archive_document_file"),
        ("POST", "/api/system/archive/documents/0123456789abcdef0123456789abcdef/restore".into(), None, OWNER_ONLY, "denial_archive_restore"),
        ("GET", "/api/system/storage".into(), None, OWNER_ONLY, "denial_storage"),
        ("POST", "/api/data/SALES_Customer/import/preview".into(), Some(csv.clone()), DATA, "denial_table_preview"),
        ("POST", "/api/data/SALES_Customer/import/commit".into(), Some(csv), DATA, "denial_table_commit"),
    ]
}

#[tokio::test]
async fn every_exchange_route_refuses_a_signed_in_person_without_grants() {
    let h = harness().await;
    let cases = cases(&h.attachment);
    assert_eq!(cases.len(), 30, "the exchange area has 30 routes");

    // The list is the declared route set: each row is declared, built, and has one test name.
    let declared = declared_routes();
    let attachment = h.attachment.clone();
    let mut names = std::collections::BTreeSet::new();
    for (method, path, _, _, name) in &cases {
        let template = path
            .replace(&attachment, "{attachmentId}")
            .replace("/api/attachments/SALES_Customer/1", "/api/attachments/{table}/{id}")
            .replace("/api/data-entities/SALES_OrderEntity", "/api/data-entities/{name}")
            .replace("/api/system/archive/policies/SALES_OrderEntity", "/api/system/archive/policies/{entity}")
            .replace("/api/system/archive/SALES_OrderEntity", "/api/system/archive/{entity}")
            .replace("/api/system/app-data/sales", "/api/system/app-data/{app}")
            .replace("/api/data/SALES_Customer", "/api/data/{table}")
            .replace("/api/data-entities/jobs/0123456789abcdef0123456789abcdef", "/api/data-entities/jobs/{jobId}")
            .replace("/api/system/archive/documents/0123456789abcdef0123456789abcdef/files/0123456789abcdef0123456789abcdef", "/api/system/archive/documents/{archiveId}/files/{attachmentId}")
            .replace("/api/system/archive/documents/0123456789abcdef0123456789abcdef/restore", "/api/system/archive/documents/{archiveId}/restore")
            .replace("/api/system/archive/documents/0123456789abcdef0123456789abcdef", "/api/system/archive/documents/{archiveId}");
        assert!(
            declared.iter().any(|route| route.method == *method
                && route.path == template
                && route.status == RouteStatus::Built),
            "{method} {template} is declared and built"
        );
        assert!(names.insert(*name), "one denial test per route: {name}");
    }

    for (method, path, body, expected, name) in cases {
        let (content_type, bytes) = match body {
            Some((content_type, bytes)) => (Some(content_type), bytes),
            None => (None, Vec::new()),
        };
        let (status, _, out) =
            raw(&h.app, method, &path, Some(member()), content_type, bytes).await;
        assert_eq!(
            status,
            expected,
            "{name}: {method} {path}: {}",
            String::from_utf8_lossy(&out)
        );
        assert!(
            !String::from_utf8_lossy(&out).contains("denied bytes"),
            "{name}: no content leaks"
        );
    }
}
