//! Package export/import, promotion, vendor updates and route denials.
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
    let db = schema::initialize(&dir.join("web.db"), instance, |_| Ok(())).unwrap();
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
    let huge = vec![b'x'; 20 * 1024 * 1024 + 1];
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
    assert_eq!(body["error"], "Package is too large (maximum 20 MB)");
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
    let (status, _) = apply(&h, other(), preview["previewId"].as_str().unwrap(), false).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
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
    ) -> Result<(), String> {
        Err("interrupted".into())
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
    db.execute_batch(
        "CREATE TABLE SAMPLE_Row (id INTEGER PRIMARY KEY, code TEXT, extra TEXT);
         INSERT INTO SAMPLE_Row(code, extra) VALUES('production', 'customer');",
    )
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
