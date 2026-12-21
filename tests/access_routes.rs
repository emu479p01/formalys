//! Walk registered routes against the access-class declaration.
use axum::body::Body;
use axum::http::{Request, StatusCode};
use formalys::access::Environment;
use formalys::access::{AccessClass, RouteStatus, declared_routes};
use formalys::http::{app, state::*};
use formalys::schema;
use std::collections::HashSet;
use tower::ServiceExt;

const ORIGIN: &str = "https://forms.example.test";

fn registered_paths() -> HashSet<String> {
    let mut paths = HashSet::new();
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/http/routes");
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("rs") {
            continue;
        }
        let source = std::fs::read_to_string(path).unwrap();
        let mut rest = source.as_str();
        while let Some(start) = rest.find(".route(") {
            rest = &rest[start + 7..];
            let trimmed = rest.trim_start();
            if let Some(quoted) = trimmed.strip_prefix('"')
                && let Some(end) = quoted.find('"')
            {
                paths.insert(quoted[..end].to_string());
            }
        }
    }
    paths
}

#[test]
fn every_registered_route_has_an_access_class() {
    let declared: HashSet<_> = declared_routes()
        .iter()
        .filter(|route| route.status == RouteStatus::Built)
        .map(|route| route.path.to_string())
        .collect();
    for path in registered_paths() {
        assert!(
            declared.contains(&path),
            "route {path} has no access class declaration"
        );
    }
    for route in declared_routes() {
        if route.status == RouteStatus::Built {
            assert!(
                registered_paths().contains(route.path),
                "declared built route {} is not on the router",
                route.path
            );
        }
        let _ = route.class;
        let _ = AccessClass::Public;
    }
}

#[tokio::test]
async fn built_routes_have_a_denial_and_pending_routes_stay_unbuilt() {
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
        |_| Ok(()),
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
    for route in declared_routes() {
        let path = route
            .path
            .replace("{table}", "SALES_Customer")
            .replace("{id}", "1")
            .replace("{token}", "missing")
            .replace("{kind}", "table")
            .replace("{name}", "SALES_Customer")
            .replace("{app}", "sales")
            .replace("{model}", "Custom");
        let mut builder = Request::builder()
            .method(route.method)
            .uri(&path)
            .header("host", "forms.example.test");
        if route.method != "GET" {
            builder = builder
                .header("origin", ORIGIN)
                .header("content-type", "application/json");
        }
        let request = builder.body(Body::from("{}")).unwrap();
        let status = app.clone().oneshot(request).await.unwrap().status();
        match route.status {
            RouteStatus::Pending => {
                assert!(
                    !status.is_success(),
                    "pending {} {} must not succeed, got {status}",
                    route.method,
                    path
                );
            }
            RouteStatus::Built if route.class == AccessClass::Public => {}
            RouteStatus::Built if route.path == "/api/logout" => {
                assert!(
                    status == StatusCode::OK || status == StatusCode::UNAUTHORIZED,
                    "logout => {status}"
                );
            }
            RouteStatus::Built => {
                assert!(
                    status == StatusCode::UNAUTHORIZED
                        || status == StatusCode::FORBIDDEN
                        || status == StatusCode::CONFLICT
                        || status == StatusCode::NOT_FOUND,
                    "built {} {} => {status}",
                    route.method,
                    path
                );
            }
        }
    }
    let _ = std::fs::remove_dir_all(dir);
}
