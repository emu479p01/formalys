use crate::http::state::AppState;
use axum::{Json, Router, extract::State, routing::get};
use serde_json::{Value, json};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/context", get(context))
        .route("/api/health", get(|| async { Json(json!({"ok": true})) }))
}

async fn context(State(state): State<AppState>) -> Json<Value> {
    let i = &state.instance;
    Json(json!({"instance": i.name, "env": i.environment.as_str(), "origin": i.origin}))
}
