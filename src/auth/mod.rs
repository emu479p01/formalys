//! Account identity. Areas receive a `Caller` and never read cookies.
pub mod access;
pub mod cookie;
pub mod crypto;
pub mod http;
pub mod jwks;
pub mod oidc;
pub mod store;

use crate::http::{
    error::{ApiError, ApiResult},
    guard,
    state::AppState,
};
use axum::{
    extract::{FromRequestParts, Request, State},
    http::{StatusCode, request::Parts},
    middleware::Next,
    response::{IntoResponse, Response},
};
use store::Mode;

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

fn public_path(path: &str) -> bool {
    matches!(path, "/api/health" | "/api/context")
}

/// Resolve the caller before routing.
pub async fn identify(State(state): State<AppState>, mut req: Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    if public_path(&path) {
        return next.run(req).await;
    }
    let headers = req.headers().clone();
    let config = match state.db(|db| Ok(store::load_config(db)?)).await {
        Ok(config) => config,
        Err(_) => return ApiError::internal().into_response(),
    };
    let Some(config) = config else {
        return next.run(req).await;
    };

    if config.mode == Mode::Access {
        let Some(assertion) = guard::single(
            &headers,
            axum::http::HeaderName::from_static("cf-access-jwt-assertion"),
        ) else {
            return ApiError::unauthenticated().into_response();
        };
        let assertion = assertion.to_string();
        let http = http::client_for(&state.instance.state_dir);
        let config_clone = config.clone();
        let verified = tokio::task::spawn_blocking(move || {
            access::verify_assertion(http.as_ref(), &config_clone, &assertion)
        })
        .await;
        let identity = match verified {
            Ok(Ok(identity)) => identity,
            _ => return ApiError::unauthenticated().into_response(),
        };
        req.extensions_mut().insert(identity.clone());
        let token = cookie::read_cookie(&headers, cookie::SESSION_COOKIE).map(str::to_string);
        let resolved = state
            .db(move |db| {
                resolve_access_caller(db, &identity, token.as_deref()).map_err(ApiError::from)
            })
            .await;
        match resolved {
            Ok(Some(caller)) => {
                req.extensions_mut().insert(caller);
            }
            Ok(None) => {}
            Err(_) => return ApiError::internal().into_response(),
        }
        return next.run(req).await;
    }

    if let Some(token) = cookie::read_cookie(&headers, cookie::SESSION_COOKIE).map(str::to_string) {
        let resolved = state
            .db(move |db| resolve_session_caller(db, &token).map_err(ApiError::from))
            .await;
        match resolved {
            Ok(Some(caller)) => {
                req.extensions_mut().insert(caller);
            }
            Ok(None) => {}
            Err(_) => return ApiError::internal().into_response(),
        }
    }
    next.run(req).await
}

fn resolve_session_caller(
    db: &rusqlite::Connection,
    token: &str,
) -> rusqlite::Result<Option<Caller>> {
    let Some(session) = store::lookup_session(db, token)? else {
        return Ok(None);
    };
    Ok(Some(Caller {
        account_id: session.account.id,
        email: session.account.email,
        is_owner: store::is_owner(db, session.account.id)?,
        signed_in_at: session.signed_in_at,
    }))
}

fn resolve_access_caller(
    db: &rusqlite::Connection,
    identity: &access::AccessIdentity,
    token: Option<&str>,
) -> rusqlite::Result<Option<Caller>> {
    let Some(token) = token else {
        return Ok(None);
    };
    let Some(session) = store::lookup_session(db, token)? else {
        return Ok(None);
    };
    let same = session.issuer.as_deref() == Some(identity.issuer.as_str())
        && session.subject.as_deref() == Some(identity.subject.as_str())
        && session.account.email == identity.email;
    if !same {
        store::delete_session(db, token)?;
        store::audit(
            db,
            Some(session.account.id),
            "session.identity_change",
            "denied",
        );
        return Ok(None);
    }
    Ok(Some(Caller {
        account_id: session.account.id,
        email: session.account.email,
        is_owner: store::is_owner(db, session.account.id)?,
        signed_in_at: session.signed_in_at,
    }))
}

pub fn json_error(status: StatusCode, code: &'static str, message: &'static str) -> ApiError {
    ApiError::new(status, code, message)
}

pub fn require_mode(config: &store::AuthConfig, mode: Mode) -> ApiResult<()> {
    if config.mode == mode {
        Ok(())
    } else {
        Err(ApiError::conflict(
            "wrong_mode",
            "This sign-in mode is not enabled",
        ))
    }
}

pub fn fresh_sign_in(caller: &Caller) -> ApiResult<()> {
    if crypto::now() - caller.signed_in_at <= crypto::FRESH_SIGNIN_SECS {
        Ok(())
    } else {
        Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "reauth_required",
            "Sign in again to continue",
        ))
    }
}
