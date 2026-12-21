//! Account identity. Areas receive a `Caller` and never read cookies.
use crate::http::{error::ApiError, state::AppState};
use axum::{
    extract::{FromRequestParts, Request, State},
    http::request::Parts,
    middleware::Next,
    response::Response,
};

/// The verified account for this request. Only `identify` inserts it.
/// Grants are read from the database per request, never from here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caller {
    pub account_id: i64,
    pub email: String,
    pub is_owner: bool,
    /// Unix time of the last interactive sign-in, for sensitive operations.
    pub signed_in_at: i64,
}

impl<S: Send + Sync> FromRequestParts<S> for Caller {
    type Rejection = ApiError;
    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, ApiError> {
        parts
            .extensions
            .get::<Self>()
            .cloned()
            .ok_or_else(ApiError::unauthenticated)
    }
}

/// Resolve the caller before routing. Until sign-in exists nobody is identified,
/// so every handler that asks for a `Caller` answers 401.
pub async fn identify(State(_state): State<AppState>, req: Request, next: Next) -> Response {
    next.run(req).await
}
