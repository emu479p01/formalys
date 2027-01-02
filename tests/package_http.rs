//! Package export/import, promotion, vendor updates and route denials.
use axum::body::Body;
use axum::http::{Request, StatusCode};
use formalys::access::Environment;
use formalys::auth::Caller;
use formalys::http::{app, state::*};
use formalys::meta::{ApplyHook, HookRefusal, Registry, store_for};
use formalys::schema;
use rusqlite::Transaction;
use serde_json::{Value, json};
use std::sync::Arc;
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

fn member() -> Caller {
    Caller {
        account_id: 2,
        email: "member@example.test".into(),
        is_owner: false,
        signed_in_at: 1,
    }
}

fn other() -> Caller {
    Caller {
        account_id: 3,
        email: "other@example.test".into(),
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
    let dir = std::env::temp_dir().join(format!("formalys-pkg-{:032x}", getrandom::u64().unwrap()));
    std::fs::create_dir(&dir).unwrap();
    let instance = schema::Instance {
        name: "test",
        environment,
        origin: ORIGIN,
    };
    let db = schema::initialize(&dir.join("web.db"), instance, |tx| {
        tx.execute_batch(
            "INSERT INTO FW_AuthConfig(id, owner_email) VALUES(1,'owner@example.test');
             INSERT INTO FW_Account(id, email, display_name) VALUES(1,'owner@example.test','Owner');
             INSERT INTO FW_Account(id, email, display_name) VALUES(2,'member@example.test','Member');
             INSERT INTO FW_Account(id, email, display_name) VALUES(3,'other@example.test','Other');
             INSERT INTO FW_InstanceOwner(id, account_id) VALUES(1,1);",
        )
    }).unwrap();
    let env = match environment {
        "UAT" => Environment::Uat,
        "PROD" => Environment::Prod,
        _ => Environment::Dev,
    };
    Harness {
        app: app::build(AppState::new(
            InstanceInfo {
                name: "test".into(),
                environment: env,
                origin: ORIGIN.into(),
                state_dir: dir.clone(),
            },
            db,
        )),
        dir,
    }
}

async fn send_raw(
    app: &axum::Router,
    method: &str,
    path: &str,
    caller: Option<Caller>,
    content_type: Option<&str>,
    body: Vec<u8>,
) -> (StatusCode, Vec<u8>, axum::http::HeaderMap) {
    let mut builder = Request::builder()
        .method(method)
        .uri(path)
        .header("host", "forms.example.test");
    if method != "GET" {
        builder = builder.header("origin", ORIGIN);
        if let Some(content_type) = content_type {
            builder = builder.header("content-type", content_type);
        }
    }
    let mut request = builder.body(Body::from(body)).unwrap();
    if let Some(caller) = caller {
        request.extensions_mut().insert(caller);
    }
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), 32 * 1024 * 1024)
        .await
        .unwrap()
        .to_vec();
    (status, bytes, headers)
}

async fn send(
    app: &axum::Router,
    method: &str,
    path: &str,
    caller: Option<Caller>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let bytes = body
        .map(|value| value.to_string().into_bytes())
        .unwrap_or_default();
    let content_type = if method == "GET" {
        None
    } else {
        Some("application/json")
    };
    let (status, raw, _) = send_raw(app, method, path, caller, content_type, bytes).await;
    let value = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw).unwrap_or(Value::Null)
    };
    (status, value)
}

fn sales_app() -> Value {
    json!({"kind":"app","name":"sales","icon":"chart","models":[{"name":"Core","layer":"CUS"}]})
}

fn sales_table() -> Value {
    json!({"kind":"table","name":"SALES_Thing","app":"sales","model":"Core","layer":"CUS","fields":[{"name":"code","type":"string"}]})
}

fn sales_menu() -> Value {
    json!({"kind":"menu","name":"SALES_MainMenu","app":"sales","model":"Core","layer":"CUS","items":[{"label":"Designer","route":"/designer","icon":"wrench"}]})
}

async fn seed_sales(h: &Harness) {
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
        "PUT",
        "/api/designer/artifacts/table/SALES_Thing",
        Some(owner()),
        Some(sales_table()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = send(
        &h.app,
        "PUT",
        "/api/designer/artifacts/menu/SALES_MainMenu",
        Some(owner()),
        Some(sales_menu()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

async fn export_app(h: &Harness) -> Vec<u8> {
    let (status, bytes, _) = send_raw(
        &h.app,
        "GET",
        "/api/designer/packages/app/sales/export",
        Some(owner()),
        None,
        Vec::new(),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&bytes)
    );
    bytes
}

async fn preview_bytes(h: &Harness, caller: Caller, bytes: Vec<u8>) -> (StatusCode, Value) {
    let (status, raw, _) = send_raw(
        &h.app,
        "POST",
        "/api/designer/packages/import/preview",
        Some(caller),
        Some("application/json"),
        bytes,
    )
    .await;
    let value = serde_json::from_slice(&raw).unwrap_or(Value::Null);
    (status, value)
}

async fn apply(
    h: &Harness,
    caller: Caller,
    preview_id: &str,
    high_risk: bool,
) -> (StatusCode, Value) {
    send(
        &h.app,
        "POST",
        "/api/designer/change-sets/apply",
        Some(caller),
        Some(json!({
            "previewId": preview_id,
            "confirmation": true,
            "confirmHighRisk": high_risk
        })),
    )
    .await
}

fn grant_customize(dir: &std::path::Path, account_id: i64, app: &str) {
    let db = rusqlite::Connection::open(dir.join("web.db")).unwrap();
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS FW_AppAccess (
            account_id INTEGER NOT NULL,
            app TEXT NOT NULL,
            can_open INTEGER NOT NULL,
            can_customize INTEGER NOT NULL,
            PRIMARY KEY (account_id, app)
        )",
    )
    .unwrap();
    db.execute(
        "INSERT OR REPLACE INTO FW_AppAccess(account_id, app, can_open, can_customize) VALUES(?1, ?2, 1, 1)",
        rusqlite::params![account_id, app],
    )
    .unwrap();
}

#[tokio::test]
async fn package_routes_deny_anonymous_and_uncustomized_callers() {
    let h = harness("DEV");
    seed_sales(&h).await;
    let routes = [
        ("GET", "/api/designer/packages/app/sales/export"),
        ("GET", "/api/designer/packages/model/sales/Core/export"),
        ("POST", "/api/designer/packages/models/sales/export"),
        ("POST", "/api/designer/packages/import/preview"),
        ("GET", "/api/system/apps-models"),
        ("PUT", "/api/system/licenses/customer"),
        ("POST", "/api/system/licenses/vendors"),
        ("POST", "/api/system/licenses/import"),
    ];
    for (method, path) in routes {
        let body = if method == "GET" {
            None
        } else {
            Some(
                json!({"mode":"vendor","models":["Core"],"customer":"buyer","vendor":"seller","publicKey":"x"}),
            )
        };
        let (status, _) = send(&h.app, method, path, None, body.clone()).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {path}");
        let (status, _) = send(&h.app, method, path, Some(member()), body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}");
    }
}

#[tokio::test]
async fn customize_on_one_app_cannot_export_another() {
    let h = harness("DEV");
    seed_sales(&h).await;
    send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(json!({"kind":"app","name":"stock","models":[{"name":"Core","layer":"CUS"}]})),
    )
    .await;
    grant_customize(&h.dir, 2, "sales");
    let (status, _, _) = send_raw(
        &h.app,
        "GET",
        "/api/designer/packages/app/sales/export",
        Some(member()),
        None,
        Vec::new(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, _) = send_raw(
        &h.app,
        "GET",
        "/api/designer/packages/app/stock/export",
        Some(member()),
        None,
        Vec::new(),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn self_export_preview_does_not_manufacture_a_manifest_update() {
    let h = harness("DEV");
    seed_sales(&h).await;
    let exported = export_app(&h).await;
    let parsed: Value = serde_json::from_slice(&exported).unwrap();
    assert_eq!(parsed["scope"]["app"], "sales");
    assert!(parsed["artifacts"].as_array().unwrap().iter().any(|item| {
        item["kind"] == "app" && item["name"] == "sales" && item["icon"] == "chart"
    }));
    let (status, preview) = preview_bytes(&h, owner(), exported).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["diff"], json!([]));
    assert_eq!(preview["nextRevision"], preview["baseRevision"]);
    let (status, applied) = apply(&h, owner(), preview["previewId"].as_str().unwrap(), false).await;
    assert_eq!(status, StatusCode::OK, "{applied}");
    assert_eq!(applied["diff"], json!([]));
}

#[tokio::test]
async fn app_package_preview_and_apply_updates_one_artifact() {
    let h = harness("DEV");
    seed_sales(&h).await;
    let exported = export_app(&h).await;
    let mut pkg: Value = serde_json::from_slice(&exported).unwrap();
    for artifact in pkg["artifacts"].as_array_mut().unwrap() {
        if artifact["name"] == "SALES_Thing" {
            artifact["label"] = json!("Imported things");
        }
    }
    pkg.as_object_mut().unwrap().remove("checksum");
    let packed = formalys::meta::package::pack(pkg).unwrap();
    let (status, preview) = preview_bytes(&h, owner(), packed.into_bytes()).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert!(
        preview["diff"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["name"] == "SALES_Thing" && item["op"] == "update")
    );
    let (status, applied) = apply(&h, owner(), preview["previewId"].as_str().unwrap(), false).await;
    assert_eq!(status, StatusCode::OK, "{applied}");
}

#[tokio::test]
async fn malformed_and_tampered_packages_change_nothing() {
    let h = harness("DEV");
    seed_sales(&h).await;
    let before = rusqlite::Connection::open(h.dir.join("web.db"))
        .unwrap()
        .query_row("SELECT count(*) FROM FW_Artifact", [], |row| {
            row.get::<_, i64>(0)
        })
        .unwrap();
    let (status, body) = preview_bytes(&h, owner(), b"not-json".to_vec()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let mut tampered: Value = serde_json::from_slice(&export_app(&h).await).unwrap();
    tampered["frameworkVersion"] = json!("9.9.9");
    let (status, body) = preview_bytes(&h, owner(), tampered.to_string().into_bytes()).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let after = rusqlite::Connection::open(h.dir.join("web.db"))
        .unwrap()
        .query_row("SELECT count(*) FROM FW_Artifact", [], |row| {
            row.get::<_, i64>(0)
        })
        .unwrap();
    assert_eq!(before, after);
}

#[tokio::test]
async fn packages_larger_than_one_megabyte_are_accepted_and_over_twenty_are_rejected() {
    let h = harness("DEV");
    seed_sales(&h).await;
    let mut pkg: Value = serde_json::from_slice(&export_app(&h).await).unwrap();
    pkg["artifacts"][0]["label"] = json!(format!("Sales {}", "x".repeat(1024 * 1024)));
    pkg.as_object_mut().unwrap().remove("checksum");
    let packed = formalys::meta::package::pack(pkg).unwrap();
    assert!(packed.len() > 1024 * 1024);
    let (status, preview) = preview_bytes(&h, owner(), packed.into_bytes()).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let huge = vec![b'x'; 50 * 1024 * 1024 + 1];
    let (status, raw, _) = send_raw(
        &h.app,
        "POST",
        "/api/designer/packages/import/preview",
        Some(owner()),
        Some("application/json"),
        huge,
    )
    .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    let body: Value = serde_json::from_slice(&raw).unwrap();
    assert_eq!(body["error"], "Package is too large (maximum 50 MB)");
}

#[tokio::test]
async fn two_people_cannot_apply_each_others_previews() {
    let h = harness("DEV");
    seed_sales(&h).await;
    grant_customize(&h.dir, 2, "sales");
    grant_customize(&h.dir, 3, "sales");
    let exported = export_app(&h).await;
    let (status, preview) = preview_bytes(&h, member(), exported).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let (status, body) = apply(&h, other(), preview["previewId"].as_str().unwrap(), false).await;
    // Another person's preview looks like a missing one.
    let (missing, expected) = apply(&h, other(), "0000", false).await;
    assert_eq!((status, body), (missing, expected));
    assert_eq!(status, StatusCode::GONE);
    let (status, applied) =
        apply(&h, member(), preview["previewId"].as_str().unwrap(), false).await;
    assert_eq!(status, StatusCode::OK, "{applied}");
}

#[tokio::test]
async fn preview_limit_is_shared_across_import_and_validate() {
    let h = harness("DEV");
    seed_sales(&h).await;
    let exported = export_app(&h).await;
    let (status, first) = preview_bytes(&h, owner(), exported).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    let snapshot = send(&h.app, "GET", "/api/designer/snapshot", Some(owner()), None)
        .await
        .1;
    for _ in 0..3 {
        let (status, _) = send(
            &h.app,
            "POST",
            "/api/designer/change-sets/validate",
            Some(owner()),
            Some(json!({
                "version": 1,
                "baseRevision": snapshot["revision"],
                "source": "designer",
                "operations": [{
                    "op": "upsert",
                    "kind": "table",
                    "name": "SALES_Thing",
                    "artifact": sales_table()
                }]
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
    }
    let (status, _) = apply(&h, owner(), first["previewId"].as_str().unwrap(), false).await;
    assert_eq!(status, StatusCode::GONE);
}

struct FailHook;
impl ApplyHook for FailHook {
    fn apply(
        &self,
        _tx: &Transaction<'_>,
        _before: &Registry,
        _after: &Registry,
    ) -> Result<(), HookRefusal> {
        Err(HookRefusal::from("interrupted".to_string()))
    }
}

#[tokio::test]
async fn interrupted_package_apply_leaves_store_unchanged() {
    let h = harness("DEV");
    seed_sales(&h).await;
    let mut pkg: Value = serde_json::from_slice(&export_app(&h).await).unwrap();
    pkg["artifacts"][1]["label"] = json!("Changed");
    pkg.as_object_mut().unwrap().remove("checksum");
    let packed = formalys::meta::package::pack(pkg).unwrap();
    let (status, preview) = preview_bytes(&h, owner(), packed.into_bytes()).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    store_for(&h.dir).register_hook(Arc::new(FailHook));
    let before = rusqlite::Connection::open(h.dir.join("web.db")).unwrap();
    let artifacts_before: i64 = before
        .query_row("SELECT count(*) FROM FW_Artifact", [], |row| row.get(0))
        .unwrap();
    drop(before);
    let (status, _) = apply(&h, owner(), preview["previewId"].as_str().unwrap(), true).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    let after = rusqlite::Connection::open(h.dir.join("web.db")).unwrap();
    let artifacts_after: i64 = after
        .query_row("SELECT count(*) FROM FW_Artifact", [], |row| row.get(0))
        .unwrap();
    assert_eq!(artifacts_before, artifacts_after);
}

async fn seed_layered(h: &Harness) {
    send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(json!({
            "kind":"app",
            "name":"sample",
            "label":"Production label",
            "models":[
                {"name":"Base","layer":"SYS"},
                {"name":"Custom","layer":"CUS"},
                {"name":"Dev","layer":"DEV"}
            ]
        })),
    )
    .await;
    for artifact in [
        json!({"kind":"table","name":"SAMPLE_Row","app":"sample","model":"Base","layer":"SYS","fields":[{"name":"code","type":"string"}]}),
        json!({"kind":"form","name":"SAMPLE_RowForm","app":"sample","model":"Base","layer":"SYS","table":"SAMPLE_Row","listFields":["code"]}),
        json!({"kind":"tableExtension","name":"SAMPLE_Custom_SAMPLE_Row_Extension","app":"sample","model":"Custom","layer":"CUS","table":"SAMPLE_Row","fields":[{"name":"extra","type":"string"}]}),
        json!({"kind":"enum","name":"SAMPLE_DevEnum","app":"sample","model":"Dev","layer":"DEV","values":[{"name":"Old","value":0}]}),
    ] {
        let kind = artifact["kind"].as_str().unwrap();
        let name = artifact["name"].as_str().unwrap();
        let (status, body) = send(
            &h.app,
            "PUT",
            &format!("/api/designer/artifacts/{kind}/{name}"),
            Some(owner()),
            Some(artifact),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    let db = rusqlite::Connection::open(h.dir.join("web.db")).unwrap();
    db.execute_batch("INSERT INTO SAMPLE_Row(code, extra) VALUES('production', 'customer');")
        .unwrap();
}

#[tokio::test]
async fn vendor_update_keeps_customer_models_and_promotion_replaces_selected_models() {
    let h = harness("DEV");
    seed_layered(&h).await;
    let (status, raw, _) = send_raw(
        &h.app,
        "POST",
        "/api/designer/packages/models/sample/export",
        Some(owner()),
        Some("application/json"),
        json!({"mode":"vendor","models":["Base"]})
            .to_string()
            .into_bytes(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&raw));
    let mut pkg: Value = serde_json::from_slice(&raw).unwrap();
    for artifact in pkg["artifacts"].as_array_mut().unwrap() {
        if artifact["kind"] == "app" {
            artifact["label"] = json!("Vendor label");
        }
        if artifact["name"] == "SAMPLE_Row" {
            artifact["label"] = json!("Updated");
        }
    }
    pkg.as_object_mut().unwrap().remove("checksum");
    let packed = formalys::meta::package::pack(pkg).unwrap();
    let (status, preview) = preview_bytes(&h, owner(), packed.into_bytes()).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let preserved: Vec<_> = preview["preservedModels"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["name"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(preserved, ["Custom", "Dev"]);
    let (status, _) = apply(&h, owner(), preview["previewId"].as_str().unwrap(), true).await;
    assert_eq!(status, StatusCode::OK);
    let snapshot = send(&h.app, "GET", "/api/designer/snapshot", Some(owner()), None)
        .await
        .1;
    let artifacts = snapshot["artifacts"].as_array().unwrap();
    assert!(
        artifacts
            .iter()
            .any(|item| { item["name"] == "SAMPLE_Row" && item["label"] == "Updated" })
    );
    assert!(artifacts.iter().any(|item| {
        item["kind"] == "app" && item["name"] == "sample" && item["label"] == "Production label"
    }));
    assert!(
        artifacts
            .iter()
            .any(|item| item["name"] == "SAMPLE_Custom_SAMPLE_Row_Extension")
    );
    let db = rusqlite::Connection::open(h.dir.join("web.db")).unwrap();
    let extra: String = db
        .query_row("SELECT extra FROM SAMPLE_Row", [], |row| row.get(0))
        .unwrap();
    assert_eq!(extra, "customer");

    let (status, raw, _) = send_raw(
        &h.app,
        "POST",
        "/api/designer/packages/models/sample/export",
        Some(owner()),
        Some("application/json"),
        json!({"mode":"promotion","models":["Base","Custom","Dev"]})
            .to_string()
            .into_bytes(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&raw));
    let mut promo: Value = serde_json::from_slice(&raw).unwrap();
    promo["artifacts"]
        .as_array_mut()
        .unwrap()
        .retain(|item| item["name"] != "SAMPLE_DevEnum");
    promo.as_object_mut().unwrap().remove("checksum");
    let packed = formalys::meta::package::pack(promo).unwrap();
    let (status, preview) = preview_bytes(&h, owner(), packed.into_bytes()).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert!(
        preview["diff"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["name"] == "SAMPLE_DevEnum" && item["op"] == "delete")
    );
    let (status, _) = apply(&h, owner(), preview["previewId"].as_str().unwrap(), true).await;
    assert_eq!(status, StatusCode::OK);
    let snapshot = send(&h.app, "GET", "/api/designer/snapshot", Some(owner()), None)
        .await
        .1;
    assert!(
        !snapshot["artifacts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["name"] == "SAMPLE_DevEnum")
    );
    let extra: String = rusqlite::Connection::open(h.dir.join("web.db"))
        .unwrap()
        .query_row("SELECT extra FROM SAMPLE_Row", [], |row| row.get(0))
        .unwrap();
    assert_eq!(extra, "customer");
}

#[tokio::test]
async fn vendor_export_rejects_cus_and_import_rejects_missing_base() {
    let h = harness("DEV");
    seed_layered(&h).await;
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/designer/packages/models/sample/export",
        Some(owner()),
        Some(json!({"mode":"vendor","models":["Custom"]})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let (status, raw, _) = send_raw(
        &h.app,
        "POST",
        "/api/designer/packages/models/sample/export",
        Some(owner()),
        Some("application/json"),
        json!({"mode":"vendor","models":["Base"]})
            .to_string()
            .into_bytes(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let mut pkg: Value = serde_json::from_slice(&raw).unwrap();
    pkg["artifacts"]
        .as_array_mut()
        .unwrap()
        .retain(|item| item["name"] != "SAMPLE_Row");
    pkg.as_object_mut().unwrap().remove("checksum");
    let packed = formalys::meta::package::pack(pkg).unwrap();
    let (status, preview) = preview_bytes(&h, owner(), packed.into_bytes()).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{preview}");
}

#[tokio::test]
async fn uat_accepts_confirmed_package_import() {
    let h = harness("DEV");
    seed_sales(&h).await;
    let exported = export_app(&h).await;
    let uat = harness("UAT");
    let (status, preview) = preview_bytes(&uat, owner(), exported).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let (status, applied) =
        apply(&uat, owner(), preview["previewId"].as_str().unwrap(), true).await;
    assert_eq!(status, StatusCode::OK, "{applied}");
}

#[tokio::test]
async fn non_owner_cannot_import_executable_changes() {
    let h = harness("DEV");
    seed_sales(&h).await;
    send(
        &h.app,
        "PUT",
        "/api/designer/artifacts/script/SALES_Script",
        Some(owner()),
        Some(json!({"kind":"script","name":"SALES_Script","app":"sales","model":"Core","layer":"CUS","code":"// base"})),
    )
    .await;
    grant_customize(&h.dir, 2, "sales");
    let exported = export_app(&h).await;
    let (status, preview) = preview_bytes(&h, member(), exported.clone()).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let mut pkg: Value = serde_json::from_slice(&exported).unwrap();
    for artifact in pkg["artifacts"].as_array_mut().unwrap() {
        if artifact["name"] == "SALES_Script" {
            artifact["code"] = json!("// imported");
        }
    }
    pkg.as_object_mut().unwrap().remove("checksum");
    let packed = formalys::meta::package::pack(pkg).unwrap();
    let (status, body) = preview_bytes(&h, member(), packed.into_bytes()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
}

#[tokio::test]
async fn multipart_import_preview_reads_the_file_field() {
    let h = harness("DEV");
    seed_sales(&h).await;
    let exported = export_app(&h).await;
    let boundary = "----FormalysPackage";
    let mut body = Vec::new();
    body.extend_from_slice(
        format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"sales.emuapp.json\"\r\nContent-Type: application/json\r\n\r\n")
            .as_bytes(),
    );
    body.extend_from_slice(&exported);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    let (status, raw, _) = send_raw(
        &h.app,
        "POST",
        "/api/designer/packages/import/preview",
        Some(owner()),
        Some(&format!("multipart/form-data; boundary={boundary}")),
        body,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&raw));
}

#[tokio::test]
async fn export_warns_when_the_same_name_exists_in_several_layers() {
    let h = harness("DEV");
    send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(json!({"kind":"app","name":"sales","models":[{"name":"Vendor","layer":"DEV"},{"name":"Custom","layer":"CUS"}]})),
    )
    .await;
    for (model, layer) in [("Vendor", "DEV"), ("Custom", "CUS")] {
        send(
            &h.app,
            "PUT",
            "/api/designer/artifacts/table/SALES_Customer",
            Some(owner()),
            Some(json!({"kind":"table","name":"SALES_Customer","app":"sales","model":model,"layer":layer,"fields":[{"name":"name","type":"string"}]})),
        )
        .await;
    }
    let (status, _, headers) = send_raw(
        &h.app,
        "GET",
        "/api/designer/packages/app/sales/export",
        Some(owner()),
        None,
        Vec::new(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let warning = headers
        .get("x-formalys-package-warning")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    assert!(warning.contains("SALES_Customer"), "{warning}");
}

#[tokio::test]
async fn stale_preview_is_rejected_after_a_concurrent_change() {
    let h = harness("DEV");
    seed_layered(&h).await;
    let (status, raw, _) = send_raw(
        &h.app,
        "POST",
        "/api/designer/packages/models/sample/export",
        Some(owner()),
        Some("application/json"),
        json!({"mode":"vendor","models":["Base"]})
            .to_string()
            .into_bytes(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, preview) = preview_bytes(&h, owner(), raw).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    send(
        &h.app,
        "PUT",
        "/api/designer/artifacts/table/SAMPLE_Row",
        Some(owner()),
        Some(json!({"kind":"table","name":"SAMPLE_Row","app":"sample","model":"Base","layer":"SYS","label":"Concurrent","fields":[{"name":"code","type":"string"}]})),
    )
    .await;
    let (status, _) = apply(&h, owner(), preview["previewId"].as_str().unwrap(), true).await;
    assert_eq!(status, StatusCode::CONFLICT);
}

fn repack(mut package: Value) -> Vec<u8> {
    package.as_object_mut().unwrap().remove("checksum");
    formalys::meta::package::pack(package).unwrap().into_bytes()
}

fn role() -> Value {
    json!({"kind":"role","name":"SALES_Role","app":"sales","model":"Core","layer":"CUS","duties":[],"privileges":[]})
}

fn exec(dir: &std::path::Path, sql: &str) {
    rusqlite::Connection::open(dir.join("web.db"))
        .unwrap()
        .execute_batch(sql)
        .unwrap();
}

fn count(dir: &std::path::Path, sql: &str) -> i64 {
    rusqlite::Connection::open(dir.join("web.db"))
        .unwrap()
        .query_row(sql, [], |row| row.get(0))
        .unwrap()
}

/// The app export of a DEV instance with `extra` added to its artifacts.
async fn sales_package_with(extra: Value) -> Vec<u8> {
    let h = harness("DEV");
    seed_sales(&h).await;
    let mut pkg: Value = serde_json::from_slice(&export_app(&h).await).unwrap();
    pkg["artifacts"].as_array_mut().unwrap().push(extra);
    repack(pkg)
}

#[tokio::test]
async fn a_request_body_cannot_claim_to_be_a_package() {
    for environment in ["UAT", "PROD"] {
        let h = harness(environment);
        let (status, preview) = preview_bytes(&h, owner(), sales_package_with(role()).await).await;
        assert_eq!(status, StatusCode::OK, "{preview}");
        let (status, applied) =
            apply(&h, owner(), preview["previewId"].as_str().unwrap(), true).await;
        assert_eq!(status, StatusCode::OK, "{applied}");
        for source in ["package", "designer"] {
            let snapshot = send(&h.app, "GET", "/api/designer/snapshot", Some(owner()), None)
                .await
                .1;
            let (status, body) = send(
                &h.app,
                "POST",
                "/api/designer/change-sets/validate",
                Some(owner()),
                Some(json!({
                    "version": 1,
                    "baseRevision": snapshot["revision"],
                    "source": source,
                    "operations": [{"op":"delete","kind":"menu","name":"SALES_MainMenu"}]
                })),
            )
            .await;
            assert_eq!(
                status,
                StatusCode::FORBIDDEN,
                "{environment} {source} {body}"
            );
        }
    }
}

#[tokio::test]
async fn security_artifacts_are_high_risk_and_for_the_master_admin_only() {
    let h = harness("DEV");
    seed_sales(&h).await;
    grant_customize(&h.dir, 2, "sales");
    let package = sales_package_with(role()).await;
    let (status, body) = preview_bytes(&h, member(), package.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, preview) = preview_bytes(&h, owner(), package).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let item = preview["diff"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == "SALES_Role")
        .unwrap();
    assert_eq!(item["highRisk"], true);
    let id = preview["previewId"].as_str().unwrap();
    let (status, _) = apply(&h, owner(), id, false).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, applied) = apply(&h, owner(), id, true).await;
    assert_eq!(status, StatusCode::OK, "{applied}");
    let audited = "SELECT count(*) FROM FW_PackageAudit WHERE action='metadata.import' AND app='sales' AND length(checksum)=64";
    assert_eq!(count(&h.dir, audited), 1);
    let source = "SELECT count(*) FROM FW_ChangeSetAudit WHERE source='package'";
    assert_eq!(count(&h.dir, source), 1);
}

#[tokio::test]
async fn revoked_rights_end_a_waiting_preview() {
    let h = harness("DEV");
    seed_sales(&h).await;
    grant_customize(&h.dir, 2, "sales");
    let mut pkg: Value = serde_json::from_slice(&export_app(&h).await).unwrap();
    for artifact in pkg["artifacts"].as_array_mut().unwrap() {
        if artifact["name"] == "SALES_Thing" {
            artifact["label"] = json!("Changed");
        }
    }
    let package = repack(pkg);
    let (status, preview) = preview_bytes(&h, member(), package.clone()).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let id = preview["previewId"].as_str().unwrap();
    exec(&h.dir, "DELETE FROM FW_AppAccess WHERE account_id=2");
    let (status, _) = apply(&h, member(), id, true).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Revoked between the checks and the write.
    grant_customize(&h.dir, 2, "sales");
    let (status, preview) = preview_bytes(&h, member(), package).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    formalys::auth::recheck::seam::set(&h.dir, |point, db| {
        if point == "designer" {
            db.execute("DELETE FROM FW_AppAccess WHERE account_id=2", [])
                .unwrap();
        }
    });
    let (status, _) = apply(&h, member(), preview["previewId"].as_str().unwrap(), true).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let changed = "SELECT count(*) FROM FW_Artifact WHERE json LIKE '%Changed%'";
    assert_eq!(count(&h.dir, changed), 0);
}

#[tokio::test]
async fn hidden_and_missing_apps_give_the_same_package_answer() {
    let h = harness("DEV");
    seed_sales(&h).await;
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(json!({"kind":"app","name":"secret","models":[{"name":"Core","layer":"CUS"}]})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    grant_customize(&h.dir, 2, "sales");
    for path in ["app/{app}/export", "model/{app}/Core/export"] {
        let ask = async |app: &str| {
            let path = format!("/api/designer/packages/{path}").replace("{app}", app);
            send(&h.app, "GET", &path, Some(member()), None).await
        };
        assert_eq!(ask("secret").await, ask("nothing").await);
    }
    // A dependency of a table in the caller's own package.
    let mut answers = Vec::new();
    for target in ["SECRET_Row", "NOTHING_Row"] {
        if target == "SECRET_Row" {
            let (status, body) = send(
                &h.app,
                "PUT",
                "/api/designer/artifacts/table/SECRET_Row",
                Some(owner()),
                Some(json!({"kind":"table","name":"SECRET_Row","app":"secret","model":"Core","layer":"CUS","fields":[{"name":"code","type":"string"}]})),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{body}");
        }
        let mut pkg: Value = serde_json::from_slice(&export_app(&h).await).unwrap();
        for artifact in pkg["artifacts"].as_array_mut().unwrap() {
            if artifact["name"] == "SALES_Thing" {
                artifact["fields"] = json!([{"name":"ref","type":"reference","reference":target}]);
            }
        }
        let (status, body) = preview_bytes(&h, member(), repack(pkg)).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        let text = body.to_string().replace(target, "TARGET");
        assert!(!text.contains("secret"), "{text}");
        answers.push((
            body["registryErrors"].to_string().replace(target, "TARGET"),
            body["diagnostics"].clone(),
        ));
    }
    assert_eq!(answers[0], answers[1]);
}

#[tokio::test]
async fn layered_artifacts_move_and_delete_by_model() {
    let h = harness("DEV");
    let (status, _) = send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(json!({"kind":"app","name":"sales","models":[{"name":"Vendor","layer":"DEV"},{"name":"Custom","layer":"CUS"}]})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    for (model, layer, label) in [("Vendor", "DEV", "Base"), ("Custom", "CUS", "Override")] {
        let (status, body) = send(
            &h.app,
            "PUT",
            "/api/designer/artifacts/menu/SALES_MainMenu",
            Some(owner()),
            Some(json!({"kind":"menu","name":"SALES_MainMenu","app":"sales","model":model,"layer":layer,"label":label,"items":[]})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    let export = async |models: Value| {
        let (status, raw, _) = send_raw(
            &h.app,
            "POST",
            "/api/designer/packages/models/sales/export",
            Some(owner()),
            Some("application/json"),
            json!({"mode":"promotion","models":models})
                .to_string()
                .into_bytes(),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&raw));
        serde_json::from_slice::<Value>(&raw).unwrap()
    };
    // Both layers travel together, and an update of one keeps the other.
    for package in [
        export(json!(["Vendor", "Custom"])).await,
        export(json!(["Vendor"])).await,
    ] {
        let (status, preview) = preview_bytes(&h, owner(), repack(package)).await;
        assert_eq!(status, StatusCode::OK, "{preview}");
        assert_eq!(preview["diff"], json!([]));
    }
    // The override is removed by its model. The base stays.
    let mut package = export(json!(["Custom"])).await;
    package["artifacts"]
        .as_array_mut()
        .unwrap()
        .retain(|item| item["kind"] == "app");
    let (status, preview) = preview_bytes(&h, owner(), repack(package)).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let (status, applied) = apply(&h, owner(), preview["previewId"].as_str().unwrap(), true).await;
    assert_eq!(status, StatusCode::OK, "{applied}");
    assert_eq!(
        count(
            &h.dir,
            "SELECT count(*) FROM FW_Artifact WHERE name='SALES_MainMenu' AND model='Vendor'"
        ),
        1
    );
    assert_eq!(
        count(
            &h.dir,
            "SELECT count(*) FROM FW_Artifact WHERE name='SALES_MainMenu'"
        ),
        1
    );
}

/// Written by the pinned Emu code (767906e, createMetadataPackage) with
/// synthetic data: decimals, Unicode and numeric-looking keys.
const EMU_UNICODE: &[u8] = include_bytes!("fixtures/emu/unicode.json");

#[tokio::test]
async fn an_emu_export_with_decimals_unicode_and_numeric_keys_imports_unchanged() {
    let h = harness("DEV");
    let (status, preview) = preview_bytes(&h, owner(), EMU_UNICODE.to_vec()).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let (status, applied) = apply(&h, owner(), preview["previewId"].as_str().unwrap(), true).await;
    assert_eq!(status, StatusCode::OK, "{applied}");
    let exported: Value = serde_json::from_slice(&export_app(&h).await).unwrap();
    let source: Value = serde_json::from_slice(EMU_UNICODE).unwrap();
    for artifact in source["artifacts"].as_array().unwrap() {
        assert!(
            exported["artifacts"].as_array().unwrap().contains(artifact),
            "{}",
            artifact["name"]
        );
    }
}

#[tokio::test]
async fn model_export_refuses_unknown_and_system_targets() {
    let h = harness("DEV");
    seed_sales(&h).await;
    for (path, expected) in [
        ("model/sales/Nothing/export", StatusCode::NOT_FOUND),
        ("model/nothing/Core/export", StatusCode::NOT_FOUND),
        ("app/nothing/export", StatusCode::NOT_FOUND),
        ("app/system/export", StatusCode::BAD_REQUEST),
        ("model/system/Core/export", StatusCode::BAD_REQUEST),
    ] {
        let path = format!("/api/designer/packages/{path}");
        let (status, body) = send(&h.app, "GET", &path, Some(owner()), None).await;
        assert_eq!(status, expected, "{path} {body}");
    }
}

#[tokio::test]
async fn a_package_cannot_name_an_app_the_caller_cannot_customize() {
    let h = harness("DEV");
    seed_sales(&h).await;
    send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(json!({"kind":"app","name":"stock","models":[{"name":"Core","layer":"CUS"}]})),
    )
    .await;
    grant_customize(&h.dir, 2, "stock");
    let existing = preview_bytes(&h, member(), export_app(&h).await).await;
    let mut pkg: Value = serde_json::from_slice(&export_app(&h).await).unwrap();
    pkg["scope"]["app"] = json!("nothing");
    let missing = preview_bytes(&h, member(), repack(pkg)).await;
    assert_eq!(existing.0, StatusCode::FORBIDDEN);
    assert_eq!(existing, missing);
}

#[tokio::test]
async fn a_foreign_app_manifest_in_a_package_reveals_nothing() {
    let h = harness("DEV");
    seed_sales(&h).await;
    send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(json!({"kind":"app","name":"secret","models":[{"name":"Core","layer":"CUS"}]})),
    )
    .await;
    grant_customize(&h.dir, 2, "sales");
    let mut answers = Vec::new();
    for name in ["secret", "nothing"] {
        let mut pkg: Value = serde_json::from_slice(&export_app(&h).await).unwrap();
        pkg["artifacts"]
            .as_array_mut()
            .unwrap()
            .push(json!({"kind":"app","name":name}));
        let (status, body) = preview_bytes(&h, member(), repack(pkg)).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        answers.push(body);
    }
    assert_eq!(answers[0], answers[1]);
}

fn versioned_app(core: Option<&str>) -> Value {
    let mut app = sales_app();
    if let Some(version) = core {
        app["models"][0]["version"] = json!(version);
    }
    app
}

async fn put_app(h: &Harness, app: Value) -> (StatusCode, Value) {
    let name = app["name"].as_str().unwrap();
    let path = format!("/api/designer/artifacts/app/{name}");
    send(&h.app, "PUT", &path, Some(owner()), Some(app.clone())).await
}

async fn installed(h: &Harness, name: &str) -> Value {
    let (status, body) = send(
        &h.app,
        "GET",
        "/api/system/apps-models",
        Some(owner()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["apps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|app| app["name"] == name)
        .cloned()
        .unwrap_or(Value::Null)
}

async fn export_scope(h: &Harness, scope: &str) -> Vec<u8> {
    let (method, path, body) = match scope {
        "app" => ("GET", "/api/designer/packages/app/sales/export", None),
        "model" => (
            "GET",
            "/api/designer/packages/model/sales/Core/export",
            None,
        ),
        _ => (
            "POST",
            "/api/designer/packages/models/sales/export",
            Some(json!({"mode":"promotion","models":["Core"]})),
        ),
    };
    let (status, bytes, _) = send_raw(
        &h.app,
        method,
        path,
        Some(owner()),
        body.as_ref().map(|_| "application/json"),
        body.map(|body| body.to_string().into_bytes())
            .unwrap_or_default(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{scope}");
    bytes
}

async fn confirm(h: &Harness, preview: &Value, extra: Value) -> (StatusCode, Value) {
    let mut body = json!({
        "previewId": preview["previewId"],
        "confirmation": true,
        "confirmHighRisk": true,
    });
    for (key, value) in extra.as_object().unwrap() {
        body[key] = value.clone();
    }
    send(
        &h.app,
        "POST",
        "/api/designer/change-sets/apply",
        Some(owner()),
        Some(body),
    )
    .await
}

#[tokio::test]
async fn an_older_package_is_named_and_needs_its_own_confirmation() {
    for scope in ["app", "model", "models"] {
        let h = harness("DEV");
        seed_sales(&h).await;
        let (status, body) = put_app(&h, versioned_app(Some("1.0.0-rc.2"))).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let package = export_scope(&h, scope).await;
        put_app(&h, versioned_app(Some("1.0.0"))).await;

        let (status, preview) = preview_bytes(&h, owner(), package).await;
        assert_eq!(status, StatusCode::OK, "{scope} {preview}");
        assert_eq!(
            preview["package"]["versions"],
            json!([{"model":"Core","layer":"CUS","installed":"1.0.0","incoming":"1.0.0-rc.2","older":true}]),
            "{scope}"
        );
        let before = installed(&h, "sales").await;
        for extra in [json!({}), json!({"confirmOlderVersion": false})] {
            let (status, body) = confirm(&h, &preview, extra).await;
            assert_eq!(status, StatusCode::CONFLICT, "{scope} {body}");
            assert_eq!(body["code"], "older_version_unconfirmed", "{scope} {body}");
        }
        assert_eq!(installed(&h, "sales").await["version"], before["version"]);
        let (status, body) = confirm(&h, &preview, json!({"confirmOlderVersion": true})).await;
        assert_eq!(status, StatusCode::OK, "{scope} {body}");
        assert_eq!(installed(&h, "sales").await["version"], "1.0.0-rc.2");
    }
}

#[tokio::test]
async fn packages_that_are_not_older_need_no_further_confirmation() {
    for (here, there) in [
        (Some("1.2.0"), Some("1.10.0")),
        (Some("1.2.0"), Some("1.2.0")),
        (None, Some("1.0.0")),
        (Some("1.0.0"), None),
        (None, None),
    ] {
        let source = harness("DEV");
        seed_sales(&source).await;
        put_app(&source, versioned_app(there)).await;
        let package = export_scope(&source, "app").await;
        let h = harness("DEV");
        seed_sales(&h).await;
        put_app(&h, versioned_app(here)).await;
        let (status, preview) = preview_bytes(&h, owner(), package).await;
        assert_eq!(status, StatusCode::OK, "{preview}");
        assert_eq!(
            preview["package"]["versions"],
            json!([{"model":"Core","layer":"CUS","installed":here,"incoming":there,"older":false}])
        );
        let (status, body) = confirm(&h, &preview, json!({})).await;
        assert_eq!(status, StatusCode::OK, "{here:?} {there:?} {body}");
        assert_eq!(installed(&h, "sales").await["version"], json!(there));
    }
}

#[tokio::test]
async fn the_version_is_compared_with_the_workspace_at_confirmation() {
    let h = harness("DEV");
    seed_sales(&h).await;
    put_app(&h, versioned_app(Some("1.0.0"))).await;
    let package = export_scope(&h, "app").await;
    let (status, preview) = preview_bytes(&h, owner(), package).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["package"]["versions"][0]["older"], false);
    put_app(&h, versioned_app(Some("2.0.0"))).await;
    let (status, body) = confirm(&h, &preview, json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "stale_revision", "{body}");
    assert_eq!(installed(&h, "sales").await["version"], "2.0.0");
}

#[tokio::test]
async fn the_app_shows_its_base_version_and_each_layer_its_own() {
    let h = harness("DEV");
    seed_layered(&h).await;
    let manifest = |base: &str| {
        json!({"kind":"app","name":"sample","label":"Production label","models":[
            {"name":"Custom","layer":"CUS","version":"0.3.0"},
            {"name":"Base","layer":"SYS","version":base},
            {"name":"Dev","layer":"DEV"}
        ]})
    };
    let (status, body) = put_app(&h, manifest("1.4.0")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let app = installed(&h, "sample").await;
    assert_eq!(app["version"], "1.4.0");
    let versions = |app: &Value| {
        app["models"]
            .as_array()
            .unwrap()
            .iter()
            .map(|model| (model["name"].clone(), model["version"].clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        versions(&app),
        [
            (json!("Custom"), json!("0.3.0")),
            (json!("Base"), json!("1.4.0")),
            (json!("Dev"), Value::Null)
        ]
    );

    // A vendor update of the base keeps the version of the layer on top.
    let vendor = harness("DEV");
    seed_layered(&vendor).await;
    put_app(&vendor, manifest("1.5.0")).await;
    let (status, package, _) = send_raw(
        &vendor.app,
        "POST",
        "/api/designer/packages/models/sample/export",
        Some(owner()),
        Some("application/json"),
        json!({"mode":"vendor","models":["Base"]})
            .to_string()
            .into_bytes(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, preview) = preview_bytes(&h, owner(), package).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(
        preview["package"]["versions"],
        json!([{"model":"Base","layer":"SYS","installed":"1.4.0","incoming":"1.5.0","older":false}])
    );
    let (status, body) = confirm(&h, &preview, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let app = installed(&h, "sample").await;
    assert_eq!(app["version"], "1.5.0");
    assert_eq!(versions(&app)[0].1, "0.3.0");
}

#[tokio::test]
async fn a_badly_written_version_is_refused_everywhere() {
    let h = harness("DEV");
    seed_sales(&h).await;
    let (status, body) = put_app(&h, versioned_app(Some("v1.0.0"))).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["diagnostics"][0]["code"], "invalid_version", "{body}");
    let snapshot = send(&h.app, "GET", "/api/designer/snapshot", Some(owner()), None)
        .await
        .1;
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/designer/change-sets/validate",
        Some(owner()),
        Some(json!({
            "version": 1,
            "baseRevision": snapshot["revision"],
            "source": "designer",
            "operations": [{"op":"upsert","kind":"app","name":"sales","artifact":versioned_app(Some("1.0"))}]
        })),
    )
    .await;
    assert_eq!(
        body["diagnostics"][0]["code"], "invalid_version",
        "{status} {body}"
    );
    for scope in ["app", "models"] {
        let mut package: Value = serde_json::from_slice(&export_scope(&h, scope).await).unwrap();
        for artifact in package["artifacts"].as_array_mut().unwrap() {
            if artifact["kind"] == "app" {
                artifact["models"][0]["version"] = json!("1.0.0+build");
            }
        }
        if scope == "models" {
            package["scope"]["models"][0]["version"] = json!("1.0.0+build");
        }
        let (status, body) = preview_bytes(&h, owner(), repack(package)).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{scope} {body}");
        assert!(
            body.to_string().contains("MAJOR.MINOR.PATCH"),
            "{scope} {body}"
        );
    }
    assert_eq!(installed(&h, "sales").await["version"], Value::Null);
}

#[tokio::test]
async fn a_version_stored_before_versions_were_checked_still_loads() {
    let h = harness("DEV");
    seed_sales(&h).await;
    for stored in ["\"2026 spring\"", "7"] {
        exec(
            &h.dir,
            &format!(
                "UPDATE FW_Artifact SET json = json_set(json, '$.models[0].version', json('{stored}')) WHERE kind='app' AND name='sales';"
            ),
        );
        let (status, body) =
            send(&h.app, "POST", "/api/designer/reload", Some(owner()), None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let app = installed(&h, "sales").await;
        assert_eq!(app["name"], "sales", "{stored}");
        assert_eq!(app["version"], Value::Null, "{stored}");
        assert_eq!(app["models"][0]["version"], Value::Null, "{stored}");
    }
}

/// `sales` with a second model, and a version stored on `Core` as 1.12.1 allowed.
async fn sales_with_a_stored_note(h: &Harness) {
    seed_sales(h).await;
    let mut app = sales_app();
    app["models"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name":"Extra","layer":"DEV"}));
    let (status, body) = put_app(h, app).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    exec(
        &h.dir,
        "UPDATE FW_Artifact SET json = json_set(json, '$.models[0].version', '2026 spring') WHERE kind='app' AND name='sales';",
    );
    let (status, body) = send(&h.app, "POST", "/api/designer/reload", Some(owner()), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

fn stored_note(h: &Harness) -> i64 {
    count(
        &h.dir,
        "SELECT count(*) FROM FW_Artifact WHERE kind='app' AND name='sales' AND json LIKE '%2026 spring%'",
    )
}

async fn check_app(h: &Harness, app: Value) -> (StatusCode, Value) {
    let snapshot = send(&h.app, "GET", "/api/designer/snapshot", Some(owner()), None)
        .await
        .1;
    send(
        &h.app,
        "POST",
        "/api/designer/change-sets/validate",
        Some(owner()),
        Some(json!({
            "version": 1,
            "baseRevision": snapshot["revision"],
            "source": "designer",
            "operations": [{"op":"upsert","kind":"app","name":"sales","artifact":app}]
        })),
    )
    .await
}

#[tokio::test]
async fn a_stored_version_that_is_not_one_does_not_block_other_changes() {
    let h = harness("DEV");
    sales_with_a_stored_note(&h).await;
    let stored = |label: &str, version: &str| {
        json!({"kind":"app","name":"sales","label":label,"icon":"chart","models":[
            {"name":"Core","layer":"CUS","version":version},
            {"name":"Extra","layer":"DEV","version":"1.0.0"}
        ]})
    };

    // Another edit of the app leaves it as it is; editing it is checked.
    let (status, body) = put_app(&h, stored("By artifact", "2026 spring")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = check_app(&h, stored("By change set", "2026 spring")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = confirm(&h, &body, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(stored_note(&h), 1);
    for (status, body) in [
        put_app(&h, stored("Sales", "2026 summer")).await,
        check_app(&h, stored("Sales", "2026 summer")).await,
    ] {
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert_eq!(body["diagnostics"][0]["code"], "invalid_version", "{body}");
    }

    // A package for another model of the app.
    let source = harness("DEV");
    let (status, body) = put_app(
        &source,
        json!({"kind":"app","name":"sales","icon":"chart","models":[{"name":"Extra","layer":"DEV","version":"1.1.0"}]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, package, _) = send_raw(
        &source.app,
        "POST",
        "/api/designer/packages/models/sales/export",
        Some(owner()),
        Some("application/json"),
        json!({"mode":"promotion","models":["Extra"]})
            .to_string()
            .into_bytes(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, preview) = preview_bytes(&h, owner(), package).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let (status, body) = confirm(&h, &preview, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(stored_note(&h), 1);
}

#[tokio::test]
async fn a_stored_version_that_is_not_one_is_not_exported_and_not_accepted_back() {
    let h = harness("DEV");
    sales_with_a_stored_note(&h).await;
    for scope in ["app", "model", "models"] {
        let package = export_scope(&h, scope).await;
        assert!(
            !String::from_utf8_lossy(&package).contains("2026 spring"),
            "{scope}"
        );
        let (status, preview) = preview_bytes(&h, owner(), package).await;
        assert_eq!(status, StatusCode::OK, "{scope} {preview}");
    }
    // A package that brings it is checked, although it equals what is stored.
    let mut package: Value = serde_json::from_slice(&export_app(&h).await).unwrap();
    for artifact in package["artifacts"].as_array_mut().unwrap() {
        if artifact["kind"] == "app" {
            artifact["models"][0]["version"] = json!("2026 spring");
        }
    }
    let (status, body) = preview_bytes(&h, owner(), repack(package)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(body.to_string().contains("MAJOR.MINOR.PATCH"), "{body}");
}
