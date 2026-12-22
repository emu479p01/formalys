//! The assembled 1.0 router, before sign-in exists.
use axum::{body::Body, http::Request};
use formalys::{
    access::Environment,
    http::{app, state::*},
    schema,
};
use tower::ServiceExt;

const ORIGIN: &str = "https://forms.example.test";

fn server(dir: &std::path::Path) -> axum::Router {
    let instance = schema::Instance {
        name: "test",
        environment: "DEV",
        origin: ORIGIN,
    };
    let db = schema::initialize(&dir.join("web.db"), instance, |_| Ok(())).unwrap();
    let info = InstanceInfo {
        name: "test".into(),
        environment: Environment::Dev,
        origin: ORIGIN.into(),
        state_dir: dir.into(),
    };
    app::build(AppState::new(info, db))
}

#[tokio::test]
async fn public_context_is_minimal_and_the_origin_is_enforced() {
    let dir = std::env::temp_dir().join(format!("formalys-{:032x}", getrandom::u64().unwrap()));
    std::fs::create_dir(&dir).unwrap();
    let app = server(&dir);
    let send = |host: &str, path: &str| {
        let req = Request::get(path)
            .header("host", host)
            .body(Body::empty())
            .unwrap();
        app.clone().oneshot(req)
    };
    let ok = send("forms.example.test", "/api/context").await.unwrap();
    assert_eq!(ok.status(), 200);
    assert_eq!(ok.headers()["cache-control"], "no-store");
    let body = axum::body::to_bytes(ok.into_body(), 4096).await.unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
        serde_json::json!({"instance": "test", "env": "DEV", "origin": ORIGIN})
    );
    let other = send("other.example.test", "/api/context").await.unwrap();
    assert_eq!(other.status(), 403);
    let missing = send("forms.example.test", "/api/nothing").await.unwrap();
    assert_eq!(missing.status(), 404);
    std::fs::remove_dir_all(dir).unwrap();
}
