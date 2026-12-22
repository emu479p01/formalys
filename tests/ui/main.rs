//! Test-only real-server harness for P12 Designer UI verification.
//!
//! Compiles ONLY under `cargo test`. Mounts the real `formalys::http::routes::all()`
//! (including every real `/api/designer/*` and `/ui/*` route) against a real SQLite
//! database, adding only a synthetic `Caller` extension and minimal shell bootstrap
//! endpoints (`/api/setup/status`, `/api/me`, `/api/metadata`, `/api/navigation/preferences`)
//! so Playwright can drive the real Designer UI end-to-end with zero mocks for designer routes.

use axum::{
    Json, Router,
    body::Body,
    extract::{Request, State},
    http::{HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use formalys::{
    access::Environment,
    auth::Caller,
    http::{
        error::ApiError,
        routes,
        state::{AppState, InstanceInfo},
    },
    meta, schema,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tokio::sync::Notify;
use tower::ServiceExt;

#[derive(Clone)]
struct HarnessState {
    app_state: AppState,
    caller: Arc<Mutex<Caller>>,
    locale: Arc<Mutex<String>>,
    shutdown: Arc<Notify>,
}

fn parse_env() -> Environment {
    match std::env::var("FORMALYS_E2E_ENV")
        .unwrap_or_else(|_| "DEV".into())
        .to_ascii_uppercase()
        .as_str()
    {
        "UAT" => Environment::Uat,
        "PROD" => Environment::Prod,
        _ => Environment::Dev,
    }
}

fn build_harness(dir: &std::path::Path, env: Environment) -> (Router, HarnessState) {
    let instance = schema::Instance {
        name: "designer-e2e",
        environment: env.as_str(),
        origin: "https://forms.example.test",
    };
    let db = schema::initialize(&dir.join("web.db"), instance, |_| Ok(())).unwrap();
    let info = InstanceInfo {
        name: "designer-e2e".into(),
        environment: env,
        origin: "https://forms.example.test".into(),
        state_dir: dir.to_path_buf(),
    };
    let app_state = AppState::new(info, db);
    let harness = HarnessState {
        app_state: app_state.clone(),
        caller: Arc::new(Mutex::new(Caller {
            account_id: 1,
            email: "owner@example.test".into(),
            is_owner: true,
            signed_in_at: 1_700_000_000,
        })),
        locale: Arc::new(Mutex::new("en".into())),
        shutdown: Arc::new(Notify::new()),
    };

    // Minimal shell bootstrap routes not owned by P3/P12, plus test control endpoints.
    // ZERO designer routes are mocked here; every /api/designer/* route comes from routes::all().
    // /api/setup/status, /api/me, and /api/me/locale are intercepted in inject_caller_and_headers
    // so routes::all() merges cleanly without overlapping auth::router().
    let bootstrap_routes = Router::new()
        .route("/api/metadata", get(metadata))
        .route("/api/navigation/preferences", get(nav_prefs))
        .route("/__test/caller", post(set_caller))
        .route("/__test/shutdown", post(trigger_shutdown))
        .with_state(harness.clone());

    let real_routes = routes::all(app_state.clone())
        .fallback(|| async { ApiError::not_found() })
        .with_state(app_state);

    let router = bootstrap_routes
        .merge(real_routes)
        .layer(middleware::from_fn_with_state(
            harness.clone(),
            inject_caller_and_headers,
        ));

    (router, harness)
}

async fn inject_caller_and_headers(
    State(harness): State<HarnessState>,
    mut req: Request,
    next: Next,
) -> Response {
    let caller = harness.caller.lock().unwrap().clone();
    req.extensions_mut().insert(caller);
    let path = req.uri().path().to_string();
    let method = req.method().clone();
    let is_api = path.starts_with("/api/");

    let mut res = match (method, path.as_str()) {
        (Method::GET, "/api/setup/status") => setup_status().await.into_response(),
        (Method::GET, "/api/me") => me(State(harness.clone())).await.into_response(),
        (Method::PATCH, "/api/me/locale") => {
            let bytes = axum::body::to_bytes(req.into_body(), 16 * 1024)
                .await
                .unwrap_or_default();
            match serde_json::from_slice::<LocaleBody>(&bytes) {
                Ok(body) => set_locale(State(harness.clone()), Json(body))
                    .await
                    .into_response(),
                Err(_) => ApiError::invalid("locale", "invalid locale body").into_response(),
            }
        }
        _ => next.run(req).await,
    };

    if is_api {
        res.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    res
}

async fn setup_status() -> Json<Value> {
    Json(json!({
        "required": false,
        "branding": { "title": "Formalys" },
        "signIn": {
            "password": true,
            "access": false,
            "oidc": false
        }
    }))
}

async fn me(State(harness): State<HarnessState>) -> Json<Value> {
    let c = harness.caller.lock().unwrap().clone();
    let locale = harness.locale.lock().unwrap().clone();
    let state_dir = harness.app_state.instance.state_dir.clone();
    let is_owner = c.is_owner;
    let account_id = c.account_id;
    let can_design = if is_owner {
        true
    } else {
        harness
            .app_state
            .db(move |db| {
                let store = meta::store_for(&state_dir);
                let registry = store
                    .rebuild(db)
                    .unwrap_or_else(|_| Arc::new(meta::Registry::empty()));
                Ok(registry.loaded_apps().into_iter().any(|app| {
                    formalys::access::app_grant(db, account_id, &app.name, is_owner).customize
                }))
            })
            .await
            .unwrap_or(false)
    };
    Json(json!({
        "id": c.account_id,
        "email": c.email,
        "displayName": if c.is_owner { "Instance Owner" } else { "Team Designer" },
        "locale": locale,
        "roles": if c.is_owner { json!(["FW_SystemAdminRole"]) } else { json!([]) },
        "isMasterAdmin": c.is_owner,
        "capabilities": {
            "designer": can_design,
            "maintenance": c.is_owner,
            "securityAdmin": c.is_owner,
            "myAccount": true
        }
    }))
}

#[derive(Deserialize)]
struct LocaleBody {
    locale: String,
}

async fn set_locale(
    State(harness): State<HarnessState>,
    Json(body): Json<LocaleBody>,
) -> Json<Value> {
    *harness.locale.lock().unwrap() = body.locale.clone();
    Json(json!({ "ok": true, "locale": body.locale }))
}

async fn nav_prefs() -> Json<Value> {
    Json(json!({ "favorites": [], "recent": [] }))
}

async fn metadata(State(harness): State<HarnessState>) -> Json<Value> {
    let locale = harness.locale.lock().unwrap().clone();
    let caller = harness.caller.lock().unwrap().clone();
    let is_owner = caller.is_owner;
    let account_id = caller.account_id;
    let state_dir = harness.app_state.instance.state_dir.clone();
    let (apps, forms) = harness
        .app_state
        .db(move |db| {
            let store = meta::store_for(&state_dir);
            let registry = store
                .rebuild(db)
                .unwrap_or_else(|_| Arc::new(meta::Registry::empty()));
            let loaded_apps: Vec<Value> = registry
                .loaded_apps()
                .into_iter()
                .map(|app| {
                    let menus: Vec<Value> = registry
                        .all_menus()
                        .into_iter()
                        .filter(|m| m.app.as_deref() == Some(app.name.as_str()))
                        .map(|m| serde_json::to_value(m).unwrap())
                        .collect();
                    let can_customize = is_owner
                        || formalys::access::app_grant(db, account_id, &app.name, is_owner)
                            .customize;
                    json!({
                        "name": app.name,
                        "label": app.label.unwrap_or_else(|| app.name.clone()),
                        "models": app.models.unwrap_or_default(),
                        "menus": menus,
                        "canCustomize": can_customize,
                    })
                })
                .collect();
            let loaded_forms: Vec<Value> = registry
                .all_forms()
                .into_iter()
                .map(|f| json!({ "name": f.name, "label": f.label.as_deref().unwrap_or(&f.name) }))
                .collect();
            Ok((loaded_apps, loaded_forms))
        })
        .await
        .unwrap_or_default();

    let can_design = is_owner || apps.iter().any(|a| a["canCustomize"] == true);
    Json(json!({
        "branding": { "title": "Formalys" },
        "capabilities": {
            "designer": can_design,
            "maintenance": is_owner,
            "securityAdmin": is_owner
        },
        "apps": apps,
        "forms": forms,
        "frameworkMenus": [],
        "locale": locale,
        "availableLocales": ["en", "th"],
        "uiMessages": {}
    }))
}

#[derive(Deserialize)]
struct CallerBody {
    #[serde(rename = "accountId")]
    account_id: Option<i64>,
    email: Option<String>,
    #[serde(rename = "isOwner")]
    is_owner: bool,
    #[serde(rename = "customizeApps", default)]
    customize_apps: Vec<String>,
}

async fn set_caller(
    State(harness): State<HarnessState>,
    Json(body): Json<CallerBody>,
) -> Json<Value> {
    let account_id = {
        let mut c = harness.caller.lock().unwrap();
        if let Some(id) = body.account_id {
            c.account_id = id;
        }
        c.is_owner = body.is_owner;
        if let Some(email) = body.email {
            c.email = email;
        }
        c.account_id
    };
    let apps = body.customize_apps;
    if !apps.is_empty() {
        let _ = harness
            .app_state
            .db(move |db| {
                for app in apps {
                    let _ = db.execute(
                        "INSERT INTO FW_AppAccess(account_id, app, can_open, can_customize) VALUES(?1, ?2, 0, 1)
                         ON CONFLICT(account_id, app) DO UPDATE SET can_customize=1",
                        rusqlite::params![account_id, app],
                    );
                }
                Ok(())
            })
            .await;
    }
    Json(json!({ "ok": true }))
}

async fn trigger_shutdown(State(harness): State<HarnessState>) -> Json<Value> {
    harness.shutdown.notify_waiters();
    Json(json!({ "ok": true }))
}

fn temp_state_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "formalys-ui-{tag}-{:016x}",
        getrandom::u64().unwrap()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[tokio::test]
async fn designer_real_server_smoke_and_optional_e2e_listener() {
    let env = parse_env();
    let dir = temp_state_dir("designer");
    let (router, harness) = build_harness(&dir, env);

    // When FORMALYS_DESIGNER_E2E_SERVE=1 is set (by tests/ui/e2e_designer.py), bind
    // an ephemeral localhost port and serve the real src/http routes until shutdown.
    if std::env::var("FORMALYS_DESIGNER_E2E_SERVE").as_deref() == Ok("1") {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        println!("READY http://{addr}");
        let shutdown = harness.shutdown.clone();
        axum::serve(listener, router)
            .with_graceful_shutdown(async move {
                shutdown.notified().await;
            })
            .await
            .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        return;
    }

    // Standard `cargo test` smoke test: verifies embedded designer assets + real designer API routes.
    for path in [
        "/designer",
        "/designer/wizard",
        "/designer/packages",
        "/designer/orphans",
        "/ui/designer/designer.js",
        "/ui/designer/designer.css",
        "/ui/designer/model.js",
        "/ui/designer/changeFlow.js",
        "/ui/designer/schemaEditor.js",
        "/ui/designer/editorsCore.js",
        "/ui/designer/editorsSecondary.js",
        "/ui/designer/wizard.js",
        "/ui/designer/packages.js",
    ] {
        let res = router
            .clone()
            .oneshot(Request::get(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK, "expected 200 for {path}");
    }

    // Verify real /api/designer/capabilities returns all 27 artifact schemas from EMU-schema.json
    let cap_res = router
        .clone()
        .oneshot(
            Request::get("/api/designer/capabilities")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cap_res.status(), StatusCode::OK);
    let body = axum::body::to_bytes(cap_res.into_body(), 2 * 1024 * 1024)
        .await
        .unwrap();
    let cap: Value = serde_json::from_slice(&body).unwrap();
    let variants = cap["schemas"]["artifact"]["anyOf"].as_array().unwrap();
    assert_eq!(
        variants.len(),
        27,
        "expected all 27 artifact kinds in capabilities schema"
    );

    // Verify real /api/designer/snapshot responds cleanly
    let snap_res = router
        .clone()
        .oneshot(
            Request::get("/api/designer/snapshot")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(snap_res.status(), StatusCode::OK);

    let _ = std::fs::remove_dir_all(&dir);
}
