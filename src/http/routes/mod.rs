//! One file per area. Each area registers only its own routes.
use crate::http::state::AppState;
use axum::Router;

mod actions;
mod ai;
mod auth;
mod data;
mod designer;
mod exchange;
mod integrations;
mod output;
mod packages;
mod ui;
mod updates;
mod users;

pub fn all() -> Router<AppState> {
    Router::new()
        .merge(pending_from_table())
        .merge(actions::router())
        .merge(ai::router())
        .merge(auth::router())
        .merge(data::router())
        .merge(designer::router())
        .merge(exchange::router())
        .merge(integrations::router())
        .merge(output::router())
        .merge(packages::router())
        .merge(ui::router())
        .merge(updates::router())
        .merge(users::router())
}

fn pending_from_table() -> Router<AppState> {
    use axum::routing::{MethodRouter, delete, get, patch, post, put};
    use std::collections::BTreeMap;
    let mut grouped: BTreeMap<&str, MethodRouter<AppState>> = BTreeMap::new();
    for route in crate::access::classes::pending_routes() {
        if route.path.starts_with("/api/data/") {
            continue;
        }
        let method_router = match route.method {
            "GET" => get(pending_not_found),
            "POST" => post(pending_not_found),
            "PUT" => put(pending_not_found),
            "PATCH" => patch(pending_not_found),
            "DELETE" => delete(pending_not_found),
            _ => axum::routing::any(pending_not_found),
        };
        grouped
            .entry(route.path)
            .and_modify(|existing| *existing = existing.clone().merge(method_router.clone()))
            .or_insert(method_router);
    }
    let mut router = Router::new();
    for (path, methods) in grouped {
        router = router.route(path, methods);
    }
    router
}

async fn pending_not_found() -> crate::http::error::ApiError {
    crate::http::error::ApiError::not_found()
}
