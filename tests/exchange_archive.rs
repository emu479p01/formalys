//! P7 part 5: archive policies, runs, catalogue, restore, data jobs and storage (Master Admin only).
use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode};
use formalys::access::Environment;
use formalys::auth::Caller;
use formalys::http::{app, state::*};
use formalys::schema;
use serde_json::{Value, json};
use tower::ServiceExt;

const ORIGIN: &str = "https://forms.example.test";

fn owner() -> Caller {
    Caller {
        account_id: 1,
        email: "owner@example.test".into(),
        is_owner: true,
        signed_in_at: 1,
    }
}

struct Harness {
    dir: std::path::PathBuf,
    app: axum::Router,
    state: AppState,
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

async fn harness() -> Harness {
    let dir = std::env::temp_dir().join(format!(
        "formalys-archive-{:032x}",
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
    let app = app::build(state.clone());
    for artifact in [
        json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
        json!({"kind":"table","name":"SALES_Order","app":"sales","model":"Custom","layer":"CUS","titleField":"code","fields":[{"name":"code","type":"string","mandatory":true},{"name":"qty","type":"int"},{"name":"orderDate","type":"date"}]}),
        json!({"kind":"table","name":"SALES_OrderLine","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"order","type":"reference","reference":{"table":"SALES_Order","onDelete":"cascade"}},{"name":"item","type":"string"},{"name":"qty","type":"int"}]}),
        json!({"kind":"dataEntity","name":"SALES_OrderEntity","app":"sales","model":"Custom","layer":"CUS","rootTable":"SALES_Order","businessKey":["code"],"fields":["code","qty","orderDate"],"lines":[{"name":"lines","table":"SALES_OrderLine","parentReference":"order","fields":["item","qty"],"lineKeys":["item"]}],"archiveEligible":true,"businessDateField":"orderDate"}),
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
    Harness { dir, app, state }
}

async fn make_order(h: &Harness, code: &str, date: &str) -> Value {
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Order",
        Some(owner()),
        Some(json!({"code": code, "qty": 1, "orderDate": date})),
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
        Some(json!({"order": id, "item": "pen", "qty": 2})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    id
}

async fn live_orders(h: &Harness) -> i64 {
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
    body["total"].as_i64().unwrap()
}

#[tokio::test]
async fn policy_values_are_validated_and_normalised() {
    let h = harness().await;
    let put = |body: Value| {
        let app = h.app.clone();
        async move {
            send(
                &app,
                "PUT",
                "/api/system/archive/policies/SALES_OrderEntity",
                Some(owner()),
                Some(body),
                None,
            )
            .await
        }
    };
    let (status, body) = put(json!({"businessDateField": "code"})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(
        body.to_string()
            .contains("Business date field must be date or datetime"),
        "{body}"
    );
    let (status, body) = put(json!({"schedule": "monthly"})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let (status, body) = put(json!({"timezone": "Mars/Olympus"})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let (status, body) = put(json!({"ageDays": "soon"})).await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "non-numeric values are refused: {body}"
    );
    let (status, body) = put(json!({"ageDays": 30, "batchSize": 99999, "weekday": 9})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["batchSize"], 10000);
    assert_eq!(body["weekday"], 6);
    assert_eq!(body["timezone"], "Asia/Bangkok");
    let (status, body) = send(
        &h.app,
        "GET",
        "/api/system/archive/policies",
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["policies"].as_array().unwrap().len(), 1);
    assert_eq!(body["eligibleEntities"][0]["name"], "SALES_OrderEntity");
}

#[tokio::test]
async fn run_archives_old_documents_and_restore_brings_one_back() {
    let h = harness().await;
    make_order(&h, "OLD-1", "2001-01-01").await;
    make_order(&h, "FUTURE-1", "2999-01-01").await;
    assert_eq!(live_orders(&h).await, 2);
    let (status, body) = send(
        &h.app,
        "PUT",
        "/api/system/archive/policies/SALES_OrderEntity",
        Some(owner()),
        Some(json!({"ageDays": 0})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = send(
        &h.app,
        "GET",
        "/api/system/archive/SALES_OrderEntity/preview",
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["eligible"], 1, "{body}");
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/system/archive/SALES_OrderEntity/run",
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["archived"], 1, "{body}");
    assert_eq!(body["failed"], 0, "{body}");
    assert_eq!(live_orders(&h).await, 1, "only the future order stays live");

    let (status, body) = send(
        &h.app,
        "GET",
        "/api/system/archive/documents",
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let archive_id = body["items"][0]["archiveId"].as_str().unwrap().to_string();
    let (status, body) = send(
        &h.app,
        "GET",
        &format!("/api/system/archive/documents/{archive_id}"),
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["header"]["code"], "OLD-1");
    assert_eq!(body["lines"][0]["rows"][0]["item"], "pen");

    let (status, body) = send(
        &h.app,
        "POST",
        &format!("/api/system/archive/documents/{archive_id}/restore"),
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["restored"], true);
    assert_eq!(body["linesInserted"], 1);
    assert_eq!(live_orders(&h).await, 2);
    let (status, body) = send(
        &h.app,
        "POST",
        &format!("/api/system/archive/documents/{archive_id}/restore"),
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["reason"], "Document has already been restored");

    let (status, body) = send(
        &h.app,
        "GET",
        "/api/system/data-jobs?type=archive",
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"][0]["status"], "completed");
    let (status, body) = send(
        &h.app,
        "GET",
        "/api/system/storage",
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body["filesystem"]["data"].is_object() || body["filesystem"]["data"].is_null(),
        "{body}"
    );
}

#[tokio::test]
async fn a_tampered_payload_is_refused_with_422() {
    let h = harness().await;
    make_order(&h, "T-1", "2001-01-01").await;
    send(
        &h.app,
        "PUT",
        "/api/system/archive/policies/SALES_OrderEntity",
        Some(owner()),
        Some(json!({"ageDays": 0})),
        None,
    )
    .await;
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/system/archive/SALES_OrderEntity/run",
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, body) = send(
        &h.app,
        "GET",
        "/api/system/archive/documents",
        Some(owner()),
        None,
        None,
    )
    .await;
    let archive_id = body["items"][0]["archiveId"].as_str().unwrap().to_string();
    let dir = h
        .dir
        .join("archive")
        .join("documents")
        .join("SALES_OrderEntity");
    let file = std::fs::read_dir(&dir)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    std::fs::write(&file, b"{\"tampered\":true}").unwrap();
    let (status, body) = send(
        &h.app,
        "GET",
        &format!("/api/system/archive/documents/{archive_id}"),
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(body.to_string().contains("checksum failed"), "{body}");
    let (status, _) = send(
        &h.app,
        "POST",
        &format!("/api/system/archive/documents/{archive_id}/restore"),
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn running_without_an_enabled_policy_is_refused() {
    let h = harness().await;
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/system/archive/SALES_OrderEntity/run",
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(
        body.to_string().contains("enabled archive policy"),
        "{body}"
    );
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/system/archive/NOPE/run",
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

/// Background work starts once, from `start_background`, never from a request.
#[tokio::test]
async fn interrupted_jobs_recover_at_start_not_on_a_request() {
    let h = harness().await;
    let job = "0123456789abcdef0123456789abcdef";
    rusqlite::Connection::open(h.dir.join("web.db"))
        .unwrap()
        .execute(
            "INSERT INTO FW_DataJob(jobId, type, entityName, status, requestedBy)
             VALUES(?1, 'archive', 'SALES_OrderEntity', 'running', 'owner@example.test')",
            [job],
        )
        .unwrap();
    let status_of = |dir: &std::path::Path| {
        rusqlite::Connection::open(dir.join("web.db"))
            .unwrap()
            .query_row(
                "SELECT status FROM FW_DataJob WHERE jobId = ?1",
                [job],
                |row| row.get::<_, String>(0),
            )
            .unwrap()
    };
    // Requests do not start background work any more.
    let (status, body) = send(
        &h.app,
        "GET",
        "/api/system/data-jobs",
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert_eq!(status_of(&h.dir), "running");

    // Serve calls start_background once: the job left running becomes failed.
    formalys::http::routes::start_background(&h.state);
    let mut recovered = false;
    for _ in 0..100 {
        if status_of(&h.dir) == "failed" {
            recovered = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(recovered, "start_background recovers the interrupted job");
}
