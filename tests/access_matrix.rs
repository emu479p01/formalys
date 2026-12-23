//! Generated permission matrix. Expected results come from EXPECTED, not from the engine.
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use formalys::access::Environment;
use formalys::http::{app, state::*};
use formalys::schema;
use serde_json::{Value, json};
use tower::ServiceExt;

const ORIGIN: &str = "https://forms.example.test";
const PERSONAS: &[&str] = &[
    "owner",
    "member_access",
    "open_only",
    "privilege_only",
    "customize_only",
    "disabled",
    "anonymous",
    "app_admin",
    "app_admin_disabled",
];
const ACTIONS: &[&str] = &[
    "read", "create", "update", "delete", "lookup", "export", "report", "view", "function",
    "design",
];
/// `dependency` is an app that the `sales` app depends on.
const APPS: &[&str] = &["same", "other", "dependency"];

#[derive(Clone, Copy, Debug)]
enum Expect {
    Allow,
    Deny,
}

fn expected(persona: &str, action: &str, app: &str) -> Expect {
    match (persona, action, app) {
        ("owner", _, _) => Expect::Allow,
        ("member_access", "design", _) => Expect::Deny,
        ("member_access", _, "same") => Expect::Allow,
        ("member_access", _, "other") => Expect::Deny,
        ("customize_only", "design", "same") => Expect::Allow,
        ("app_admin", "design", _) => Expect::Deny,
        ("app_admin", _, "same") => Expect::Allow,
        _ => Expect::Deny,
    }
}

/// The exact status a refused request gets. Anonymous and disabled callers
/// are rejected at sign-in; data routes answer Forbidden as not_found; the
/// designer answers 403.
fn denial_status(persona: &str, action: &str) -> StatusCode {
    match persona {
        "anonymous" | "disabled" | "app_admin_disabled" => StatusCode::UNAUTHORIZED,
        _ if action == "design" => StatusCode::FORBIDDEN,
        _ => StatusCode::NOT_FOUND,
    }
}

async fn send_cookie(
    app: &axum::Router,
    method: &str,
    path: &str,
    cookie: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value, Option<String>) {
    let mut builder = Request::builder()
        .method(method)
        .uri(path)
        .header("host", "forms.example.test");
    if method != "GET" {
        builder = builder
            .header("origin", ORIGIN)
            .header("content-type", "application/json");
    }
    if let Some(cookie) = cookie {
        builder = builder.header(header::COOKIE, cookie);
    }
    let request = builder
        .body(
            body.map(|value| Body::from(value.to_string()))
                .unwrap_or_else(Body::empty),
        )
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let set_cookie = response
        .headers()
        .get(header::SET_COOKIE)
        .and_then(|value| value.to_str().ok())
        .map(|value| value.split(';').next().unwrap_or("").to_string());
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        set_cookie,
    )
}

async fn login(app: &axum::Router, email: &str, password: &str) -> String {
    let (status, body, cookie) = send_cookie(
        app,
        "POST",
        "/api/login",
        None,
        Some(json!({"email": email, "password": password})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    cookie.expect("session cookie")
}

/// Creates the matrix instance: owner, one persona per row, and real session cookies.
async fn matrix_app() -> (
    axum::Router,
    std::path::PathBuf,
    std::collections::HashMap<&'static str, String>,
) {
    let dir = std::env::temp_dir().join(format!(
        "formalys-matrix-{:032x}",
        getrandom::u64().unwrap()
    ));
    std::fs::create_dir(&dir).unwrap();
    let owner_hash = formalys::auth::crypto::hash_password("owner-password-12").unwrap();
    let db = schema::initialize(
        &dir.join("web.db"),
        schema::Instance {
            name: "test",
            environment: "DEV",
            origin: ORIGIN,
        },
        |tx| {
            tx.execute(
                "INSERT INTO FW_AuthConfig(id, owner_email) VALUES(1,'owner@example.test')",
                [],
            )?;
            tx.execute(
                "INSERT INTO FW_Account(id, email, display_name) VALUES(1,'owner@example.test','Owner')",
                [],
            )?;
            tx.execute(
                "INSERT INTO FW_Credential(account_id, password_hash) VALUES(1, ?1)",
                [owner_hash],
            )?;
            tx.execute("INSERT INTO FW_InstanceOwner(id, account_id) VALUES(1,1)", [])?;
            Ok(())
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
    let owner = login(&app, "owner@example.test", "owner-password-12").await;
    for artifact in [
        json!({"kind":"app","name":"base","models":[{"name":"Custom","layer":"CUS"}]}),
        json!({"kind":"app","name":"sales","dependsOn":["base"],"models":[{"name":"Custom","layer":"CUS"}]}),
        json!({"kind":"table","name":"BASE_Unit","app":"base","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"}]}),
        json!({"kind":"function","name":"BASE_Fn","app":"base","model":"Custom","layer":"CUS","label":"Fn","code":"return { ok: true };","executionMode":"transactional"}),
        json!({"kind":"view","name":"BASE_View","app":"base","model":"Custom","layer":"CUS","source":{"table":"BASE_Unit","alias":"u"},"columns":[{"name":"name","expression":{"type":"field","ref":"u.name"}}]}),
        json!({"kind":"report","name":"BASE_Report","app":"base","model":"Custom","layer":"CUS","dataSource":"BASE_Unit","bands":[{"kind":"detail","height":20,"elements":[]}]}),
        json!({"kind":"app","name":"stock","models":[{"name":"Custom","layer":"CUS"}]}),
        json!({"kind":"table","name":"SALES_Customer","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"}]}),
        json!({"kind":"table","name":"STOCK_Item","app":"stock","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"}]}),
        json!({"kind":"function","name":"SALES_Fn","app":"sales","model":"Custom","layer":"CUS","label":"Fn","code":"return { ok: true };","executionMode":"transactional"}),
        json!({"kind":"function","name":"STOCK_Fn","app":"stock","model":"Custom","layer":"CUS","label":"Fn","code":"return { ok: true };","executionMode":"transactional"}),
        json!({"kind":"view","name":"SALES_View","app":"sales","model":"Custom","layer":"CUS","source":{"table":"SALES_Customer","alias":"c"},"columns":[{"name":"name","expression":{"type":"field","ref":"c.name"}}]}),
        json!({"kind":"view","name":"STOCK_View","app":"stock","model":"Custom","layer":"CUS","source":{"table":"STOCK_Item","alias":"i"},"columns":[{"name":"name","expression":{"type":"field","ref":"i.name"}}]}),
        json!({"kind":"report","name":"SALES_Report","app":"sales","model":"Custom","layer":"CUS","dataSource":"SALES_Customer","bands":[{"kind":"detail","height":20,"elements":[]}]}),
        json!({"kind":"report","name":"STOCK_Report","app":"stock","model":"Custom","layer":"CUS","dataSource":"STOCK_Item","bands":[{"kind":"detail","height":20,"elements":[]}]}),
        json!({"kind":"privilege","name":"SALES_All","app":"sales","model":"Custom","layer":"CUS","views":["SALES_View"],"reports":["SALES_Report"],"functions":["SALES_Fn"],"tablePermissions":[{"table":"SALES_Customer","read":true,"create":true,"update":true,"delete":true}]}),
        json!({"kind":"role","name":"SALES_Role","app":"sales","model":"Custom","layer":"CUS","privileges":["SALES_All"]}),
    ] {
        let (status, body, _) = send_cookie(
            &app,
            "POST",
            "/api/designer/artifacts",
            Some(&owner),
            Some(artifact),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let _ = send_cookie(
        &app,
        "POST",
        "/api/data/STOCK_Item",
        Some(&owner),
        Some(json!({"name":"B"})),
    )
    .await;

    let mut cookies = std::collections::HashMap::new();
    cookies.insert("owner", owner.clone());
    for (persona, roles, access) in [
        (
            "member_access",
            json!(["SALES_Role"]),
            json!([{"appName":"sales","canOpen":true,"canCustomize":false}]),
        ),
        (
            "open_only",
            json!([]),
            json!([{"appName":"sales","canOpen":true,"canCustomize":false}]),
        ),
        ("privilege_only", json!(["SALES_Role"]), json!([])),
        (
            "customize_only",
            json!([]),
            json!([{"appName":"sales","canOpen":false,"canCustomize":true}]),
        ),
        (
            "disabled",
            json!(["SALES_Role"]),
            json!([{"appName":"sales","canOpen":true,"canCustomize":false}]),
        ),
        ("app_admin", json!(["sales:admin"]), json!([])),
        ("app_admin_disabled", json!(["sales:admin"]), json!([])),
    ] {
        let password = format!("{persona}-password-12");
        let (status, created, _) = send_cookie(
            &app,
            "POST",
            "/api/system/security/users",
            Some(&owner),
            Some(json!({
                "email": format!("{persona}@example.test"),
                "password": password,
                "roles": roles,
                "appAccess": access
            })),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        let cookie = login(&app, &format!("{persona}@example.test"), &password).await;
        if persona.ends_with("disabled") {
            let _ = send_cookie(
                &app,
                "PATCH",
                &format!("/api/system/security/users/{}", created["id"]),
                Some(&owner),
                Some(json!({"enabled": false})),
            )
            .await;
        }
        cookies.insert(persona, cookie);
    }

    (app, dir, cookies)
}

#[tokio::test]
async fn permission_matrix_matches_the_expected_table() {
    let (app, dir, cookies) = matrix_app().await;
    let owner = cookies["owner"].clone();
    let mut cells = 0;
    for persona in PERSONAS {
        for action in ACTIONS {
            for app_name in APPS {
                cells += 1;
                let expect = expected(persona, action, app_name);
                let [table, report, view, function] = objects(app_name);
                let cookie = if *persona == "anonymous" {
                    None
                } else {
                    cookies.get(persona).map(String::as_str)
                };
                let (status, body, _) = match *action {
                    "read" => {
                        send_cookie(&app, "GET", &format!("/api/data/{table}"), cookie, None).await
                    }
                    "create" => {
                        send_cookie(
                            &app,
                            "POST",
                            &format!("/api/data/{table}"),
                            cookie,
                            Some(json!({"name":"N"})),
                        )
                        .await
                    }
                    "update" => {
                        let (_, created, _) = send_cookie(
                            &app,
                            "POST",
                            &format!("/api/data/{table}"),
                            Some(&owner),
                            Some(json!({"name":"U0"})),
                        )
                        .await;
                        send_cookie(
                            &app,
                            "PATCH",
                            &format!("/api/data/{table}/{}", created["id"]),
                            cookie,
                            Some(json!({"sys_version":1,"name":"U"})),
                        )
                        .await
                    }
                    "delete" => {
                        let (_, created, _) = send_cookie(
                            &app,
                            "POST",
                            &format!("/api/data/{table}"),
                            Some(&owner),
                            Some(json!({"name":"D0"})),
                        )
                        .await;
                        send_cookie(
                            &app,
                            "DELETE",
                            &format!("/api/data/{table}/{}", created["id"]),
                            cookie,
                            None,
                        )
                        .await
                    }
                    "report" => {
                        send_cookie(
                            &app,
                            "GET",
                            &format!("/api/report/{report}/pdf"),
                            cookie,
                            None,
                        )
                        .await
                    }
                    "view" => {
                        send_cookie(
                            &app,
                            "GET",
                            &format!("/api/views/{view}/data"),
                            cookie,
                            None,
                        )
                        .await
                    }
                    "export" => {
                        send_cookie(
                            &app,
                            "GET",
                            &format!("/api/data/{table}/export"),
                            cookie,
                            None,
                        )
                        .await
                    }
                    "lookup" => {
                        send_cookie(
                            &app,
                            "GET",
                            &format!("/api/data/{table}?lookup=1"),
                            cookie,
                            None,
                        )
                        .await
                    }
                    "function" => {
                        send_cookie(
                            &app,
                            "POST",
                            &format!("/api/action/{function}"),
                            cookie,
                            Some(json!({})),
                        )
                        .await
                    }
                    "design" => {
                        send_cookie(
                            &app,
                            "GET",
                            &format!("/api/designer/customization/table/{table}"),
                            cookie,
                            None,
                        )
                        .await
                    }
                    other => panic!("unknown action {other}"),
                };
                match expect {
                    Expect::Allow => assert!(
                        status.is_success(),
                        "{persona} {action} {app_name} => {status} {body}"
                    ),
                    Expect::Deny => assert_eq!(
                        status,
                        denial_status(persona, action),
                        "{persona} {action} {app_name} => {body}"
                    ),
                }
            }
        }
    }
    assert_eq!(cells, 9 * 10 * 3);

    // The role is read on every request, also for a session that is already open.
    let admin = cookies["app_admin"].clone();
    let (_, users, _) = send_cookie(
        &app,
        "GET",
        "/api/system/security/users",
        Some(&owner),
        None,
    )
    .await;
    let id = users["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|user| user["email"] == "app_admin@example.test")
        .unwrap()["id"]
        .clone();
    let (status, body, _) = send_cookie(
        &app,
        "PATCH",
        &format!("/api/system/security/users/{id}"),
        Some(&owner),
        Some(json!({"roles": []})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    for path in [
        "/api/data/SALES_Customer",
        "/api/data/SALES_Customer/export",
        "/api/report/SALES_Report/pdf",
        "/api/views/SALES_View/data",
    ] {
        let (status, body, _) = send_cookie(&app, "GET", path, Some(&admin), None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path} => {body}");
    }
    let (status, body, _) = send_cookie(
        &app,
        "POST",
        "/api/action/SALES_Fn",
        Some(&admin),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let _ = std::fs::remove_dir_all(dir);
}

/// Table, report, view and function of each column.
fn objects(app: &str) -> [&'static str; 4] {
    match app {
        "same" => ["SALES_Customer", "SALES_Report", "SALES_View", "SALES_Fn"],
        "other" => ["STOCK_Item", "STOCK_Report", "STOCK_View", "STOCK_Fn"],
        _ => ["BASE_Unit", "BASE_Report", "BASE_View", "BASE_Fn"],
    }
}

/// The identity routes, by access class: owner-only system routes, and routes
/// any signed-in person may use for their own account.
const IDENTITY_ROUTES: &[(&str, &str, &str, u16)] = &[
    ("GET", "/api/system/sign-in-policy", "owner", 200),
    ("PUT", "/api/system/sign-in-policy", "owner", 200),
    ("POST", "/api/system/sign-in-policy/test", "owner", 422),
    ("GET", "/api/account/identities", "signed_in", 200),
    ("POST", "/api/account/identities/link", "signed_in", 422),
    ("DELETE", "/api/account/identities/{id}", "signed_in", 404),
    (
        "POST",
        "/api/system/security/users/{id}/allow-sso-link",
        "owner",
        422,
    ),
    (
        "DELETE",
        "/api/system/security/users/{id}/identities/{identityId}",
        "owner",
        404,
    ),
];

/// The refusal each persona gets on an identity route, or None when the
/// persona may use it. Anonymous and disabled callers are refused at sign-in.
fn identity_expected(persona: &str, class: &str) -> Option<StatusCode> {
    match (persona, class) {
        ("anonymous" | "disabled" | "app_admin_disabled", _) => Some(StatusCode::UNAUTHORIZED),
        ("owner", _) => None,
        (_, "owner") => Some(StatusCode::FORBIDDEN),
        _ => None,
    }
}

#[tokio::test]
async fn identity_routes_follow_the_matrix() {
    let (app, dir, cookies) = matrix_app().await;
    for (method, template, class, allowed) in IDENTITY_ROUTES {
        let path = template.replace("{id}", "1").replace("{identityId}", "1");
        for persona in PERSONAS {
            let cookie = if *persona == "anonymous" {
                None
            } else {
                cookies.get(persona).map(String::as_str)
            };
            let (status, body, _) = send_cookie(&app, method, &path, cookie, Some(json!({}))).await;
            match identity_expected(persona, class) {
                Some(denial) => assert_eq!(
                    status, denial,
                    "{persona} {method} {template} => {status} {body}"
                ),
                // What the handler itself answers to an empty body: a broken
                // or unreached handler answers something else.
                None => assert_eq!(
                    status.as_u16(),
                    *allowed,
                    "{persona} {method} {template} => {status} {body}"
                ),
            }
        }
    }
    let _ = std::fs::remove_dir_all(dir);
}
