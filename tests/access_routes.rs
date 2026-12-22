//! Walk the declared route table against the real router and access classes.
use axum::body::Body;
use axum::http::{Request, StatusCode};
use formalys::access::Environment;
use formalys::access::{AccessClass, RouteStatus, declared_routes};
use formalys::auth::Caller;
use formalys::http::{app, state::*};
use formalys::schema;
use serde_json::json;
use std::collections::HashSet;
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

fn fill(path: &str) -> String {
    path.replace("{table}", "SALES_Customer")
        .replace("{id}", "1")
        .replace("{token}", "missing")
        .replace("{kind}", "table")
        .replace("{name}", "SALES_Customer")
        .replace("{app}", "sales")
        .replace("{model}", "Custom")
        .replace("{entity}", "SALES_Customer")
        .replace("{archiveId}", "1")
        .replace("{attachmentId}", "1")
        .replace("{jobId}", "1")
        .replace("{family}", "Noto")
        .replace("{variant}", "regular")
        .replace("{menuName}", "SALES_Menu")
        .replace("{itemId}", "c")
        .replace("{identityId}", "1")
}

async fn send(app: &axum::Router, method: &str, path: &str, caller: Option<Caller>) -> StatusCode {
    send_body(app, method, path, caller, "{}").await
}

async fn send_body(
    app: &axum::Router,
    method: &str,
    path: &str,
    caller: Option<Caller>,
    body: &str,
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
    let mut request = builder.body(Body::from(body.to_string())).unwrap();
    if let Some(caller) = caller {
        request.extensions_mut().insert(caller);
    }
    app.clone().oneshot(request).await.unwrap().status()
}

fn api_csv_pairs() -> HashSet<(String, String)> {
    route_pairs("tests/parity/reference/inputs/API.csv")
}

/// API.csv routes moved to a later version, each with its reason.
fn deferred_pairs() -> HashSet<(String, String)> {
    route_pairs("tests/parity/mapping/deferred_routes.csv")
}

fn route_pairs(file: &str) -> HashSet<(String, String)> {
    let text = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(file))
        .unwrap();
    text.lines()
        .skip(1)
        .filter(|line| !line.is_empty())
        .map(|line| {
            let line = line.trim_start_matches('\u{feff}');
            let mut parts = line.split(',');
            let method = parts.next().unwrap().to_string();
            let path = parts
                .next()
                .unwrap()
                .split('/')
                .map(|part| {
                    if let Some(name) = part.strip_prefix(':') {
                        format!("{{{name}}}")
                    } else {
                        part.to_string()
                    }
                })
                .collect::<Vec<_>>()
                .join("/");
            (method, path)
        })
        .collect()
}

#[test]
fn every_api_csv_row_has_an_access_class() {
    let declared: HashSet<_> = declared_routes()
        .iter()
        .map(|route| (route.method.to_string(), route.path.to_string()))
        .collect();
    let deferred = deferred_pairs();
    for pair in &deferred {
        assert!(
            !declared.contains(pair),
            "deferred route {} {} is still declared",
            pair.0,
            pair.1
        );
    }
    for pair in api_csv_pairs().difference(&deferred) {
        assert!(
            declared.contains(pair),
            "API.csv route {} {} has no access class",
            pair.0,
            pair.1
        );
    }
}

#[tokio::test]
async fn built_routes_deny_the_persona_below_the_line_and_pending_stay_404() {
    let dir = std::env::temp_dir().join(format!(
        "formalys-routes-{:032x}",
        getrandom::u64().unwrap()
    ));
    std::fs::create_dir(&dir).unwrap();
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
            tx.execute("INSERT INTO FW_InstanceOwner(id, account_id) VALUES(1,1)", [])?;
            tx.execute(
                "INSERT INTO FW_Account(id, email, display_name) VALUES(2,'member@example.test','Member')",
                [],
            )?;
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
    let _ = send(&app, "POST", "/api/designer/artifacts", Some(owner())).await;
    for artifact in [
        json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
        json!({"kind":"table","name":"SALES_Customer","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"}]}),
    ] {
        let builder = Request::builder()
            .method("POST")
            .uri("/api/designer/artifacts")
            .header("host", "forms.example.test")
            .header("origin", ORIGIN)
            .header("content-type", "application/json");
        let mut request = builder.body(Body::from(artifact.to_string())).unwrap();
        request.extensions_mut().insert(owner());
        let status = app.clone().oneshot(request).await.unwrap().status();
        assert_eq!(status, StatusCode::CREATED);
        let _ = builder;
    }
    // Seed SALES_Customer id 1 so the member's row routes reach Engine::enter
    // and a missing row cannot explain the refusal.
    let seeded = send_body(
        &app,
        "POST",
        "/api/data/SALES_Customer",
        Some(owner()),
        "{\"name\":\"Seed\"}",
    )
    .await;
    assert_eq!(seeded, StatusCode::CREATED);
    let rows: i64 = rusqlite::Connection::open(dir.join("web.db"))
        .unwrap()
        .query_row(
            "SELECT count(*) FROM SALES_Customer WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(rows, 1);
    for route in declared_routes() {
        let path = fill(route.path);
        match route.status {
            RouteStatus::Pending => {
                let status = send(&app, route.method, &path, Some(owner())).await;
                assert_eq!(
                    status,
                    StatusCode::NOT_FOUND,
                    "pending {} {} => {status}",
                    route.method,
                    path
                );
            }
            RouteStatus::Built if route.class == AccessClass::Public => {}
            RouteStatus::Built => {
                let anonymous = send(&app, route.method, &path, None).await;
                if route.class != AccessClass::Public {
                    assert_eq!(
                        anonymous,
                        StatusCode::UNAUTHORIZED,
                        "anonymous {} {} => {anonymous}",
                        route.method,
                        path
                    );
                }
                match route.class {
                    AccessClass::Owner => {
                        let body = if route.path == "/api/invites" {
                            "{\"email\":\"guest@example.test\"}"
                        } else {
                            "{}"
                        };
                        let status =
                            send_body(&app, route.method, &path, Some(member()), body).await;
                        assert_eq!(
                            status,
                            StatusCode::FORBIDDEN,
                            "non-owner {} {} => {status}",
                            route.method,
                            path
                        );
                    }
                    AccessClass::AppData | AccessClass::AppDesign => {
                        let status = send(&app, route.method, &path, Some(member())).await;
                        assert!(
                            matches!(status, StatusCode::FORBIDDEN | StatusCode::NOT_FOUND),
                            "no-grant {} {} => {status}",
                            route.method,
                            path
                        );
                    }
                    AccessClass::SignedIn | AccessClass::Public => {}
                }
            }
        }
    }
    assert_eq!(
        send(&app, "HEAD", "/api/health", Some(owner())).await,
        StatusCode::NOT_FOUND
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// Every identity route w1 added must be declared, or the router answers 404
/// before its handler runs. Each route is reached: anonymous gets 401 and a
/// signed-in member gets 403 on owner routes, never 404.
#[tokio::test]
async fn identity_routes_are_declared_and_reached() {
    let dir = std::env::temp_dir().join(format!(
        "formalys-identity-routes-{:032x}",
        getrandom::u64().unwrap()
    ));
    std::fs::create_dir(&dir).unwrap();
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
            tx.execute("INSERT INTO FW_InstanceOwner(id, account_id) VALUES(1,1)", [])?;
            tx.execute(
                "INSERT INTO FW_Account(id, email, display_name) VALUES(2,'member@example.test','Member')",
                [],
            )?;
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
    let identity_routes = [
        ("GET", "/api/system/sign-in-policy", AccessClass::Owner),
        ("PUT", "/api/system/sign-in-policy", AccessClass::Owner),
        (
            "POST",
            "/api/system/sign-in-policy/test",
            AccessClass::Owner,
        ),
        ("GET", "/api/account/identities", AccessClass::SignedIn),
        (
            "POST",
            "/api/account/identities/link",
            AccessClass::SignedIn,
        ),
        (
            "DELETE",
            "/api/account/identities/{id}",
            AccessClass::SignedIn,
        ),
        (
            "POST",
            "/api/system/security/users/{id}/allow-sso-link",
            AccessClass::Owner,
        ),
        (
            "DELETE",
            "/api/system/security/users/{id}/identities/{identityId}",
            AccessClass::Owner,
        ),
    ];
    for (method, template, class) in identity_routes {
        let declared = declared_routes()
            .iter()
            .find(|route| route.method == method && route.path == template)
            .unwrap_or_else(|| panic!("{method} {template} is not declared"));
        let path = fill(template);
        assert_eq!(declared.class, class, "{method} {path} has the wrong class");
        assert_eq!(declared.status, RouteStatus::Built, "{method} {template}");
        let anonymous = send(&app, method, &path, None).await;
        assert_eq!(
            anonymous,
            StatusCode::UNAUTHORIZED,
            "anonymous {method} {path} => {anonymous}"
        );
        if class == AccessClass::Owner {
            let status = send(&app, method, &path, Some(member())).await;
            assert_eq!(
                status,
                StatusCode::FORBIDDEN,
                "member {method} {path} => {status}"
            );
        }
    }
    let _ = std::fs::remove_dir_all(dir);
}
