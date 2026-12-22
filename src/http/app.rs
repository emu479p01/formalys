//! Assemble the 1.0 server. Request order: origin guard, identity, route.
use crate::http::{error::ApiError, guard, limits, routes, state::AppState};
use axum::{
    Router,
    extract::{DefaultBodyLimit, Request, State},
    http::{HeaderValue, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
};

pub fn build(state: AppState) -> Router {
    routes::all(state.clone())
        .fallback(|| async { ApiError::not_found() })
        .layer(DefaultBodyLimit::max(limits::SMALL_JSON))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            crate::auth::identify,
        ))
        .layer(middleware::from_fn_with_state(state.clone(), boundary))
        .with_state(state)
}

async fn boundary(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let checked = guard::check_browser_origin(
        &state.instance.origin,
        req.method(),
        req.uri(),
        req.headers(),
    );
    let api = req.uri().path().starts_with("/api/");
    let mut response = match checked {
        Ok(()) => next.run(req).await,
        Err(message) => {
            ApiError::new(axum::http::StatusCode::FORBIDDEN, "origin", message).into_response()
        }
    };
    let headers = response.headers_mut();
    // The font files set their own private lifetime.
    if api && !headers.contains_key(header::CACHE_CONTROL) {
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response
}
