//! One denial per data route, plus unauthenticated access.
use axum::body::Body;
use axum::http::{Request, StatusCode};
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
fn member() -> Caller {
    Caller {
        account_id: 2,
        email: "member@example.test".into(),
        is_owner: false,
        signed_in_at: 1,
    }
}

fn harness() -> (std::path::PathBuf, axum::Router) {
    let dir =
        std::env::temp_dir().join(format!("formalys-deny-{:032x}", getrandom::u64().unwrap()));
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
                "INSERT INTO FW_Account(id, email, display_name) VALUES(1,'owner@example.test','Owner');
                 INSERT INTO FW_InstanceOwner(id, account_id) VALUES(1,1);
                 INSERT INTO FW_AuthConfig(id, owner_email) VALUES(1,'owner@example.test');",
            )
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
    (dir, app)
}

async fn send(
    app: &axum::Router,
    method: &str,
    path: &str,
    caller: Option<Caller>,
    body: Option<Value>,
) -> StatusCode {
    let mut builder = Request::builder()
        .method(method)
        .uri(path)
        .header("host", "forms.example.test");
    if method != "GET" {
        builder = builder
            .header("origin", ORIGIN)
            .header("content-type", "application/json");
    }
    let mut request = builder
        .body(
            body.map(|value| Body::from(value.to_string()))
                .unwrap_or_else(Body::empty),
        )
        .unwrap();
    if let Some(caller) = caller {
        request.extensions_mut().insert(caller);
    }
    app.clone().oneshot(request).await.unwrap().status()
}

#[tokio::test]
async fn every_data_route_denies_anonymous_and_non_owner() {
    let (dir, app) = harness();
    for artifact in [
        json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
        json!({"kind":"table","name":"SALES_Customer","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"}]}),
    ] {
        assert_eq!(
            send(
                &app,
                "POST",
                "/api/designer/artifacts",
                Some(owner()),
                Some(artifact)
            )
            .await,
            StatusCode::CREATED
        );
    }
    let _ = send(
        &app,
        "POST",
        "/api/data/SALES_Customer",
        Some(owner()),
        Some(json!({"name":"A"})),
    )
    .await;

    let routes = [
        ("GET", "/api/data/SALES_Customer", None),
        ("GET", "/api/data/SALES_Customer/1", None),
        (
            "POST",
            "/api/data/SALES_Customer",
            Some(json!({"name":"B"})),
        ),
        (
            "PATCH",
            "/api/data/SALES_Customer/1",
            Some(json!({"sys_version":1,"name":"C"})),
        ),
        ("DELETE", "/api/data/SALES_Customer/1", None),
        (
            "POST",
            "/api/data/SALES_Customer/drafts",
            Some(json!({"name":"D"})),
        ),
        (
            "POST",
            "/api/data/SALES_Customer/drafts/missing/save",
            Some(json!({"name":"E"})),
        ),
        ("GET", "/api/data/SALES_Customer?lookup=1", None),
        ("GET", "/api/data/SALES_Customer/filters", None),
        (
            "POST",
            "/api/data/SALES_Customer/filters",
            Some(json!({"name":"mine","query":{}})),
        ),
    ];
    for (method, path, body) in routes {
        assert_eq!(
            send(&app, method, path, None, body.clone()).await,
            StatusCode::UNAUTHORIZED,
            "{method} {path}"
        );
        assert_eq!(
            send(&app, method, path, Some(member()), body).await,
            StatusCode::NOT_FOUND,
            "{method} {path}"
        );
    }
    let _ = std::fs::remove_dir_all(dir);
}
