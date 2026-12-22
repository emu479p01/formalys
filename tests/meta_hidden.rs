//! A person who may not see an app gets the same answer for a hidden and for a missing target.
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
fn app(name: &str) -> Value {
    json!({"kind":"app","name":name,"models":[{"name":"Custom","layer":"CUS"}]})
}

fn art(kind: &str, name: &str, app: &str, extra: Value) -> Value {
    let mut value = json!({"kind":kind,"name":name,"app":app,"model":"Custom","layer":"CUS"});
    value
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    value
}

/// Apps `sales` and `hr` (no dependency), and a member who customizes `sales`.
async fn seed() -> Harness {
    let h = harness("DEV");
    for artifact in [
        app("sales"),
        app("hr"),
        art(
            "table",
            "SALES_Customer",
            "sales",
            json!({"fields":[{"name":"name","type":"string"}]}),
        ),
        art(
            "table",
            "HR_Payroll",
            "hr",
            json!({"fields":[{"name":"amount","type":"string"}]}),
        ),
        art(
            "translation",
            "HR_En",
            "hr",
            json!({"locale":"en","resources":{"app.sales.label":"x","table.HR_Payroll.label":"Pay"}}),
        ),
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
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/system/security/users",
        Some(owner()),
        Some(
            json!({"email":"member@example.test","password":"member-password-12","roles":[],
            "appAccess":[{"appName":"sales","canOpen":true,"canCustomize":true}]}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    h
}

type Answer = (StatusCode, Value, Option<String>);

async fn answer(
    h: &Harness,
    method: &str,
    path: &str,
    caller: Caller,
    body: Option<Value>,
) -> Answer {
    let (status, value, headers) = send_full(&h.app, method, path, Some(caller), body, &[]).await;
    let etag = headers
        .get("etag")
        .map(|value| value.to_str().unwrap().to_string());
    (status, value, etag)
}

/// Artifacts that point at `target`. The labels guess the hidden names.
fn probes(target: &str) -> Vec<Value> {
    vec![
        art(
            "table",
            "SALES_Order",
            "sales",
            json!({"label":"hr","fields":[
            {"name":"owner","label":target,"type":"reference","reference":{"table":target}}]}),
        ),
        art(
            "form",
            "SALES_Form",
            "sales",
            json!({"label":"hr","table":target}),
        ),
        art(
            "report",
            "SALES_Report",
            "sales",
            json!({"label":"hr","dataSource":target,
            "bands":[{"kind":"detail","height":10,"elements":[]}]}),
        ),
        art(
            "tableExtension",
            "SALES_Ext_Extension",
            "sales",
            json!({"label":"hr","table":target,
            "fields":[{"name":"note","type":"string"}]}),
        ),
    ]
}

#[tokio::test]
async fn change_set_validate_answers_hidden_and_missing_targets_alike() {
    let h = seed().await;
    let (_, snapshot, _) = answer(&h, "GET", "/api/designer/snapshot", member(), None).await;
    for (hidden, missing) in probes("HR_Payroll").into_iter().zip(probes("HR_Nothing")) {
        let change = |artifact: &Value| {
            json!({"version":1,"baseRevision":snapshot["revision"],"source":"designer",
                "operations":[{"op":"upsert","kind":artifact["kind"],"name":artifact["name"],"artifact":artifact}]})
        };
        let path = "/api/designer/change-sets/validate";
        let first = answer(&h, "POST", path, member(), Some(change(&hidden))).await;
        let second = answer(&h, "POST", path, member(), Some(change(&missing))).await;
        // Warnings may repeat the name the caller typed, and nothing else differs.
        let typed = |answer: &Answer, name: &str| {
            (
                answer.0,
                answer.1.to_string().replace(name, "TARGET"),
                answer.2.clone(),
            )
        };
        assert_eq!(
            typed(&first, "HR_Payroll"),
            typed(&second, "HR_Nothing"),
            "{}",
            hidden["kind"]
        );
        assert_eq!(first.0, StatusCode::UNPROCESSABLE_ENTITY, "{}", first.1);
        assert!(!first.1.to_string().contains("must depend"), "{}", first.1);
    }
}

#[tokio::test]
async fn create_upsert_and_report_validate_answer_hidden_and_missing_targets_alike() {
    let h = seed().await;
    for (hidden, missing) in probes("HR_Payroll").into_iter().zip(probes("HR_Nothing")) {
        let put = format!(
            "/api/designer/artifacts/{}/{}",
            hidden["kind"].as_str().unwrap(),
            hidden["name"].as_str().unwrap()
        );
        for (method, path) in [("POST", "/api/designer/artifacts"), ("PUT", put.as_str())] {
            let first = answer(&h, method, path, member(), Some(hidden.clone())).await;
            let second = answer(&h, method, path, member(), Some(missing.clone())).await;
            assert_eq!(first, second, "{method} {}", hidden["kind"]);
            assert_eq!(first.0, StatusCode::UNPROCESSABLE_ENTITY, "{}", first.1);
            let text = first.1.to_string();
            assert!(
                !text.contains("must depend") && !text.contains("HR_Payroll"),
                "{text}"
            );
        }
        if hidden["kind"] == "report" {
            let path = "/api/designer/reports/validate";
            let first = answer(&h, "POST", path, member(), Some(json!({"artifact":hidden}))).await;
            let second = answer(
                &h,
                "POST",
                path,
                member(),
                Some(json!({"artifact":missing})),
            )
            .await;
            assert_eq!(first, second);
            assert_eq!(first.1["valid"], false, "{}", first.1);
            assert!(!first.1.to_string().contains("must depend"), "{}", first.1);
        }
    }
    // The message still says where the problem is.
    let (_, body, _) = answer(
        &h,
        "POST",
        "/api/designer/artifacts",
        member(),
        Some(probes("HR_Payroll").remove(0)),
    )
    .await;
    assert_eq!(
        body["error"],
        "Table 'SALES_Order', field 'owner': refers to something that does not exist or that you cannot use",
        "{body}"
    );
    // The owner keeps the full reason.
    let (_, body, _) = answer(
        &h,
        "POST",
        "/api/designer/artifacts",
        owner(),
        Some(probes("HR_Payroll").remove(0)),
    )
    .await;
    assert!(body.to_string().contains("must depend on 'hr'"), "{body}");
}

#[tokio::test]
async fn translation_diagnostics_cover_only_the_callers_apps() {
    let h = seed().await;
    let mut answers = Vec::new();
    for target in ["HR_Payroll", "HR_Nothing"] {
        let translation = art(
            "translation",
            "SALES_En",
            "sales",
            json!({"locale":"en",
            "resources":{"app.sales.label":"Sales", format!("table.{target}.label"):"Pay"}}),
        );
        let (status, body, _) = answer(
            &h,
            "PUT",
            "/api/designer/artifacts/translation/SALES_En",
            member(),
            Some(translation),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let (status, body, etag) = answer(
            &h,
            "GET",
            "/api/designer/translations/diagnostics",
            member(),
            None,
        )
        .await;
        assert!(!body.to_string().contains("HR_En"), "{body}");
        answers.push((status, body.to_string().replace(target, "TARGET"), etag));
    }
    assert_eq!(answers[0], answers[1]);
    assert!(answers[0].1.contains("missing-target"), "{}", answers[0].1);
    let (_, body, _) = answer(
        &h,
        "GET",
        "/api/designer/translations/diagnostics",
        owner(),
        None,
    )
    .await;
    assert!(body.to_string().contains("HR_En"), "{body}");
}

#[tokio::test]
async fn another_persons_preview_looks_like_a_missing_one() {
    let h = seed().await;
    let (_, snapshot, _) = answer(&h, "GET", "/api/designer/snapshot", owner(), None).await;
    let change = json!({"version":1,"baseRevision":snapshot["revision"],"source":"designer",
        "operations":[{"op":"upsert","kind":"table","name":"SALES_Note",
            "artifact":art("table", "SALES_Note", "sales", json!({"fields":[{"name":"n","type":"string"}]}))}]});
    let (status, preview, _) = answer(
        &h,
        "POST",
        "/api/designer/change-sets/validate",
        owner(),
        Some(change),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let path = "/api/designer/change-sets/apply";
    let apply = |id: &Value| Some(json!({"previewId":id,"confirmation":true}));
    let foreign = answer(&h, "POST", path, member(), apply(&preview["previewId"])).await;
    let missing = answer(&h, "POST", path, member(), apply(&json!("0".repeat(32)))).await;
    assert_eq!(foreign, missing);
    assert_eq!(foreign.0, StatusCode::GONE);
}
