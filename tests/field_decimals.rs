//! `decimals` on a `real` field: how it is checked and carried, and that it changes
//! how a number is shown only, never how it is stored or exported.
use axum::body::Body;
use axum::http::{Request, StatusCode};
use formalys::access::Environment;
use formalys::auth::Caller;
use formalys::data::decimal::MAX_SCALE;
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

fn app_manifest() -> Value {
    json!({"kind":"app","name":"sales","icon":"chart","models":[{"name":"Core","layer":"ISV"},{"name":"Custom","layer":"CUS"}]})
}

fn table(fields: Value) -> Value {
    json!({"kind":"table","name":"SALES_Thing","app":"sales","model":"Core","layer":"ISV","fields":fields})
}

fn extension(overrides: Value) -> Value {
    json!({"kind":"tableExtension","name":"SALES_Custom_SALES_Thing_Extension","app":"sales","model":"Custom",
           "layer":"CUS","table":"SALES_Thing","fieldOverrides":overrides,"fields":[]})
}

fn price(decimals: Value) -> Value {
    json!([{"name":"code","type":"string"},{"name":"price","type":"real","decimals":decimals}])
}

async fn put(h: &Harness, value: Value) -> (StatusCode, Value) {
    let path = format!(
        "/api/designer/artifacts/{}/{}",
        value["kind"].as_str().unwrap(),
        value["name"].as_str().unwrap()
    );
    send(&h.app, "PUT", &path, Some(owner()), Some(value)).await
}

async fn seeded(fields: Value) -> Harness {
    let h = harness("DEV");
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(app_manifest()),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = put(&h, table(fields)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    h
}

/// The `price` field wherever it appears in a JSON answer.
fn find_price(value: &Value) -> Option<&Value> {
    match value {
        Value::Object(map) if map.get("name") == Some(&json!("price")) => Some(value),
        Value::Object(map) => map.values().find_map(find_price),
        Value::Array(items) => items.iter().find_map(find_price),
        _ => None,
    }
}

async fn metadata_price(h: &Harness) -> Value {
    let (status, body) = send(&h.app, "GET", "/api/metadata", Some(owner()), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    find_price(&body).expect("price field").clone()
}

#[tokio::test]
async fn decimals_is_a_whole_number_on_real_fields_only() {
    let h = seeded(price(json!(0))).await;
    for good in [json!(2), json!(MAX_SCALE)] {
        let (status, body) = put(&h, table(price(good.clone()))).await;
        assert_eq!(status, StatusCode::OK, "{good}: {body}");
    }
    for bad in [
        json!(-1),
        json!(MAX_SCALE + 1),
        json!(1.5),
        json!(2.0),
        json!("2"),
    ] {
        let (status, body) = put(&h, table(price(bad.clone()))).await;
        assert!(status.is_client_error(), "{bad}: {body}");
    }
    for kind in ["string", "int", "boolean", "date"] {
        let (status, body) = put(
            &h,
            table(
                json!([{"name":"code","type":"string"},{"name":"price","type":"real"},
                         {"name":"other","type":kind,"decimals":2}]),
            ),
        )
        .await;
        assert!(status.is_client_error(), "{kind}: {body}");
        assert!(
            body.to_string()
                .contains("decimals is supported only on real fields"),
            "{kind}: {body}"
        );
    }
    let (_, body) = send(
        &h.app,
        "POST",
        "/api/designer/change-sets/validate",
        Some(owner()),
        Some(
            json!({"version":1,"baseRevision":"x","source":"designer","operations":[
            {"op":"upsert","kind":"table","name":"SALES_Thing",
             "artifact":table(json!([{"name":"code","type":"string","decimals":2}]))}]}),
        ),
    )
    .await;
    assert!(body.to_string().contains("field_rules"), "{body}");
}

#[tokio::test]
async fn an_extension_may_set_decimals_on_a_real_field() {
    let h = seeded(price(json!(2))).await;
    let (status, body) = put(&h, extension(json!([{"field":"price","decimals":4}]))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(metadata_price(&h).await["decimals"], 4);

    let (status, body) = put(&h, extension(json!([{"field":"price","decimals":2.0}]))).await;
    assert!(status.is_client_error(), "{body}");
    assert_eq!(metadata_price(&h).await["decimals"], 4);

    let (status, body) = put(&h, extension(json!([{"field":"code","decimals":4}]))).await;
    assert!(status.is_client_error(), "{body}");
    assert!(
        body.to_string()
            .contains("decimals is supported only on real fields"),
        "{body}"
    );
}

#[tokio::test]
async fn decimals_reaches_the_browser_and_travels_in_a_package() {
    let h = seeded(price(json!(2))).await;
    assert_eq!(metadata_price(&h).await["decimals"], 2);
    let package = export_app(&h).await;

    let target = harness("DEV");
    let (status, body) = preview_bytes(&target, owner(), package).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = apply(&target, owner(), body["previewId"].as_str().unwrap(), true).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(metadata_price(&target).await["decimals"], 2);
}

#[tokio::test]
async fn decimals_changes_no_stored_value_and_no_export() {
    let h = seeded(price(json!(2))).await;
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Thing",
        Some(owner()),
        Some(json!({"code":"a","price":1234.56789})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["price"], 1234.56789);

    let export = |format: &'static str| {
        let app = h.app.clone();
        async move {
            let path = format!("/api/data/SALES_Thing/export{format}");
            let (status, bytes, _) =
                send_raw(&app, "GET", &path, Some(owner()), None, Vec::new()).await;
            assert_eq!(status, StatusCode::OK, "{path}");
            bytes
        }
    };
    let cells = |bytes: Vec<u8>| {
        use calamine::Reader;
        let mut book: calamine::Xlsx<_> =
            calamine::open_workbook_from_rs(std::io::Cursor::new(bytes)).unwrap();
        let range = book.worksheet_range_at(0).unwrap().unwrap();
        range
            .rows()
            .map(|row| format!("{row:?}"))
            .collect::<Vec<_>>()
    };
    let csv = export("").await;
    let xlsx = cells(export("?format=xlsx").await);
    assert!(String::from_utf8_lossy(&csv).contains("1234.56789"));
    assert!(
        xlsx.iter().any(|row| row.contains("1234.56789")),
        "{xlsx:?}"
    );

    let (status, body) = put(&h, table(price(json!(0)))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = send(&h.app, "GET", "/api/data/SALES_Thing", Some(owner()), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"][0]["price"], 1234.56789, "{body}");
    assert_eq!(export("").await, csv);
    assert_eq!(cells(export("?format=xlsx").await), xlsx);
}
