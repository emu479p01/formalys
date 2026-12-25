//! One file per area. Each area registers only its own routes.
use crate::access::{AccessClass, RouteStatus, declared_routes};
use crate::auth::Caller;
use crate::http::{error::ApiError, state::AppState};
use axum::{
    Router,
    extract::{MatchedPath, Request, State},
    middleware::{self, Next},
    response::{IntoResponse, Response},
};

mod actions;
pub(crate) mod ai;
pub(crate) mod ai_chat;
pub(crate) mod ai_data;
mod auth;
mod backups;
pub(crate) mod data;
mod designer;
mod exchange;
mod integrations;
mod output;
mod packages;
mod sysinfo;
mod system;
mod ui;
mod updates;
mod users;

pub use exchange::{run_scheduled_entity, start_background};

pub fn all(state: AppState) -> Router<AppState> {
    Router::new()
        .merge(pending_from_table())
        .merge(actions::router())
        .merge(ai::router())
        .merge(ai_data::router())
        .merge(
            ai_chat::router().route_layer(middleware::from_fn_with_state(
                state.clone(),
                ai_chat::dev_only,
            )),
        )
        .merge(auth::router())
        .merge(backups::router())
        .merge(data::router())
        .merge(designer::router())
        .merge(exchange::router())
        .merge(integrations::router())
        .merge(output::router())
        .merge(packages::router())
        .merge(sysinfo::router())
        .merge(system::router())
        .merge(ui::router())
        .merge(updates::router())
        .merge(users::router())
        .route_layer(middleware::from_fn_with_state(state, declared_access))
}

fn pending_from_table() -> Router<AppState> {
    use axum::routing::{MethodRouter, delete, get, patch, post, put};
    use std::collections::BTreeMap;
    let mut grouped: BTreeMap<&str, MethodRouter<AppState>> = BTreeMap::new();
    for route in crate::access::classes::pending_routes() {
        let method_router = match route.method {
            "GET" => get(pending_not_found),
            "POST" => post(pending_not_found),
            "PUT" => put(pending_not_found),
            "PATCH" => patch(pending_not_found),
            "DELETE" => delete(pending_not_found),
            method => panic!("Unsupported declared method {method}"),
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

/// A route without a declared method and template can never reach a handler.
/// Area handlers still enforce resource-specific grants in their transactions.
async fn declared_access(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let Some(path) = req.extensions().get::<MatchedPath>() else {
        return ApiError::not_found().into_response();
    };
    let Some(route) = declared_routes()
        .iter()
        .find(|route| route.path == path.as_str() && route.method == req.method().as_str())
    else {
        return ApiError::not_found().into_response();
    };
    if route.status == RouteStatus::Pending || route.class == AccessClass::Public {
        return next.run(req).await;
    }
    let Some(caller) = req.extensions().get::<Caller>() else {
        // A view token is checked by the view handler itself.
        if route.path.starts_with("/api/views/")
            && req
                .headers()
                .contains_key(axum::http::header::AUTHORIZATION)
        {
            return next.run(req).await;
        }
        return ApiError::unauthenticated().into_response();
    };
    let account_id = caller.account_id;
    let owner_hint = caller.is_owner;
    if matches!(route.class, AccessClass::Owner | AccessClass::AppDesign) {
        let result = state
            .db(move |db| {
                let enabled = crate::access::account_enabled(db, account_id);
                let owner = enabled
                    && owner_hint
                    && crate::auth::store::is_owner(db, account_id)
                        .map_err(|_| ApiError::internal())?;
                let allowed = match route.class {
                    AccessClass::Owner => owner,
                    AccessClass::AppDesign => {
                        owner || crate::access::has_any_customize(db, account_id, false)
                    }
                    _ => false,
                };
                if !allowed {
                    crate::access::record_audit(
                        db,
                        Some(account_id),
                        crate::access::ActorVia::Session,
                        "",
                        route.path,
                        "denied",
                    )
                    .map_err(|_| ApiError::internal())?;
                    return Err(ApiError::forbidden());
                }
                Ok(())
            })
            .await;
        if let Err(error) = result {
            return error.into_response();
        }
    }
    next.run(req).await
}
