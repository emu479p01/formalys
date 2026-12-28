//! Vendor licence install, refusal reasons and inventory.
use axum::body::Body;
use axum::http::{Request, StatusCode};
use formalys::access::Environment;
use formalys::auth::Caller;
use formalys::http::{app, state::*};
use formalys::schema;
use serde_json::{Value, json};
use std::process::Command;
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

struct Harness {
    dir: std::path::PathBuf,
    app: axum::Router,
}

impl Drop for Harness {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn harness() -> Harness {
    let dir = std::env::temp_dir().join(format!("formalys-lic-{:032x}", getrandom::u64().unwrap()));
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
            "INSERT INTO FW_AuthConfig(id, owner_email) VALUES(1,'owner@example.test');
             INSERT INTO FW_Account(id, email, display_name) VALUES(1,'owner@example.test','Owner');
             INSERT INTO FW_Account(id, email, display_name) VALUES(2,'member@example.test','Member');
             INSERT INTO FW_Account(id, email, display_name) VALUES(3,'other@example.test','Other');
             INSERT INTO FW_InstanceOwner(id, account_id) VALUES(1,1);",
        )
    },
    )
    .unwrap();
    Harness {
        app: app::build(AppState::new(
            InstanceInfo {
                name: "test".into(),
                environment: Environment::Dev,
                origin: ORIGIN.into(),
                state_dir: dir.clone(),
            },
            db,
        )),
        dir,
    }
}

async fn send(
    app: &axum::Router,
    method: &str,
    path: &str,
    caller: Option<Caller>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder()
        .method(method)
        .uri(path)
        .header("host", "forms.example.test");
    if method != "GET" {
        builder = builder
            .header("origin", ORIGIN)
            .header("content-type", "application/json");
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
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, value)
}

fn node_sign(payload: &Value) -> (String, Value) {
    let dir = std::env::temp_dir().join(format!(
        "formalys-lic-key-{:032x}",
        getrandom::u64().unwrap()
    ));
    std::fs::create_dir(&dir).unwrap();
    let payload_path = dir.join("payload.json");
    std::fs::write(&payload_path, payload.to_string()).unwrap();
    let script = r#"
const { generateKeyPairSync, sign } = require('crypto');
const fs = require('fs');
const payload = JSON.parse(fs.readFileSync(process.argv[1], 'utf8'));
if (payload.expiresAt === 'soon') payload.expiresAt = new Date(Date.now() + 4000).toISOString();
const pair = generateKeyPairSync('ed25519');
const bytes = Buffer.from(JSON.stringify(Object.fromEntries(Object.entries(payload).sort(([a],[b]) => a.localeCompare(b)))));
const signature = sign(null, bytes, pair.privateKey).toString('base64');
const publicKey = pair.publicKey.export({ type: 'spki', format: 'pem' }).toString();
process.stdout.write(JSON.stringify({ publicKey, signed: { payload, signature } }));
"#;
    let output = Command::new("node")
        .arg("-e")
        .arg(script)
        .arg(&payload_path)
        .output()
        .expect("node");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    let _ = std::fs::remove_dir_all(dir);
    (
        value["publicKey"].as_str().unwrap().to_string(),
        value["signed"].clone(),
    )
}

async fn seed_licensed(h: &Harness) {
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(json!({
            "kind":"app",
            "name":"licensed",
            "models":[{"name":"Addon","layer":"ISV","license":{"vendor":"seller"}}]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = send(
        &h.app,
        "PUT",
        "/api/designer/artifacts/table/LICENSED_Row",
        Some(owner()),
        Some(json!({"kind":"table","name":"LICENSED_Row","app":"licensed","model":"Addon","layer":"ISV","fields":[{"name":"name","type":"string"}]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn licence_admin_is_owner_only_and_inventory_lists_models() {
    let h = harness();
    seed_licensed(&h).await;
    let (status, _) = send(&h.app, "GET", "/api/system/apps-models", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = send(
        &h.app,
        "GET",
        "/api/system/apps-models",
        Some(member()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, body) = send(
        &h.app,
        "GET",
        "/api/system/apps-models",
        Some(owner()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["identity"]["installationId"].as_str().unwrap().len() > 8);
    let app = body["apps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == "licensed")
        .unwrap();
    assert_eq!(app["models"][0]["licenseStatus"]["status"], "missing");
    assert_eq!(app["models"][0]["licenseStatus"]["blocked"], true);
    assert!(!app["readOnlyReasons"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn licence_import_rejects_tampering_wrong_customer_and_expiry() {
    let h = harness();
    seed_licensed(&h).await;
    let (status, overview) = send(
        &h.app,
        "GET",
        "/api/system/apps-models",
        Some(owner()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{overview}");
    let installation = overview["identity"]["installationId"]
        .as_str()
        .unwrap()
        .to_string();
    let payload = json!({
        "version": 1,
        "vendor": "seller",
        "customer": "buyer",
        "installationId": installation,
        "app": "licensed",
        "model": "Addon",
        "sequence": 1,
        "notBefore": "2020-01-01T00:00:00.000Z",
        "expiresAt": "2099-01-01T00:00:00.000Z"
    });
    let (public_key, signed) = node_sign(&payload);
    let (status, body) = send(
        &h.app,
        "PUT",
        "/api/system/licenses/customer",
        Some(owner()),
        Some(json!({"customer":"buyer"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/system/licenses/vendors",
        Some(owner()),
        Some(json!({"vendor":"seller","publicKey": public_key})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let mut tampered = signed.clone();
    tampered["payload"]["sequence"] = json!(4);
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/system/licenses/import",
        Some(owner()),
        Some(tampered),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(
        body["error"]
            .as_str()
            .unwrap()
            .to_lowercase()
            .contains("signature")
    );

    for change in [
        json!({"installationId":"other"}),
        json!({"customer":"other"}),
        json!({"model":"Other"}),
        json!({"vendor":"other"}),
        json!({"expiresAt":"2021-01-01T00:00:00Z"}),
    ] {
        let mut next = payload.clone();
        for (key, value) in change.as_object().unwrap() {
            next[key] = value.clone();
        }
        let (_, resigned) = node_sign(&next);
        let (status, body) = send(
            &h.app,
            "POST",
            "/api/system/licenses/import",
            Some(owner()),
            Some(resigned),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{change} {body}");
    }

    let (status, body) = send(
        &h.app,
        "POST",
        "/api/system/licenses/import",
        Some(owner()),
        Some(signed.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, overview) = send(
        &h.app,
        "GET",
        "/api/system/apps-models",
        Some(owner()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{overview}");
    let app = overview["apps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == "licensed")
        .unwrap();
    assert_eq!(app["models"][0]["licenseStatus"]["status"], "active");
    assert_eq!(app["readOnlyReasons"], json!([]));

    let (status, body) = send(
        &h.app,
        "POST",
        "/api/system/licenses/import",
        Some(owner()),
        Some(signed),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(body["error"].as_str().unwrap().contains("sequence"));
}

#[tokio::test]
async fn packages_do_not_transfer_licences_or_installation_identity() {
    let h = harness();
    seed_licensed(&h).await;
    let (status, overview) = send(
        &h.app,
        "GET",
        "/api/system/apps-models",
        Some(owner()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let installation = overview["identity"]["installationId"].as_str().unwrap();
    let request = Request::get("/api/designer/packages/app/licensed/export")
        .header("host", "forms.example.test")
        .body(Body::empty())
        .unwrap();
    let mut request = request;
    request.extensions_mut().insert(owner());
    let response = h.app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let text = String::from_utf8(bytes.to_vec()).unwrap();
    assert!(!text.contains(installation));
    assert!(!text.contains("FW_ModelLicense"));
}

#[tokio::test]
async fn missing_licence_does_not_delete_stored_metadata() {
    let h = harness();
    seed_licensed(&h).await;
    let count: i64 = rusqlite::Connection::open(h.dir.join("web.db"))
        .unwrap()
        .query_row(
            "SELECT count(*) FROM FW_Artifact WHERE name = 'LICENSED_Row'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 1);
    let (status, overview) = send(
        &h.app,
        "GET",
        "/api/system/apps-models",
        Some(owner()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{overview}");
    let count_after: i64 = rusqlite::Connection::open(h.dir.join("web.db"))
        .unwrap()
        .query_row(
            "SELECT count(*) FROM FW_Artifact WHERE name = 'LICENSED_Row'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count_after, 1);
}

#[test]
fn licence_bytes_sort_payload_keys() {
    let payload = json!({
        "version": 1,
        "vendor": "seller",
        "customer": "buyer",
        "installationId": "abc",
        "app": "licensed",
        "model": "Addon",
        "notBefore": "2020-01-01T00:00:00Z",
        "expiresAt": "2099-01-01T00:00:00Z",
        "sequence": 1
    });
    let bytes = formalys::meta::license::license_bytes(&payload).unwrap();
    let text = String::from_utf8(bytes).unwrap();
    assert!(text.starts_with("{\"app\":"));
    assert!(formalys::meta::license::parse_utc_ms("2020-01-01T00:00:00.000Z").is_some());
    assert!(formalys::meta::license::parse_utc_ms("2020-01-01T00:00:00").is_none());
}

/// Trust a vendor and return a signed licence for `app` that ends at `until`.
async fn signed_licence(h: &Harness, sequence: i64, until: &str) -> (String, Value) {
    let (status, overview) = send(
        &h.app,
        "GET",
        "/api/system/apps-models",
        Some(owner()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{overview}");
    let payload = json!({
        "version": 1, "vendor": "seller", "customer": "buyer",
        "installationId": overview["identity"]["installationId"],
        "app": "licensed", "model": "Addon", "sequence": sequence,
        "notBefore": "2020-01-01T00:00:00.000Z", "expiresAt": until,
        // Keys that JavaScript and byte order sort differently.
        "Zone": "north", "seats": 2.5, "10": "ten", "2": "two"
    });
    node_sign(&payload)
}

async fn register(h: &Harness, public_key: &str) {
    for (method, path, body) in [
        (
            "PUT",
            "/api/system/licenses/customer",
            json!({"customer":"buyer"}),
        ),
        (
            "POST",
            "/api/system/licenses/vendors",
            json!({"vendor":"seller","publicKey": public_key}),
        ),
    ] {
        let (status, body) = send(&h.app, method, path, Some(owner()), Some(body)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
}

async fn create_row(h: &Harness, table: &str, caller: Caller) -> (StatusCode, Value) {
    let path = format!("/api/data/{table}");
    send(
        &h.app,
        "POST",
        &path,
        Some(caller),
        Some(json!({"name":"row"})),
    )
    .await
}

#[tokio::test]
async fn a_licence_blocks_data_writes_and_dependents_but_never_reads() {
    let h = harness();
    seed_licensed(&h).await;
    for artifact in [
        json!({"kind":"app","name":"addon","dependsOn":["licensed"],"models":[{"name":"Core","layer":"CUS"}]}),
        json!({"kind":"table","name":"ADDON_Row","app":"addon","model":"Core","layer":"CUS","fields":[{"name":"name","type":"string"}]}),
    ] {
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
    for table in ["LICENSED_Row", "ADDON_Row"] {
        let (status, body) = create_row(&h, table, owner()).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert_eq!(body["code"], "APP_LICENSE_READ_ONLY", "{body}");
        let path = format!("/api/data/{table}");
        let (status, _) = send(&h.app, "GET", &path, Some(owner()), None).await;
        assert_eq!(status, StatusCode::OK);
        // Someone who may not write learns nothing about the licence.
        let (status, body) = create_row(&h, table, member()).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    }

    let (public_key, signed) = signed_licence(&h, 1, "soon").await;
    register(&h, &public_key).await;
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/system/licenses/import",
        Some(owner()),
        Some(signed),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    for table in ["LICENSED_Row", "ADDON_Row"] {
        let (status, body) = create_row(&h, table, owner()).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }

    // A licence that ends keeps the rows and stops the writes.
    tokio::time::sleep(std::time::Duration::from_millis(4_100)).await;
    let (status, body) = create_row(&h, "LICENSED_Row", owner()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert!(
        body["error"].as_str().unwrap().contains("expired"),
        "{body}"
    );
    let (_, rows) = send(&h.app, "GET", "/api/data/LICENSED_Row", Some(owner()), None).await;
    assert!(rows.to_string().contains("row"), "{rows}");
}

#[tokio::test]
async fn a_former_owner_cannot_finish_a_licence_write() {
    let h = harness();
    formalys::auth::recheck::seam::set(&h.dir, |point, db| {
        if point == "license" {
            db.execute("UPDATE FW_InstanceOwner SET account_id=2", [])
                .unwrap();
        }
    });
    let (status, _) = send(
        &h.app,
        "PUT",
        "/api/system/licenses/customer",
        Some(owner()),
        Some(json!({"customer":"buyer"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let rows: i64 = rusqlite::Connection::open(h.dir.join("web.db"))
        .unwrap()
        .query_row(
            "SELECT count(*) FROM FW_LicenseIdentity WHERE customer='buyer'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(rows, 0);
}

#[tokio::test]
async fn only_a_pem_ed25519_key_is_trusted() {
    let h = harness();
    for key in [
        "not a key",
        "MCowBQYDK2VwAyEAGb9ECWmEzf6FQbrBZ9w7lshQhqowtrbLDFw4rXAxZuE=",
    ] {
        let (status, body) = send(
            &h.app,
            "POST",
            "/api/system/licenses/vendors",
            Some(owner()),
            Some(json!({"vendor":"seller","publicKey": key})),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    }
}

/// Removing an app keeps the sequence of its licence and drops the text.
#[tokio::test]
async fn a_removed_app_imported_again_still_refuses_an_older_licence() {
    let h = harness();
    seed_licensed(&h).await;
    let (public_key, newest) = signed_licence(&h, 5, "2099-01-01T00:00:00.000Z").await;
    register(&h, &public_key).await;
    let path = "/api/system/licenses/import";
    let (status, body) = send(&h.app, "POST", path, Some(owner()), Some(newest.clone())).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    rusqlite::Connection::open(h.dir.join("web.db"))
        .unwrap()
        .execute("UPDATE FW_ModelLicense SET json=''", [])
        .unwrap();
    let (_, overview) = send(
        &h.app,
        "GET",
        "/api/system/apps-models",
        Some(owner()),
        None,
    )
    .await;
    let app = overview["apps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == "licensed")
        .unwrap();
    assert_eq!(app["models"][0]["licenseStatus"]["status"], "missing");
    let (_, older) = signed_licence(&h, 4, "2099-01-01T00:00:00.000Z").await;
    let (status, body) = send(&h.app, "POST", path, Some(owner()), Some(older)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(!body["error"].is_null());
    let (status, body) = send(&h.app, "POST", path, Some(owner()), Some(newest)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}
