//! Designer HTTP routes, permission denials, preview limits and interrupted apply.
use axum::body::Body;
use axum::http::{Request, StatusCode};
use formalys::access::Environment;
use formalys::auth::Caller;
use formalys::http::{app, state::*};
use formalys::meta::{ApplyHook, Registry, store_for};
use formalys::schema;
use rusqlite::Transaction;
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt;

/// The instance owner exists as an enabled account, as on every real instance.
/// The route gate checks the account and the owner row before any handler runs.
const OWNER_SEED: &str =
    "INSERT INTO FW_Account(id, email, display_name) VALUES(1,'owner@example.test','Owner');
     INSERT INTO FW_InstanceOwner(id, account_id) VALUES(1,1);
     INSERT INTO FW_AuthConfig(id, owner_email) VALUES(1,'owner@example.test');";

const ORIGIN: &str = "https://forms.example.test";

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

fn harness(environment: &str) -> Harness {
    let dir =
        std::env::temp_dir().join(format!("formalys-meta-{:032x}", getrandom::u64().unwrap()));
    std::fs::create_dir(&dir).unwrap();
    let instance = schema::Instance {
        name: "test",
        environment,
        origin: ORIGIN,
    };
    let db = schema::initialize(&dir.join("web.db"), instance, |tx| {
        tx.execute_batch(OWNER_SEED)
    })
    .unwrap();
    let env = match environment {
        "UAT" => Environment::Uat,
        "PROD" => Environment::Prod,
        _ => Environment::Dev,
    };
    let info = InstanceInfo {
        name: "test".into(),
        environment: env,
        origin: ORIGIN.into(),
        state_dir: dir.clone(),
    };
    Harness {
        app: app::build(AppState::new(info, db)),
        dir,
    }
}

async fn send_full(
    app: &axum::Router,
    method: &str,
    path: &str,
    caller: Option<Caller>,
    body: Option<Value>,
    extra: &[(&str, &str)],
) -> (StatusCode, Value, axum::http::HeaderMap) {
    let mut builder = Request::builder()
        .method(method)
        .uri(path)
        .header("host", "forms.example.test");
    if method != "GET" {
        builder = builder
            .header("origin", ORIGIN)
            .header("content-type", "application/json");
    }
    for (key, value) in extra {
        builder = builder.header(*key, *value);
    }
    let request_body = body
        .map(|value| Body::from(value.to_string()))
        .unwrap_or_else(Body::empty);
    let mut request = builder.body(request_body).unwrap();
    if let Some(caller) = caller {
        request.extensions_mut().insert(caller);
    }
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, value, headers)
}

async fn send(
    app: &axum::Router,
    method: &str,
    path: &str,
    caller: Option<Caller>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let (status, value, _) = send_full(app, method, path, caller, body, &[]).await;
    (status, value)
}

fn sales_app() -> Value {
    json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]})
}
fn sales_table() -> Value {
    json!({"kind":"table","name":"SALES_Customer","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"}]})
}

#[tokio::test]
async fn designer_requires_sign_in_and_owner_in_dev() {
    let h = harness("DEV");
    let (status, _) = send(&h.app, "GET", "/api/designer/snapshot", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = send(
        &h.app,
        "GET",
        "/api/designer/snapshot",
        Some(member()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn owner_creates_app_table_and_lists_them() {
    let h = harness("DEV");
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(sales_app()),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(sales_table()),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = send(
        &h.app,
        "GET",
        "/api/designer/artifacts",
        Some(owner()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body["artifacts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["name"] == "SALES_Customer")
    );
    let (status, body) = send(&h.app, "GET", "/api/designer/catalog", Some(owner()), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["catalog"]["tables"][0]["name"], "SALES_Customer");
}

#[tokio::test]
async fn higher_layer_can_store_the_same_table_name() {
    let h = harness("DEV");
    send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(json!({"kind":"app","name":"sales","models":[{"name":"Vendor","layer":"DEV"},{"name":"Custom","layer":"CUS"}]})),
    )
    .await;
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(json!({"kind":"table","name":"SALES_Customer","app":"sales","model":"Vendor","layer":"DEV","fields":[{"name":"name","type":"string"}]})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(json!({"kind":"table","name":"SALES_Customer","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"},{"name":"note","type":"string"}]})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = send(
        &h.app,
        "GET",
        "/api/designer/customization/table/SALES_Customer",
        Some(owner()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let (status, body) = send(
        &h.app,
        "GET",
        "/api/designer/customization/table/SALES_Customer?app=sales&model=Custom",
        Some(owner()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["effective"]["model"], "Custom");
}

#[tokio::test]
async fn creating_an_app_is_owner_only() {
    let h = harness("DEV");
    let (status, _) = send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(member()),
        Some(sales_app()),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn uat_refuses_direct_edits() {
    let h = harness("UAT");
    let (status, _) = send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(sales_app()),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn unauthorized_missing_and_present_artifacts_share_one_refusal() {
    let h = harness("DEV");
    send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(sales_app()),
    )
    .await;
    send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(sales_table()),
    )
    .await;
    let (present_get, _) = send(
        &h.app,
        "GET",
        "/api/designer/customization/table/SALES_Customer",
        Some(member()),
        None,
    )
    .await;
    let (missing_get, _) = send(
        &h.app,
        "GET",
        "/api/designer/customization/table/SALES_Missing",
        Some(member()),
        None,
    )
    .await;
    assert_eq!(present_get, StatusCode::FORBIDDEN);
    assert_eq!(missing_get, present_get);

    let (present_delete, _) = send(
        &h.app,
        "DELETE",
        "/api/designer/artifacts/table/SALES_Customer",
        Some(member()),
        None,
    )
    .await;
    let (missing_delete, _) = send(
        &h.app,
        "DELETE",
        "/api/designer/artifacts/table/SALES_Missing",
        Some(member()),
        None,
    )
    .await;
    assert_eq!(present_delete, StatusCode::FORBIDDEN);
    assert_eq!(missing_delete, present_delete);
}

#[tokio::test]
async fn owner_can_read_uat_metadata_and_reload_rebuilds() {
    let h = harness("DEV");
    send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(sales_app()),
    )
    .await;
    send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(sales_table()),
    )
    .await;
    let db = rusqlite::Connection::open(h.dir.join("web.db")).unwrap();
    db.execute(
        "INSERT INTO FW_Artifact(kind, name, app, model, layer, json) VALUES('table','SALES_Order','sales','Custom','CUS', ?1)",
        [json!({"kind":"table","name":"SALES_Order","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"}]}).to_string()],
    )
    .unwrap();
    let (_, before) = send(&h.app, "GET", "/api/designer/catalog", Some(owner()), None).await;
    assert!(
        before["catalog"]["tables"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["name"] != "SALES_Order")
    );
    let (status, reload) = send(
        &h.app,
        "POST",
        "/api/designer/reload",
        Some(owner()),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{reload}");
    let (_, after) = send(&h.app, "GET", "/api/designer/catalog", Some(owner()), None).await;
    assert!(
        after["catalog"]["tables"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["name"] == "SALES_Order"),
        "{after}"
    );

    let uat = harness("UAT");
    let db = rusqlite::Connection::open(uat.dir.join("web.db")).unwrap();
    db.execute(
        "INSERT INTO FW_Artifact(kind, name, app, model, layer, json) VALUES('app','sales','sales','',NULL, ?1)",
        [sales_app().to_string()],
    )
    .unwrap();
    db.execute(
        "INSERT INTO FW_Artifact(kind, name, app, model, layer, json) VALUES('table','SALES_Customer','sales','Custom','CUS', ?1)",
        [sales_table().to_string()],
    )
    .unwrap();
    let (status, _) = send(
        &uat.app,
        "POST",
        "/api/designer/reload",
        Some(owner()),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, listed) = send(
        &uat.app,
        "GET",
        "/api/designer/artifacts",
        Some(owner()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert!(
        listed["artifacts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["name"] == "SALES_Customer"),
        "{listed}"
    );
    let (status, catalog) = send(
        &uat.app,
        "GET",
        "/api/designer/catalog?app=sales",
        Some(owner()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{catalog}");
    let (status, snapshot) = send(
        &uat.app,
        "GET",
        "/api/designer/snapshot",
        Some(owner()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{snapshot}");
    let (status, _) = send(
        &uat.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(json!({"kind":"table","name":"SALES_Note","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"}]})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn non_owner_cannot_write_executable_code() {
    let h = harness("DEV");
    send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(sales_app()),
    )
    .await;
    let script = json!({"kind":"script","name":"SALES_Hook","app":"sales","model":"Custom","layer":"CUS","code":"return 1"});
    let (status, _) = send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(member()),
        Some(script),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn change_set_preview_apply_and_stale_preview() {
    let h = harness("DEV");
    send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(sales_app()),
    )
    .await;
    let (status, snapshot) =
        send(&h.app, "GET", "/api/designer/snapshot", Some(owner()), None).await;
    assert_eq!(status, StatusCode::OK, "{snapshot}");
    let change = json!({
        "version": 1,
        "baseRevision": snapshot["revision"],
        "source": "designer",
        "operations": [{"op":"upsert","kind":"table","name":"SALES_Customer","artifact": sales_table()}]
    });
    let (status, preview) = send(
        &h.app,
        "POST",
        "/api/designer/change-sets/validate",
        Some(owner()),
        Some(change.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let preview_id = preview["previewId"].as_str().unwrap().to_string();
    let (status, applied) = send(
        &h.app,
        "POST",
        "/api/designer/change-sets/apply",
        Some(owner()),
        Some(json!({"previewId": preview_id, "confirmation": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{applied}");
    let (status, _) = send(
        &h.app,
        "POST",
        "/api/designer/change-sets/apply",
        Some(owner()),
        Some(json!({"previewId": preview_id, "confirmation": true})),
    )
    .await;
    assert_eq!(status, StatusCode::GONE);

    let (_, snapshot) = send(&h.app, "GET", "/api/designer/snapshot", Some(owner()), None).await;
    let change = json!({
        "version": 1,
        "baseRevision": snapshot["revision"],
        "source": "designer",
        "operations": [{"op":"upsert","kind":"table","name":"SALES_Order","artifact":{"kind":"table","name":"SALES_Order","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"}]}}]
    });
    let (_, preview) = send(
        &h.app,
        "POST",
        "/api/designer/change-sets/validate",
        Some(owner()),
        Some(change),
    )
    .await;
    send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(json!({"kind":"table","name":"SALES_Note","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"}]})),
    )
    .await;
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/designer/change-sets/apply",
        Some(owner()),
        Some(json!({"previewId": preview["previewId"], "confirmation": true})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
}

#[tokio::test]
async fn apply_requires_confirmation_and_preview_belongs_to_one_account() {
    let h = harness("DEV");
    send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(sales_app()),
    )
    .await;
    let (_, snapshot) = send(&h.app, "GET", "/api/designer/snapshot", Some(owner()), None).await;
    let change = json!({
        "version": 1,
        "baseRevision": snapshot["revision"],
        "source": "designer",
        "operations": [{"op":"upsert","kind":"table","name":"SALES_Customer","artifact": sales_table()}]
    });
    let (_, preview) = send(
        &h.app,
        "POST",
        "/api/designer/change-sets/validate",
        Some(owner()),
        Some(change),
    )
    .await;
    let preview_id = preview["previewId"].as_str().unwrap().to_string();
    let (status, _) = send(
        &h.app,
        "POST",
        "/api/designer/change-sets/apply",
        Some(owner()),
        Some(json!({"previewId": preview_id, "confirmation": false})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = send(
        &h.app,
        "POST",
        "/api/designer/change-sets/apply",
        Some(member()),
        Some(json!({"previewId": preview_id, "confirmation": true})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn change_set_validate_and_report_validate_keep_semantic_errors() {
    let h = harness("DEV");
    send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(sales_app()),
    )
    .await;
    send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(sales_table()),
    )
    .await;
    let (_, snapshot) = send(&h.app, "GET", "/api/designer/snapshot", Some(owner()), None).await;
    let change = json!({
        "version": 1,
        "baseRevision": snapshot["revision"],
        "source": "designer",
        "operations": [{"op":"upsert","kind":"table","name":"SALES_Order","artifact":{"kind":"table","name":"SALES_Order","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"status","type":"enum","enumName":"SALES_Missing"}]}}]
    });
    let (status, preview) = send(
        &h.app,
        "POST",
        "/api/designer/change-sets/validate",
        Some(owner()),
        Some(change),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{preview}");
    assert_eq!(preview["valid"], false);
    assert!(preview["previewId"].is_null());

    let (status, report) = send(
        &h.app,
        "POST",
        "/api/designer/reports/validate",
        Some(owner()),
        Some(json!({"artifact":{"kind":"report","name":"SALES_BadReport","app":"sales","model":"Custom","layer":"CUS","dataSource":"SALES_Missing","bands":[{"type":"body","elements":[]}]}})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{report}");
    assert_eq!(report["valid"], false);
}

#[tokio::test]
async fn invalid_artifact_returns_422_and_keeps_registry() {
    let h = harness("DEV");
    send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(sales_app()),
    )
    .await;
    let bad = json!({"kind":"table","name":"SALES_Bad","app":"sales","model":"Custom","fields":[{"name":"status","type":"enum","enumName":"SALES_Missing"}]});
    let (status, _) = send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(bad),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (_, catalog) = send(&h.app, "GET", "/api/designer/catalog", Some(owner()), None).await;
    assert!(catalog["catalog"]["tables"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn panicking_apply_hook_rolls_back_and_later_requests_succeed() {
    let dir =
        std::env::temp_dir().join(format!("formalys-meta-{:032x}", getrandom::u64().unwrap()));
    std::fs::create_dir(&dir).unwrap();
    let instance = schema::Instance {
        name: "test",
        environment: "DEV",
        origin: ORIGIN,
    };
    let db = schema::initialize(&dir.join("web.db"), instance, |tx| {
        tx.execute_batch(OWNER_SEED)
    })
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
    let panicked: Result<(), _> = state
        .db(|db| {
            db.execute_batch("BEGIN IMMEDIATE")?;
            db.execute(
                "INSERT INTO FW_Artifact(kind, name, app, model, layer, json) VALUES('app','sales','sales','',NULL,'{}')",
                [],
            )?;
            panic!("writer panic");
            #[allow(unreachable_code)]
            Ok(())
        })
        .await;
    assert!(panicked.is_err());
    let count = state
        .db(|db| {
            db.execute_batch("BEGIN IMMEDIATE")?;
            let count: i64 =
                db.query_row("SELECT count(*) FROM FW_Artifact", [], |row| row.get(0))?;
            db.execute_batch("COMMIT")?;
            Ok(count)
        })
        .await
        .expect("later request should succeed");
    assert_eq!(count, 0);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn designer_etag_empty_304_and_put_diagnostics() {
    let h = harness("DEV");
    send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(sales_app()),
    )
    .await;
    send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(sales_table()),
    )
    .await;
    let (status, listed, headers) = send_full(
        &h.app,
        "GET",
        "/api/designer/artifacts",
        Some(owner()),
        None,
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    let etag = headers.get("etag").unwrap().to_str().unwrap().to_string();
    let (status, body, _) = send_full(
        &h.app,
        "GET",
        "/api/designer/artifacts",
        Some(owner()),
        None,
        &[("if-none-match", etag.as_str())],
    )
    .await;
    assert_eq!(status, StatusCode::NOT_MODIFIED);
    assert_eq!(body, Value::Null);

    let (status, catalog, cat_headers) = send_full(
        &h.app,
        "GET",
        "/api/designer/catalog",
        Some(owner()),
        None,
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{catalog}");
    let cat_etag = cat_headers
        .get("etag")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let (status, body, _) = send_full(
        &h.app,
        "GET",
        "/api/designer/catalog",
        Some(owner()),
        None,
        &[("if-none-match", cat_etag.as_str())],
    )
    .await;
    assert_eq!(status, StatusCode::NOT_MODIFIED);
    assert_eq!(body, Value::Null);

    let (status, body) = send(
        &h.app,
        "PUT",
        "/api/designer/artifacts/table/SALES_Customer",
        Some(owner()),
        Some(json!({"kind":"table","name":"SALES_Customer","app":"sales","model":"Custom","fields":[{"name":"status","type":"enum","enumName":""}]})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(body.get("diagnostics").is_some(), "{body}");
}

struct FailHook;
impl ApplyHook for FailHook {
    fn apply(
        &self,
        _tx: &Transaction<'_>,
        _before: &Registry,
        _after: &Registry,
    ) -> Result<(), formalys::meta::HookRefusal> {
        Err("interrupted".to_string().into())
    }
}

#[tokio::test]
async fn interrupted_apply_leaves_metadata_revision_and_audit_unchanged() {
    let h = harness("DEV");
    send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(sales_app()),
    )
    .await;
    store_for(&h.dir).register_hook(Arc::new(FailHook));
    let db_path = h.dir.join("web.db");
    let before = rusqlite::Connection::open(&db_path).unwrap();
    let revision_before: i64 = before
        .query_row("SELECT revision FROM FW_Revision", [], |row| row.get(0))
        .unwrap();
    let artifacts_before: i64 = before
        .query_row("SELECT count(*) FROM FW_Artifact", [], |row| row.get(0))
        .unwrap();
    // Owner access rows are written before the attempt; only metadata.apply
    // rows record a change, so that is what must stay unchanged.
    let audit_before: i64 = before
        .query_row(
            "SELECT count(*) FROM FW_Audit WHERE operation = 'metadata.apply'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let change_audit_before: i64 = before
        .query_row("SELECT count(*) FROM FW_ChangeSetAudit", [], |row| {
            row.get(0)
        })
        .unwrap();
    let snapshot_before = store_for(&h.dir).snapshot().revision().to_string();
    drop(before);
    let (status, _) = send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(sales_table()),
    )
    .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    let after = rusqlite::Connection::open(&db_path).unwrap();
    let revision_after: i64 = after
        .query_row("SELECT revision FROM FW_Revision", [], |row| row.get(0))
        .unwrap();
    let artifacts_after: i64 = after
        .query_row("SELECT count(*) FROM FW_Artifact", [], |row| row.get(0))
        .unwrap();
    let audit_after: i64 = after
        .query_row(
            "SELECT count(*) FROM FW_Audit WHERE operation = 'metadata.apply'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let change_audit_after: i64 = after
        .query_row("SELECT count(*) FROM FW_ChangeSetAudit", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(revision_before, revision_after);
    assert_eq!(artifacts_before, artifacts_after);
    assert_eq!(audit_before, audit_after);
    assert_eq!(change_audit_before, change_audit_after);
    assert_eq!(snapshot_before, store_for(&h.dir).snapshot().revision());
}

#[tokio::test]
async fn preview_cap_is_three_per_account() {
    let h = harness("DEV");
    send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(sales_app()),
    )
    .await;
    let (_, snapshot) = send(&h.app, "GET", "/api/designer/snapshot", Some(owner()), None).await;
    let mut ids = Vec::new();
    for index in 0..4 {
        let table = json!({"kind":"table","name": format!("SALES_T{index}"),"app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"}]});
        let change = json!({
            "version": 1,
            "baseRevision": snapshot["revision"],
            "source": "designer",
            "operations": [{"op":"upsert","kind":"table","name": table["name"], "artifact": table}]
        });
        let (status, preview) = send(
            &h.app,
            "POST",
            "/api/designer/change-sets/validate",
            Some(owner()),
            Some(change),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{preview}");
        ids.push(preview["previewId"].as_str().unwrap().to_string());
    }
    let (status, _) = send(
        &h.app,
        "POST",
        "/api/designer/change-sets/apply",
        Some(owner()),
        Some(json!({"previewId": ids[0], "confirmation": true})),
    )
    .await;
    assert_eq!(status, StatusCode::GONE);
    for preview_id in &ids[1..] {
        store_for(&h.dir)
            .peek_preview(preview_id, 1)
            .expect("remaining previews must still belong to the owner");
    }
    assert!(
        store_for(&h.dir).peek_preview(&ids[1], 2).is_err(),
        "another account must not read the owner's preview"
    );
}

#[tokio::test]
async fn purge_orphan_protects_system_tables_and_requires_dev_orphan_row() {
    let h = harness("DEV");
    send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(sales_app()),
    )
    .await;
    send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(sales_table()),
    )
    .await;
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/designer/orphans/web_identity/purge",
        Some(owner()),
        Some(json!({"confirmation":"web_identity"})),
    )
    .await;
    assert_ne!(status, StatusCode::OK, "{body}");
    let db = rusqlite::Connection::open(h.dir.join("web.db")).unwrap();
    let identity: i64 = db
        .query_row("SELECT count(*) FROM web_identity", [], |row| row.get(0))
        .unwrap();
    assert_eq!(identity, 1);

    let (status, body) = send(
        &h.app,
        "POST",
        "/api/designer/orphans/SALES_Customer/purge",
        Some(owner()),
        Some(json!({"confirmation":"SALES_Customer"})),
    )
    .await;
    assert_ne!(status, StatusCode::OK, "{body}");

    let (status, _) = send(
        &h.app,
        "DELETE",
        "/api/designer/artifacts/table/SALES_Customer",
        Some(owner()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let orphan_app: Option<String> = db
        .query_row(
            "SELECT app FROM FW_OrphanTable WHERE name = 'SALES_Customer'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(orphan_app.as_deref(), Some("sales"));

    let (status, body) = send(
        &h.app,
        "POST",
        "/api/designer/orphans/SALES_Customer/purge",
        Some(owner()),
        Some(json!({"confirmation":"SALES_Customer"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let remaining: i64 = db
        .query_row(
            "SELECT count(*) FROM FW_OrphanTable WHERE name = 'SALES_Customer'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(remaining, 0);
    let audit: i64 = db
        .query_row(
            "SELECT count(*) FROM FW_Audit WHERE operation = 'metadata.purge'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(audit, 1);
}

#[tokio::test]
async fn purge_orphan_is_refused_outside_dev() {
    let h = harness("UAT");
    let db = rusqlite::Connection::open(h.dir.join("web.db")).unwrap();
    db.execute(
        "INSERT INTO FW_OrphanTable(name, app) VALUES('SALES_Gone', 'sales')",
        [],
    )
    .unwrap();
    db.execute("CREATE TABLE SALES_Gone (id INTEGER)", [])
        .unwrap();
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/designer/orphans/SALES_Gone/purge",
        Some(owner()),
        Some(json!({"confirmation":"SALES_Gone"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let still: i64 = db
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='SALES_Gone'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(still, 1);
}

#[tokio::test]
async fn model_put_and_artifact_move_rules() {
    let h = harness("DEV");
    send(
        &h.app,
        "PUT",
        "/api/designer/artifacts/app/sales",
        Some(owner()),
        Some(json!({"kind":"app","name":"sales","models":[]})),
    )
    .await;
    let (status, body) = send(
        &h.app,
        "PUT",
        "/api/designer/artifacts/model/sales/Custom",
        Some(owner()),
        Some(json!({"layer":"CUS","label":"Custom"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(sales_table()),
    )
    .await;
    let moved = json!({"kind":"table","name":"SALES_Customer","app":"stock","model":"Custom","fields":[{"name":"name","type":"string"}]});
    let (status, _) = send(
        &h.app,
        "PUT",
        "/api/designer/artifacts/table/SALES_Customer",
        Some(owner()),
        Some(moved),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn designer_audit_records_updates_and_redacts_secrets() {
    let h = harness("DEV");
    send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(sales_app()),
    )
    .await;
    send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(json!({"kind":"table","name":"SALES_Account","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"},{"name":"passwordHash","type":"string"}],"indexes":[{"name":"SALES_AccountSecret","fields":["passwordHash"]}]})),
    )
    .await;
    send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(json!({"kind":"function","name":"SALES_Fn","app":"sales","model":"Custom","layer":"CUS","code":"return 1;"})),
    )
    .await;
    let (status, body) = send(
        &h.app,
        "PUT",
        "/api/designer/artifacts/function/SALES_Fn",
        Some(owner()),
        Some(json!({"kind":"function","name":"SALES_Fn","app":"sales","model":"Custom","layer":"CUS","code":"return 2;"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let db = rusqlite::Connection::open(h.dir.join("web.db")).unwrap();
    let (app, change_set): (Option<String>, String) = db
        .query_row(
            "SELECT a.app, c.change_set_json FROM FW_Audit a JOIN FW_ChangeSetAudit c ON c.account_id = a.account_id WHERE a.operation = 'metadata.apply' ORDER BY c.id DESC LIMIT 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(app.as_deref(), Some("sales"));
    assert!(
        change_set.contains("\"op\":\"update\"") || change_set.contains("update"),
        "{change_set}"
    );
    assert!(!change_set.contains("return 2;"), "{change_set}");
    assert!(change_set.contains("sha256"), "{change_set}");

    let (_, snapshot) = send(&h.app, "GET", "/api/designer/snapshot", Some(owner()), None).await;
    let table = snapshot["artifacts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == "SALES_Account")
        .unwrap();
    assert!(
        table["fields"]
            .as_array()
            .unwrap()
            .iter()
            .all(|field| field["name"] != "passwordHash"),
        "{table}"
    );
    assert!(
        table["indexes"]
            .as_array()
            .is_none_or(|indexes| indexes.is_empty()),
        "{table}"
    );

    send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(json!({"kind":"translation","name":"SALES_En","app":"sales","model":"Custom","layer":"CUS","locale":"en","resources":{"code":"Keep me","table.SALES_Account.label":"Account"}})),
    )
    .await;
    let translation_audit: String = db
        .query_row(
            "SELECT change_set_json FROM FW_ChangeSetAudit ORDER BY id DESC LIMIT 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(translation_audit.contains("Keep me"), "{translation_audit}");

    let denied_before: i64 = db
        .query_row(
            "SELECT count(*) FROM FW_Audit WHERE outcome = 'denied'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let (status, _) = send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(member()),
        Some(sales_table()),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let denied_after: i64 = db
        .query_row(
            "SELECT count(*) FROM FW_Audit WHERE outcome = 'denied'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(denied_after > denied_before);

    let owner_reads: i64 = db
        .query_row(
            "SELECT count(*) FROM FW_Audit WHERE outcome = 'success' AND operation LIKE 'metadata.read%'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(owner_reads > 0);
}

#[tokio::test]
async fn apply_rebuilds_stale_before_snapshot_and_purge_is_case_insensitive() {
    let h = harness("DEV");
    send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(sales_app()),
    )
    .await;
    send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(sales_table()),
    )
    .await;
    let db_path = h.dir.join("web.db");
    let mut db = rusqlite::Connection::open(&db_path).unwrap();
    db.execute(
        "INSERT INTO FW_Artifact(kind, name, app, model, layer, json) VALUES('table','SALES_Order','sales','Custom','CUS', ?1)",
        [json!({"kind":"table","name":"SALES_Order","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"}]}).to_string()],
    )
    .unwrap();
    let stored = store_for(&h.dir).load(&db).unwrap();
    let change = json!({
        "version": 1,
        "baseRevision": formalys::meta::metadata_revision(&stored),
        "source": "designer",
        "operations": [{"op":"upsert","kind":"table","name":"SALES_Note","artifact":{"kind":"table","name":"SALES_Note","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"}]}}]
    });
    let preview = formalys::meta::preview_change_set(&stored, &change, true);
    assert!(preview.valid, "{:?}", preview.registry_errors);
    struct BeforeHook;
    impl ApplyHook for BeforeHook {
        fn apply(
            &self,
            _tx: &Transaction<'_>,
            before: &Registry,
            _after: &Registry,
        ) -> Result<(), formalys::meta::HookRefusal> {
            if before.table("SALES_Order").is_none() {
                return Err("stale before snapshot".to_string().into());
            }
            Ok(())
        }
    }
    store_for(&h.dir).register_hook(Arc::new(BeforeHook));
    store_for(&h.dir)
        .apply(&mut db, 1, "designer", &change, &preview)
        .expect("apply should rebuild before from stored artifacts");
    let stale = store_for(&h.dir).apply(&mut db, 1, "designer", &change, &preview);
    assert!(
        matches!(stale, Err(formalys::meta::ApplyError::StaleRevision)),
        "{stale:?}"
    );

    send(
        &h.app,
        "DELETE",
        "/api/designer/artifacts/table/SALES_Customer",
        Some(owner()),
        None,
    )
    .await;
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/designer/orphans/fw_account/purge",
        Some(owner()),
        Some(json!({"confirmation":"fw_account"})),
    )
    .await;
    assert_ne!(status, StatusCode::OK, "{body}");
    let accounts: i64 = db
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='FW_Account'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(accounts, 1);

    let (status, listed) = send(&h.app, "GET", "/api/designer/orphans", Some(owner()), None).await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert!(
        listed["orphans"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["name"] == "SALES_Customer" && item["app"] == "sales"),
        "{listed}"
    );
}

fn audit_outcome_count(dir: &std::path::Path, account_id: i64, outcome: &str) -> i64 {
    rusqlite::Connection::open(dir.join("web.db"))
        .unwrap()
        .query_row(
            "SELECT count(*) FROM FW_Audit WHERE account_id = ?1 AND outcome = ?2",
            rusqlite::params![account_id, outcome],
            |row| row.get(0),
        )
        .unwrap()
}

fn audit_count(dir: &std::path::Path, account_id: i64, operation: &str, outcome: &str) -> i64 {
    rusqlite::Connection::open(dir.join("web.db"))
        .unwrap()
        .query_row(
            "SELECT count(*) FROM FW_Audit WHERE account_id = ?1 AND operation = ?2 AND outcome = ?3",
            rusqlite::params![account_id, operation, outcome],
            |row| row.get(0),
        )
        .unwrap()
}

#[tokio::test]
async fn refusals_and_owner_access_are_audited_once_per_request() {
    let h = harness("DEV");
    for artifact in [sales_app(), sales_table()] {
        let (status, body) = send(
            &h.app,
            "POST",
            "/api/designer/artifacts",
            Some(owner()),
            Some(artifact),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }

    // A member with no grants is refused once, however many apps and artifacts exist.
    // The route gate refuses before the handler runs and writes that one row, so
    // the count is by outcome: the designer adds no second row for the same request.
    let denied_before = audit_outcome_count(&h.dir, 2, "denied");
    let (status, body) = send(
        &h.app,
        "GET",
        "/api/designer/artifacts",
        Some(member()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(audit_outcome_count(&h.dir, 2, "denied") - denied_before, 1);

    // The owner's read and write are each recorded once.
    let read_before = audit_count(&h.dir, 1, "metadata.read", "success");
    let (status, body) = send(
        &h.app,
        "GET",
        "/api/designer/artifacts",
        Some(owner()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        audit_count(&h.dir, 1, "metadata.read", "success") - read_before,
        1
    );
    let create_before = audit_count(&h.dir, 1, "metadata.create", "success");
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(json!({"kind":"table","name":"SALES_Other","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"}]})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(
        audit_count(&h.dir, 1, "metadata.create", "success") - create_before,
        1
    );

    // A forbidden catalog scope is audited, not returned silently.
    // The route gate refuses before the handler runs and writes that one row, so
    // the count is by outcome: the designer adds no second row for the same request.
    let denied_before = audit_outcome_count(&h.dir, 2, "denied");
    let (status, _) = send(
        &h.app,
        "GET",
        "/api/designer/catalog?app=sales",
        Some(member()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(audit_outcome_count(&h.dir, 2, "denied") - denied_before, 1);
}

#[tokio::test]
async fn every_request_starts_outside_a_transaction() {
    let dir = std::env::temp_dir().join(format!(
        "formalys-meta-tx-{:032x}",
        getrandom::u64().unwrap()
    ));
    std::fs::create_dir(&dir).unwrap();
    let instance = schema::Instance {
        name: "test",
        environment: "DEV",
        origin: ORIGIN,
    };
    let db = schema::initialize(&dir.join("web.db"), instance, |tx| {
        tx.execute_batch(OWNER_SEED)
    })
    .unwrap();
    let info = InstanceInfo {
        name: "test".into(),
        environment: Environment::Dev,
        origin: ORIGIN.into(),
        state_dir: dir.clone(),
    };
    let state = AppState::new(info, db);
    // A request that leaves a transaction open, as after a failed ROLLBACK.
    state
        .db(|db| {
            db.execute_batch("BEGIN")
                .map_err(|_| formalys::http::error::ApiError::internal())
        })
        .await
        .unwrap();
    let autocommit = state.db(|db| Ok(db.is_autocommit())).await.unwrap();
    assert!(
        autocommit,
        "the next request must not run inside a transaction"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn designer_responses_are_never_stored_by_shared_caches() {
    let h = harness("DEV");
    send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(sales_app()),
    )
    .await;
    let (status, _, headers) = send_full(
        &h.app,
        "GET",
        "/api/designer/artifacts",
        Some(owner()),
        None,
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers.get("cache-control").unwrap(), "no-store");
    let etag = headers.get("etag").unwrap().to_str().unwrap().to_string();
    let (status, _, headers) = send_full(
        &h.app,
        "GET",
        "/api/designer/artifacts",
        Some(owner()),
        None,
        &[("if-none-match", etag.as_str())],
    )
    .await;
    assert_eq!(status, StatusCode::NOT_MODIFIED);
    assert_eq!(headers.get("cache-control").unwrap(), "no-store");
    let (status, _, headers) = send_full(
        &h.app,
        "GET",
        "/api/designer/artifacts",
        Some(member()),
        None,
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(headers.get("cache-control").unwrap(), "no-store");
}
