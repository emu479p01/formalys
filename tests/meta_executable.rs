//! Executable-code guards, including indirect paths, with an injected Customize grant.
use axum::body::Body;
use axum::http::{Request, StatusCode};
use formalys::access::Environment;
use formalys::auth::Caller;
use formalys::http::{app, state::*};
use formalys::schema;
use serde_json::{Value, json};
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

fn customizer() -> Caller {
    Caller {
        account_id: 2,
        email: "customizer@example.test".into(),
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
    let dir =
        std::env::temp_dir().join(format!("formalys-exec-{:032x}", getrandom::u64().unwrap()));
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
    grant_customize(&dir, 2, "sales");
    Harness {
        app: app::build(AppState::new(info, db)),
        dir,
    }
}

fn grant_customize(dir: &std::path::Path, account_id: i64, app: &str) {
    let db = rusqlite::Connection::open(dir.join("web.db")).unwrap();
    db.execute(
        "INSERT OR IGNORE INTO FW_Account(id, email, display_name) VALUES(?1, ?2, ?3)",
        rusqlite::params![
            account_id,
            format!("user{account_id}@example.test"),
            "Customizer"
        ],
    )
    .unwrap();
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

async fn send(
    app: &axum::Router,
    method: &str,
    path: &str,
    caller: Caller,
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
    request.extensions_mut().insert(caller);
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

fn sales_app() -> Value {
    json!({"kind":"app","name":"sales","models":[{"name":"Base","layer":"DEV"},{"name":"Custom","layer":"CUS"}]})
}

fn sales_fn() -> Value {
    json!({"kind":"function","name":"SALES_Fn","app":"sales","model":"Base","layer":"DEV","label":"Fn","code":"return 1;"})
}

fn sales_table() -> Value {
    json!({"kind":"table","name":"SALES_Customer","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"}]})
}

async fn seed(h: &Harness) {
    for artifact in [sales_app(), sales_fn(), sales_table()] {
        let (status, body) = send(
            &h.app,
            "POST",
            "/api/designer/artifacts",
            owner(),
            Some(artifact),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    // After the app: creating an app clears every older grant on its name.
    grant_customize(&h.dir, 2, "sales");
}

#[tokio::test]
async fn customizer_cannot_change_executable_code_or_model_layer() {
    let h = harness();
    seed(&h).await;
    let (status, body) = send(
        &h.app,
        "PUT",
        "/api/designer/artifacts/function/SALES_Fn",
        customizer(),
        Some(json!({"kind":"function","name":"SALES_Fn","app":"sales","model":"Base","layer":"DEV","label":"Fn","code":"return 2;"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    let (status, body) = send(
        &h.app,
        "PUT",
        "/api/designer/artifacts/app/sales",
        customizer(),
        Some(json!({"kind":"app","name":"sales","models":[{"name":"Base","layer":"CUS"},{"name":"Custom","layer":"CUS"}]})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
}

#[tokio::test]
async fn customizer_can_relabel_function_and_edit_plain_table() {
    let h = harness();
    seed(&h).await;
    let (status, body) = send(
        &h.app,
        "PUT",
        "/api/designer/artifacts/function/SALES_Fn",
        customizer(),
        Some(json!({"kind":"function","name":"SALES_Fn","app":"sales","model":"Base","label":"Renamed","code":"return 1;","executionMode":"transactional"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let (status, body) = send(
        &h.app,
        "PUT",
        "/api/designer/artifacts/table/SALES_Customer",
        customizer(),
        Some(json!({"kind":"table","name":"SALES_Customer","app":"sales","model":"Custom","layer":"CUS","label":"Edited","fields":[{"name":"name","type":"string"}]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn customizer_cannot_change_any_artifact_or_model_layer() {
    let h = harness();
    seed_two_apps(&h).await;
    let (status, body) = send(
        &h.app,
        "PUT",
        "/api/designer/artifacts/table/SALES_Customer?app=sales&model=Custom",
        customizer(),
        Some(json!({"kind":"table","name":"SALES_Customer","app":"sales","model":"Custom","layer":"DEV","fields":[{"name":"name","type":"string"}]})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = send(
        &h.app,
        "PUT",
        "/api/designer/artifacts/model/sales/Custom",
        customizer(),
        Some(json!({"layer":"DEV"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
}

#[tokio::test]
async fn customizer_cannot_change_app_dependencies() {
    let h = harness();
    seed_two_apps(&h).await;
    let (status, body) = send(
        &h.app,
        "PUT",
        "/api/designer/artifacts/app/sales",
        customizer(),
        Some(json!({"kind":"app","name":"sales","dependsOn":[],"label":"Sales","models":[{"name":"Custom","layer":"CUS"}]})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
}

#[tokio::test]
async fn change_set_validation_gates_before_artifact_lookup() {
    let h = harness();
    seed(&h).await;
    let denied = Caller {
        account_id: 3,
        email: "denied@example.test".into(),
        is_owner: false,
        signed_in_at: 1,
    };
    let make_body = |name: &str| {
        json!({
            "version": 1,
            "baseRevision": "ignored",
            "operations": [{"op":"delete","kind":"table","name":name}]
        })
    };
    let (existing_status, existing) = send(
        &h.app,
        "POST",
        "/api/designer/change-sets/validate",
        denied.clone(),
        Some(make_body("SALES_Customer")),
    )
    .await;
    let (missing_status, missing) = send(
        &h.app,
        "POST",
        "/api/designer/change-sets/validate",
        denied.clone(),
        Some(make_body("SALES_Missing")),
    )
    .await;
    assert_eq!(existing_status, missing_status);
    assert_eq!(existing, missing);
    // A change set with no operations is not checked per operation, so only the gate refuses it.
    let (malformed_status, malformed) = send(
        &h.app,
        "POST",
        "/api/designer/change-sets/validate",
        denied,
        Some(json!({"version": 1})),
    )
    .await;
    assert_eq!(malformed_status, StatusCode::FORBIDDEN, "{malformed}");
}

#[tokio::test]
async fn change_set_conflicts_outside_the_callers_apps_look_like_refusals() {
    let h = harness();
    seed_two_apps(&h).await;
    let body_for = |kind: &str, name: &str, app: &str, model: &str| {
        json!({
            "version": 1,
            "baseRevision": "ignored",
            "operations": [{
                "op": "upsert",
                "kind": kind,
                "name": name,
                "artifact": {"kind": kind, "name": name, "app": app, "model": model, "layer": "CUS", "fields": [{"name": "x", "type": "string"}]}
            }]
        })
    };
    let probes = [
        // Exists in hr, which sales may not design.
        body_for("table", "HR_Salary", "sales", "Custom"),
        // Missing, in an app sales may not design.
        body_for("table", "HR_Missing", "hr", "Base"),
        // Exists in hr, in hr.
        body_for("table", "HR_Salary", "hr", "Base"),
        // Exists in hr under another kind.
        body_for("form", "HR_Salary", "sales", "Custom"),
    ];
    let mut answers = Vec::new();
    for body in probes {
        answers.push(
            send(
                &h.app,
                "POST",
                "/api/designer/change-sets/validate",
                customizer(),
                Some(body),
            )
            .await,
        );
    }
    for (status, body) in &answers {
        assert_eq!(*status, StatusCode::FORBIDDEN, "{body}");
    }
    assert_eq!(answers[0], answers[1]);
    assert_eq!(answers[0], answers[2]);
    assert_eq!(answers[0], answers[3]);
}

#[tokio::test]
async fn create_conflicts_outside_the_callers_apps_look_like_refusals() {
    let h = harness();
    seed_two_apps(&h).await;
    // Shares the SALES_ prefix with sales, so the name is valid for both.
    for artifact in [
        json!({"kind":"app","name":"sales.ext","models":[{"name":"Custom","layer":"CUS"}]}),
        json!({"kind":"table","name":"SALES_Ext_Table","app":"sales.ext","model":"Custom","layer":"CUS","fields":[{"name":"x","type":"string"}]}),
    ] {
        let (status, body) = send(
            &h.app,
            "POST",
            "/api/designer/artifacts",
            owner(),
            Some(artifact),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let probes = [
        // Exists in sales.ext, which sales may not design.
        json!({"kind":"table","name":"SALES_Ext_Table","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"x","type":"string"}]}),
        // Missing, in an app sales may not design.
        json!({"kind":"table","name":"SALES_Missing","app":"sales.ext","model":"Custom","layer":"CUS","fields":[{"name":"x","type":"string"}]}),
        // Exists in sales.ext under another kind.
        json!({"kind":"function","name":"SALES_Ext_Table","app":"sales","model":"Custom","layer":"CUS","label":"Fn","code":"return 1;"}),
        // Exists in sales.ext, in sales.ext.
        json!({"kind":"table","name":"SALES_Ext_Table","app":"sales.ext","model":"Custom","layer":"CUS","fields":[{"name":"x","type":"string"}]}),
    ];
    let mut answers = Vec::new();
    for body in probes {
        answers.push(
            send(
                &h.app,
                "POST",
                "/api/designer/artifacts",
                customizer(),
                Some(body),
            )
            .await,
        );
    }
    for (status, body) in &answers {
        assert_eq!(*status, StatusCode::FORBIDDEN, "{body}");
    }
    assert_eq!(answers[0], answers[1]);
    assert_eq!(answers[0], answers[2]);
    assert_eq!(answers[0], answers[3]);
}

#[tokio::test]
async fn ambiguity_outside_the_callers_apps_looks_like_a_missing_target() {
    let h = harness();
    seed_two_apps(&h).await;
    for artifact in [
        json!({"kind":"app","name":"ops","models":[{"name":"Base","layer":"DEV"},{"name":"Ext","layer":"CUS"}]}),
        json!({"kind":"table","name":"OPS_Thing","app":"ops","model":"Base","layer":"DEV","fields":[{"name":"x","type":"string"}]}),
        json!({"kind":"table","name":"OPS_Thing","app":"ops","model":"Ext","layer":"CUS","fields":[{"name":"x","type":"string"}]}),
    ] {
        let (status, body) = send(
            &h.app,
            "POST",
            "/api/designer/artifacts",
            owner(),
            Some(artifact),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let (status, body) = send(
        &h.app,
        "GET",
        "/api/designer/customization/table/OPS_Thing",
        owner(),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "owner sees the ambiguity: {body}"
    );

    let mut answers = Vec::new();
    for (method, path) in [
        ("GET", "/api/designer/customization/table/OPS_Thing"),
        ("GET", "/api/designer/customization/table/OPS_Missing"),
        ("DELETE", "/api/designer/artifacts/table/OPS_Thing"),
        ("DELETE", "/api/designer/artifacts/table/OPS_Missing"),
    ] {
        answers.push(send(&h.app, method, path, customizer(), None).await);
    }
    for (status, body) in &answers {
        assert_eq!(*status, StatusCode::FORBIDDEN, "{body}");
    }
    assert_eq!(answers[0], answers[1]);
    assert_eq!(answers[2], answers[3]);
}

#[tokio::test]
async fn revisions_cover_only_the_callers_apps() {
    let h = harness();
    seed_two_apps(&h).await;
    let change = |name: &str, base: &Value| {
        json!({
            "version": 1,
            "baseRevision": base,
            "source": "designer",
            "operations": [{
                "op": "upsert",
                "kind": "table",
                "name": name,
                "artifact": {"kind":"table","name":name,"app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"}]}
            }]
        })
    };
    let owner_creates = |artifact: Value| {
        let app = h.app.clone();
        async move {
            let (status, body) = send(
                &app,
                "POST",
                "/api/designer/artifacts",
                owner(),
                Some(artifact),
            )
            .await;
            assert_eq!(status, StatusCode::CREATED, "{body}");
        }
    };
    let revision = |path: &'static str| {
        let app = h.app.clone();
        async move {
            let (status, body) = send(&app, "GET", path, customizer(), None).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            body["revision"].clone()
        }
    };

    let before = revision("/api/designer/artifacts?includeCatalog=false").await;
    owner_creates(json!({"kind":"table","name":"HR_Extra","app":"hr","model":"Base","layer":"DEV","fields":[{"name":"x","type":"string"}]})).await;
    assert_eq!(
        revision("/api/designer/artifacts?includeCatalog=false").await,
        before,
        "a change to hr must not change the sales revision"
    );
    owner_creates(json!({"kind":"table","name":"SALES_Extra","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"x","type":"string"}]})).await;
    let after_sales = revision("/api/designer/artifacts?includeCatalog=false").await;
    assert_ne!(
        after_sales, before,
        "a change to sales must change the revision"
    );

    // A preview made on the sales revision survives a change to hr ...
    let base = revision("/api/designer/snapshot").await;
    let (status, preview) = send(
        &h.app,
        "POST",
        "/api/designer/change-sets/validate",
        customizer(),
        Some(change("SALES_Mine", &base)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let preview_id = preview["previewId"].as_str().unwrap().to_string();
    owner_creates(json!({"kind":"table","name":"HR_More","app":"hr","model":"Base","layer":"DEV","fields":[{"name":"x","type":"string"}]})).await;
    let (status, applied) = send(
        &h.app,
        "POST",
        "/api/designer/change-sets/apply",
        customizer(),
        Some(json!({"previewId": preview_id, "confirmation": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{applied}");

    // ... but not a change to sales.
    let base = revision("/api/designer/snapshot").await;
    let (status, preview) = send(
        &h.app,
        "POST",
        "/api/designer/change-sets/validate",
        customizer(),
        Some(change("SALES_Other", &base)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let preview_id = preview["previewId"].as_str().unwrap().to_string();
    owner_creates(json!({"kind":"table","name":"SALES_Late","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"x","type":"string"}]})).await;
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/designer/change-sets/apply",
        customizer(),
        Some(json!({"previewId": preview_id, "confirmation": true})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
}

#[tokio::test]
async fn customization_warnings_are_scoped_to_customized_apps() {
    let h = harness();
    seed_two_apps(&h).await;
    for artifact in [
        json!({"kind":"app","name":"ops","dependsOn":["hr"],"models":[{"name":"Legacy","layer":"CUS"}]}),
        json!({"kind":"tableExtension","name":"OPS_Old_Extension","app":"ops","model":"Legacy","table":"HR_Salary","fields":[{"name":"note","type":"string"}]}),
    ] {
        let (status, body) = send(
            &h.app,
            "POST",
            "/api/designer/artifacts",
            owner(),
            Some(artifact),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let (status, owner_body) = send(
        &h.app,
        "GET",
        "/api/designer/customization/table/HR_Salary",
        owner(),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{owner_body}");
    assert!(
        owner_body["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|warning| warning.as_str().unwrap().contains("OPS_Old_Extension")),
        "{owner_body}"
    );
    let (status, body) = send(
        &h.app,
        "GET",
        "/api/designer/customization/table/SALES_Customer?app=sales",
        customizer(),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .all(|warning| !warning.as_str().unwrap().contains("OPS_Old_Extension"))
    );
}

#[tokio::test]
async fn delete_under_another_kind_does_not_remove_executable() {
    let h = harness();
    seed(&h).await;
    let (status, body) = send(
        &h.app,
        "DELETE",
        "/api/designer/artifacts/table/SALES_Fn",
        customizer(),
        None,
    )
    .await;
    assert_ne!(status, StatusCode::OK, "{body}");
    let (_, snapshot) = send(&h.app, "GET", "/api/designer/snapshot", owner(), None).await;
    assert!(
        snapshot["artifacts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["name"] == "SALES_Fn")
    );
}

#[tokio::test]
async fn customizer_can_apply_plain_change_set_when_executables_exist() {
    let h = harness();
    seed(&h).await;
    let (status, snapshot) =
        send(&h.app, "GET", "/api/designer/snapshot", customizer(), None).await;
    assert_eq!(status, StatusCode::OK, "{snapshot}");
    let change = json!({
        "version": 1,
        "baseRevision": snapshot["revision"],
        "source": "designer",
        "operations": [{"op":"upsert","kind":"table","name":"SALES_Customer","artifact":{"kind":"table","name":"SALES_Customer","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"},{"name":"note","type":"string"}]}}]
    });
    let (status, preview) = send(
        &h.app,
        "POST",
        "/api/designer/change-sets/validate",
        customizer(),
        Some(change),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let (status, applied) = send(
        &h.app,
        "POST",
        "/api/designer/change-sets/apply",
        customizer(),
        Some(json!({"previewId": preview["previewId"], "confirmation": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{applied}");
}

#[tokio::test]
async fn customizer_capabilities_and_empty_model_delete_are_allowed() {
    let h = harness();
    seed(&h).await;
    let (status, body) = send(
        &h.app,
        "PUT",
        "/api/designer/artifacts/model/sales/Extra",
        owner(),
        Some(json!({"layer":"CUS","label":"Extra"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, caps) = send(
        &h.app,
        "GET",
        "/api/designer/capabilities",
        customizer(),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{caps}");
    assert_eq!(caps["executableChanges"], false);
    let (status, body) = send(
        &h.app,
        "DELETE",
        "/api/designer/artifacts/model/sales/Extra",
        customizer(),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

async fn seed_layered_executables(h: &Harness, lower: &str, higher: &str) {
    let app = json!({"kind":"app","name":"sales","models":[{"name":lower,"layer":"DEV"},{"name":higher,"layer":"CUS"}]});
    let lower_fn = json!({"kind":"function","name":"SALES_Fn","app":"sales","model":lower,"layer":"DEV","label":"Fn","code":"return 1;"});
    let higher_fn = json!({"kind":"function","name":"SALES_Fn","app":"sales","model":higher,"layer":"CUS","label":"Fn","code":"return 9;"});
    for artifact in [app, lower_fn, higher_fn, sales_table()] {
        let (status, body) = send(
            &h.app,
            "POST",
            "/api/designer/artifacts",
            owner(),
            Some(artifact),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
}

#[tokio::test]
async fn customizer_cannot_delete_or_demote_a_layered_executable() {
    let h = harness();
    seed_layered_executables(&h, "Vendor", "Custom").await;

    let (status, body) = send(
        &h.app,
        "DELETE",
        "/api/designer/artifacts/function/SALES_Fn?app=sales&model=Custom",
        customizer(),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    let (status, body) = send(
        &h.app,
        "PUT",
        "/api/designer/artifacts/model/sales/Custom",
        customizer(),
        Some(json!({"layer":"LOC","label":"Custom"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    let (status, body) = send(
        &h.app,
        "DELETE",
        "/api/designer/artifacts/model/sales/Custom",
        customizer(),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    let (_, snapshot) = send(&h.app, "GET", "/api/designer/snapshot", customizer(), None).await;
    let change = json!({
        "version": 1,
        "baseRevision": snapshot["revision"],
        "source": "designer",
        "operations": [{"op":"upsert","kind":"function","name":"SALES_Fn","artifact":{"kind":"function","name":"SALES_Fn","app":"sales","model":"Custom","layer":"CUS","label":"Fn","code":"return 3;"}}]
    });
    let (status, preview) = send(
        &h.app,
        "POST",
        "/api/designer/change-sets/validate",
        customizer(),
        Some(change),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{preview}");

    let h = harness();
    seed_layered_executables(&h, "Base", "Custom").await;
    let (status, body) = send(
        &h.app,
        "DELETE",
        "/api/designer/artifacts/function/SALES_Fn?app=sales&model=Base",
        customizer(),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
}

async fn seed_two_apps(h: &Harness) {
    let artifacts = [
        json!({"kind":"app","name":"hr","models":[{"name":"Base","layer":"DEV"}]}),
        json!({"kind":"table","name":"HR_Salary","app":"hr","model":"Base","layer":"DEV","label":"Salary","fields":[{"name":"amount","type":"int","label":"Amount"}]}),
        json!({"kind":"function","name":"HR_Pay","app":"hr","model":"Base","layer":"DEV","label":"Pay","code":"return secret;"}),
        json!({"kind":"translation","name":"HR_En","app":"hr","model":"Base","layer":"DEV","locale":"en","resources":{"table.HR_Missing.label":"Missing"}}),
        json!({"kind":"app","name":"sales","dependsOn":["hr"],"models":[{"name":"Custom","layer":"CUS"}]}),
        json!({"kind":"table","name":"SALES_Customer","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"}]}),
        json!({"kind":"function","name":"SALES_Fn","app":"sales","model":"Custom","layer":"CUS","label":"Fn","code":"return 1;"}),
    ];
    for artifact in artifacts {
        let (status, body) = send(
            &h.app,
            "POST",
            "/api/designer/artifacts",
            owner(),
            Some(artifact),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    // After the app: creating an app clears every older grant on its name.
    grant_customize(&h.dir, 2, "sales");
}

fn catalog_names(catalog: &Value, key: &str) -> Vec<String> {
    catalog[key]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|item| item["name"].as_str().map(str::to_string))
        .collect()
}

#[tokio::test]
async fn customizer_reads_are_scoped_to_customize_and_depends_on() {
    let h = harness();
    seed_two_apps(&h).await;
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        owner(),
        Some(json!({"kind":"privilege","name":"HR_Read","app":"hr","model":"Base","layer":"DEV","label":"Read HR","tablePermissions":[{"table":"HR_Salary","read":true}]})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let (status, catalog) = send(&h.app, "GET", "/api/designer/catalog", customizer(), None).await;
    assert_eq!(status, StatusCode::OK, "{catalog}");
    let tables = catalog_names(&catalog["catalog"], "tables");
    assert!(tables.contains(&"SALES_Customer".into()), "{catalog}");
    assert!(tables.contains(&"HR_Salary".into()), "{catalog}");
    let functions = catalog["catalog"]["functions"].as_array().unwrap();
    let sales_fn = functions
        .iter()
        .find(|item| item["name"] == "SALES_Fn")
        .unwrap();
    assert_eq!(sales_fn["code"], "return 1;");
    let hr_fn = functions
        .iter()
        .find(|item| item["name"] == "HR_Pay")
        .unwrap();
    assert!(
        hr_fn.get("code").is_none() || hr_fn["code"] == "",
        "{hr_fn}"
    );
    assert_eq!(hr_fn["label"], "Pay");

    let (status, catalog_privileges) =
        send(&h.app, "GET", "/api/designer/catalog", customizer(), None).await;
    assert_eq!(status, StatusCode::OK, "{catalog_privileges}");
    let reference = catalog_privileges["catalog"]["privileges"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == "HR_Read")
        .expect("hr privilege is referenced by sales");
    assert_eq!(reference["label"], "Read HR");
    for key in reference.as_object().unwrap().keys() {
        assert!(
            ["kind", "name", "app", "model", "label", "fields"].contains(&key.as_str()),
            "reference leaked '{key}': {reference}"
        );
    }

    let (status, listed) = send(&h.app, "GET", "/api/designer/artifacts", customizer(), None).await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    let apps: Vec<_> = listed["apps"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|app| app["name"].as_str())
        .collect();
    assert_eq!(apps, vec!["sales"]);
    assert!(
        listed["artifacts"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["artifact"]["app"] == "sales"
                || row["kind"] == "app" && row["name"] == "sales")
    );
    let listed_hr = listed["catalog"]["functions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == "HR_Pay");
    if let Some(hr_fn) = listed_hr {
        assert!(
            hr_fn.get("code").is_none() || hr_fn["code"] == "",
            "{hr_fn}"
        );
    }

    let (status, snapshot) =
        send(&h.app, "GET", "/api/designer/snapshot", customizer(), None).await;
    assert_eq!(status, StatusCode::OK, "{snapshot}");
    assert!(
        snapshot["artifacts"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["app"] == "sales" || item["name"] == "sales")
    );
    assert!(
        snapshot["apps"]
            .as_array()
            .unwrap()
            .iter()
            .all(|app| app["name"] == "sales")
    );

    let (status, diagnostics) = send(
        &h.app,
        "GET",
        "/api/designer/translations/diagnostics",
        customizer(),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{diagnostics}");
    assert!(
        diagnostics["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| !item["message"].as_str().unwrap_or("").contains("HR_")),
        "{diagnostics}"
    );

    let (status, body) = send(
        &h.app,
        "GET",
        "/api/designer/customization/function/HR_Pay?app=sales",
        customizer(),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body["effective"].get("code").is_none() || body["effective"]["code"] == "",
        "{body}"
    );

    let (status, body) = send(
        &h.app,
        "GET",
        "/api/designer/catalog?app=hr",
        customizer(),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
}

#[tokio::test]
async fn customizer_cannot_change_security_metadata_or_reload() {
    let h = harness();
    seed(&h).await;
    let privilege = json!({"kind":"privilege","name":"SALES_Read","app":"sales","model":"Custom","layer":"CUS","tablePermissions":[{"table":"SALES_Customer","read":true}]});
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        owner(),
        Some(privilege.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let (status, body) = send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        customizer(),
        Some(json!({"kind":"privilege","name":"SALES_Write","app":"sales","model":"Custom","layer":"CUS","tablePermissions":[{"table":"SALES_Customer","read":true,"update":true}]})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    let (status, body) = send(
        &h.app,
        "PUT",
        "/api/designer/artifacts/privilege/SALES_Read",
        customizer(),
        Some(json!({"kind":"privilege","name":"SALES_Read","app":"sales","model":"Custom","layer":"CUS","tablePermissions":[{"table":"SALES_Customer","read":true,"delete":true}]})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    let (_, snapshot) = send(&h.app, "GET", "/api/designer/snapshot", customizer(), None).await;
    let change = json!({
        "version": 1,
        "baseRevision": snapshot["revision"],
        "source": "designer",
        "operations": [{"op":"upsert","kind":"role","name":"SALES_Admin","artifact":{"kind":"role","name":"SALES_Admin","app":"sales","model":"Custom","layer":"CUS","privileges":["SALES_Read"]}}]
    });
    let (status, preview) = send(
        &h.app,
        "POST",
        "/api/designer/change-sets/validate",
        customizer(),
        Some(change),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{preview}");

    let (status, body) = send(
        &h.app,
        "PUT",
        "/api/designer/artifacts/model/sales/Custom",
        customizer(),
        Some(json!({"layer":"DEV","label":"Custom"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    let (status, body) = send(
        &h.app,
        "DELETE",
        "/api/designer/artifacts/model/sales/Custom",
        customizer(),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    let (status, body) = send(
        &h.app,
        "POST",
        "/api/designer/reload",
        customizer(),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
}

#[tokio::test]
async fn form_cannot_bind_unknown_or_foreign_function_action() {
    let h = harness();
    seed(&h).await;
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        owner(),
        Some(json!({"kind":"form","name":"SALES_CustomerForm","app":"sales","model":"Custom","layer":"CUS","table":"SALES_Customer","actions":[{"label":"Run","type":"function","target":"SALES_Missing"}]})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");

    send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        owner(),
        Some(json!({"kind":"app","name":"stock","models":[{"name":"Base","layer":"DEV"}]})),
    )
    .await;
    send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        owner(),
        Some(json!({"kind":"function","name":"STOCK_Run","app":"stock","model":"Base","layer":"DEV","code":"return 1;"})),
    )
    .await;
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        owner(),
        Some(json!({"kind":"form","name":"SALES_CustomerForm","app":"sales","model":"Custom","layer":"CUS","table":"SALES_Customer","actions":[{"label":"Run","type":"function","target":"STOCK_Run"}]})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
}

#[tokio::test]
async fn customizer_can_submit_unchanged_executable_in_designer_change_set() {
    let h = harness();
    seed(&h).await;
    let (_, snapshot) = send(&h.app, "GET", "/api/designer/snapshot", customizer(), None).await;
    let change = json!({
        "version": 1,
        "baseRevision": snapshot["revision"],
        "source": "designer",
        "operations": [
            {"op":"upsert","kind":"function","name":"SALES_Fn","artifact": sales_fn()},
            {"op":"upsert","kind":"table","name":"SALES_Customer","artifact":{"kind":"table","name":"SALES_Customer","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"},{"name":"note","type":"string"}]}}
        ]
    });
    let (status, preview) = send(
        &h.app,
        "POST",
        "/api/designer/change-sets/validate",
        customizer(),
        Some(change),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
}

#[tokio::test]
async fn artifact_cannot_move_across_apps_with_the_same_prefix() {
    let h = harness();
    seed(&h).await;
    send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        owner(),
        Some(json!({"kind":"app","name":"sales.v2","models":[{"name":"Custom","layer":"CUS"}]})),
    )
    .await;
    let (status, body) = send(
        &h.app,
        "PUT",
        "/api/designer/artifacts/table/SALES_Customer",
        owner(),
        Some(json!({"kind":"table","name":"SALES_Customer","app":"sales.v2","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"}]})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(
        body["error"].as_str().unwrap_or("").contains("cannot move") || body["code"] == "app",
        "{body}"
    );
    let (_, snapshot) = send(&h.app, "GET", "/api/designer/snapshot", owner(), None).await;
    assert!(
        snapshot["artifacts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["name"] == "SALES_Customer" && item["app"] == "sales")
    );
    assert!(
        snapshot["artifacts"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["name"] != "SALES_Customer" || item["app"] == "sales")
    );
    let change = json!({
        "version": 1,
        "baseRevision": snapshot["revision"],
        "source": "designer",
        "operations": [{"op":"upsert","kind":"table","name":"SALES_Customer","artifact":{"kind":"table","name":"SALES_Customer","app":"sales.v2","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"}]}}]
    });
    let (status, preview) = send(
        &h.app,
        "POST",
        "/api/designer/change-sets/validate",
        owner(),
        Some(change),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{preview}");
    assert!(
        preview["diagnostics"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|item| item["message"]
                .as_str()
                .unwrap_or("")
                .contains("cannot move")
                || item["code"] == "app")
            || preview["error"]
                .as_str()
                .unwrap_or("")
                .contains("cannot move"),
        "{preview}"
    );
}

#[tokio::test]
async fn extension_errors_never_name_an_app_the_customizer_cannot_see() {
    let h = harness();
    seed_two_apps(&h).await;
    // stock is not in sales' dependsOn, and the customizer has no access to it.
    for artifact in [
        json!({"kind":"app","name":"stock","models":[{"name":"Base","layer":"DEV"}]}),
        json!({"kind":"table","name":"STOCK_Item","app":"stock","model":"Base","layer":"DEV","fields":[{"name":"qty","type":"int"}]}),
    ] {
        let (status, body) = send(
            &h.app,
            "POST",
            "/api/designer/artifacts",
            owner(),
            Some(artifact),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let form = json!({"kind":"form","name":"SALES_StockForm","app":"sales","model":"Custom","layer":"CUS","table":"STOCK_Item"});
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        customizer(),
        Some(form.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let message = body["error"].as_str().unwrap_or_default();
    assert!(
        !message.contains("stock") && !message.contains("STOCK_Item"),
        "{body}"
    );
    // The owner still gets the precise reason.
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        owner(),
        Some(form),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(
        body["error"]
            .as_str()
            .unwrap_or_default()
            .contains("must depend on 'stock'"),
        "{body}"
    );
}
