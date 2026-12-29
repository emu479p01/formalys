//! Account identity. Areas receive a `Caller` and never read cookies.
pub mod access;
pub mod client_address;
pub mod cookie;
pub mod crypto;
pub mod gate;
pub mod http;
pub mod jwks;
pub mod oidc;
pub mod recheck;
pub mod store;

use crate::http::{
    error::{ApiError, ApiResult},
    guard,
    state::AppState,
};
use axum::{
    extract::{FromRequestParts, Request, State},
    http::{StatusCode, header, request::Parts},
    middleware::Next,
    response::{IntoResponse, Response},
};
use store::{AuthConfig, SessionVia};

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

/// Opaque proof of the authenticated session for work that outlives a request's
/// initial authorization. This contains only the digest of the session token.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct SessionBinding(Vec<u8>);

impl SessionBinding {
    /// A binding that no session matches.
    #[cfg(test)]
    pub(crate) fn none() -> Self {
        Self(Vec::new())
    }

    pub(crate) fn active(&self, db: &rusqlite::Connection, account_id: i64) -> bool {
        db.query_row(
            "SELECT EXISTS(SELECT 1 FROM FW_Session s JOIN FW_Account a ON a.id = s.account_id
             WHERE s.token_hash = ?1 AND s.account_id = ?2 AND s.expires_at > ?3 AND a.enabled = 1)",
            rusqlite::params![self.0, account_id, crypto::now()],
            |row| row.get(0),
        ).unwrap_or(false)
    }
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

enum Resolved {
    Caller(Caller, SessionVia),
    None,
    Cleared,
    /// The session may still be good, but the provider cannot confirm it now.
    Unavailable,
}

/// What the Access assertion of this request showed.
enum AccessCheck {
    Valid(access::AccessIdentity),
    Missing,
    Invalid,
    Unavailable,
}

/// 503 that asks to retry. It never touches the session or its cookie.
pub fn issuer_unavailable() -> Response {
    let mut response = ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "issuer_unavailable",
        "The identity provider is temporarily unavailable. Try again shortly",
    )
    .into_response();
    response
        .headers_mut()
        .insert(header::RETRY_AFTER, header::HeaderValue::from_static("5"));
    response
}

/// Resolve the caller before routing.
pub async fn identify(State(state): State<AppState>, mut req: Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    if public_path(&path)
        || guard::ai_bearer_path(&path)
        || guard::function_bearer_path(&path)
    {
        return next.run(req).await;
    }
    let headers = req.headers().clone();
    let source = client_address::key_from_request(req.extensions(), &headers);
    let loaded = match state
        .db(|db| {
            let config = store::load_config(db)?;
            let provisioned =
                store::owner_account_id(db)?.is_some() || store::pending_setup(db)?.is_some();
            Ok((config, provisioned))
        })
        .await
    {
        Ok(loaded) => loaded,
        Err(_) => return ApiError::internal().into_response(),
    };
    let (config, provisioned) = loaded;
    let Some(config) = config else {
        if provisioned {
            return ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "not_ready",
                "Identity is not configured",
            )
            .into_response();
        }
        return next.run(req).await;
    };

    let token = cookie::read_cookie(&headers, cookie::SESSION_COOKIE).map(str::to_string);
    let assertion = if config.access_enabled {
        guard::single(
            &headers,
            axum::http::HeaderName::from_static("cf-access-jwt-assertion"),
        )
        .map(str::to_string)
    } else {
        None
    };

    let mut check = AccessCheck::Missing;
    if config.access_enabled
        && let Some(assertion) = assertion.clone()
    {
        let http = http::client_for(&state.instance.state_dir);
        let loopback = http::loopback_allowed(&state.instance.state_dir);
        let config_clone = config.clone();
        let verified = tokio::task::spawn_blocking(move || {
            access::verify_assertion(http.as_ref(), &config_clone, &assertion, loopback)
        })
        .await;
        check = match verified {
            Ok(Ok(identity)) => {
                req.extensions_mut().insert(identity.clone());
                AccessCheck::Valid(identity)
            }
            Ok(Err(jwks::JwksError::Invalid)) => AccessCheck::Invalid,
            Ok(Err(jwks::JwksError::Unavailable)) | Err(_) => AccessCheck::Unavailable,
        };
    }

    if let Some(token) = token {
        let binding = SessionBinding(crypto::digest_token(&token));
        let config_clone = config.clone();
        let resolved = state
            .db(move |db| {
                resolve_caller(db, &config_clone, &token, &check, &source).map_err(ApiError::from)
            })
            .await;
        match resolved {
            Ok(Resolved::Caller(caller, via)) => {
                req.extensions_mut().insert(caller);
                req.extensions_mut().insert(via);
                req.extensions_mut().insert(binding);
            }
            Ok(Resolved::None) => {}
            // Unauthenticated: only the routes that need no caller go on.
            Ok(Resolved::Unavailable) => {
                if !matches!(
                    path.as_str(),
                    "/api/setup/status" | "/api/login" | "/api/logout"
                ) {
                    return issuer_unavailable();
                }
            }
            Ok(Resolved::Cleared) => {
                // The sign-in page must still load with a stale cookie.
                if path == "/api/setup/status" || path == "/api/login" {
                    return clear_stale(next.run(req).await);
                }
                if path != "/api/logout" && path != "/api/auth/access/session" {
                    return clear_unauth();
                }
            }
            Err(_) => return ApiError::internal().into_response(),
        }
    }
    next.run(req).await
}

fn resolve_caller(
    db: &rusqlite::Connection,
    config: &AuthConfig,
    token: &str,
    check: &AccessCheck,
    source: &str,
) -> rusqlite::Result<Resolved> {
    let Some(session) = store::lookup_session(db, token)? else {
        return Ok(Resolved::None);
    };
    if session.via.is_sso() {
        let enabled = match session.via {
            SessionVia::Access => config.access_enabled,
            SessionVia::Oidc => config.oidc_enabled,
            SessionVia::Password => true,
        };
        if !enabled {
            store::delete_session(db, token)?;
            store::audit(
                db,
                Some(session.account.id),
                "session.sso_disabled",
                "denied",
                Some(source),
            );
            return Ok(Resolved::Cleared);
        }
    }
    if session.via == SessionVia::Access {
        if matches!(check, AccessCheck::Unavailable) {
            return Ok(Resolved::Unavailable);
        }
        let AccessCheck::Valid(identity) = check else {
            store::delete_session(db, token)?;
            store::audit(
                db,
                Some(session.account.id),
                "session.identity_change",
                "denied",
                Some(source),
            );
            return Ok(Resolved::Cleared);
        };
        let same = session.issuer.as_deref() == Some(identity.issuer.as_str())
            && session.subject.as_deref() == Some(identity.subject.as_str());
        if !same {
            store::delete_session(db, token)?;
            store::audit(
                db,
                Some(session.account.id),
                "session.identity_change",
                "denied",
                Some(source),
            );
            return Ok(Resolved::Cleared);
        }
    }
    Ok(Resolved::Caller(
        Caller {
            account_id: session.account.id,
            email: session.account.email,
            is_owner: store::is_owner(db, session.account.id)?,
            signed_in_at: session.signed_in_at,
        },
        session.via,
    ))
}

/// Expire the old cookie unless the handler just set a new one.
fn clear_stale(mut response: Response) -> Response {
    let issued = response
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .any(|v| {
            v.to_str()
                .is_ok_and(|v| v.split('=').next() == Some(cookie::SESSION_COOKIE))
        });
    if !issued {
        response
            .headers_mut()
            .append(header::SET_COOKIE, cookie::clear_session());
    }
    response
}

fn clear_unauth() -> Response {
    let mut response = ApiError::unauthenticated().into_response();
    response
        .headers_mut()
        .append(header::SET_COOKIE, cookie::clear_session());
    response
}

pub fn json_error(status: StatusCode, code: &'static str, message: &'static str) -> ApiError {
    ApiError::new(status, code, message)
}

pub fn require_sso(enabled: bool) -> ApiResult<()> {
    if enabled {
        Ok(())
    } else {
        Err(ApiError::conflict(
            "sso_disabled",
            "This sign-in method is not enabled",
        ))
    }
}

pub fn fresh_sign_in(caller: &Caller, via: SessionVia) -> ApiResult<()> {
    if via != SessionVia::Password {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "reauth_required",
            reauth_message(
                caller,
                "This change needs a password sign-in. Sign in with your password, then try again.",
            ),
        ));
    }
    if crypto::now() - caller.signed_in_at <= crypto::FRESH_SIGNIN_SECS {
        Ok(())
    } else {
        Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "reauth_required",
            reauth_message(
                caller,
                &format!(
                    "This change needs a password sign-in from the last {} minutes. Sign in again with your password, then try again.",
                    crypto::FRESH_SIGNIN_SECS / 60
                ),
            ),
        ))
    }
}

/// Says which rule applies to the Master Admin. Everyone else keeps the neutral text.
fn reauth_message(caller: &Caller, rule: &str) -> String {
    if caller.is_owner {
        rule.to_owned()
    } else {
        "Sign in again to continue".to_owned()
    }
}

/// A caller without a session kind is refused, never assumed to be a password.
pub fn request_via(parts_via: Option<&SessionVia>) -> ApiResult<SessionVia> {
    parts_via.copied().ok_or_else(ApiError::unauthenticated)
}

/// Reads the session again inside the write that depends on it, so a sign-out
/// while the request waited still counts. `identify` always adds the binding
/// next to the caller; only in-process tests send a caller without one.
pub(crate) fn still_signed_in(
    db: &rusqlite::Connection,
    caller: &Caller,
    session: Option<&SessionBinding>,
) -> ApiResult<()> {
    if session.is_some_and(|session| !session.active(db, caller.account_id)) {
        return Err(ApiError::unauthenticated());
    }
    Ok(())
}

pub fn require_owner(caller: &Caller) -> ApiResult<()> {
    if caller.is_owner {
        Ok(())
    } else {
        Err(ApiError::forbidden())
    }
}

#[cfg(test)]
mod fresh_sign_in_tests {
    use super::*;

    fn caller(is_owner: bool, signed_in_at: i64) -> Caller {
        Caller {
            account_id: 1,
            email: "person@example.test".into(),
            is_owner,
            signed_in_at,
        }
    }

    fn message(result: ApiResult<()>) -> String {
        result.unwrap_err().message
    }

    #[test]
    fn master_admin_is_told_which_sign_in_is_missing() {
        let stale = message(fresh_sign_in(&caller(true, 1), SessionVia::Password));
        assert!(stale.contains("last 5 minutes"), "{stale}");
        let not_password = message(fresh_sign_in(
            &caller(true, crypto::now()),
            SessionVia::Oidc,
        ));
        assert!(not_password.contains("password sign-in"), "{not_password}");
    }

    #[test]
    fn other_people_keep_the_neutral_text() {
        assert_eq!(
            message(fresh_sign_in(&caller(false, 1), SessionVia::Password)),
            "Sign in again to continue"
        );
        assert_eq!(
            message(fresh_sign_in(
                &caller(false, crypto::now()),
                SessionVia::Oidc
            )),
            "Sign in again to continue"
        );
    }

    #[test]
    fn a_recent_password_sign_in_passes() {
        assert!(fresh_sign_in(&caller(true, crypto::now()), SessionVia::Password).is_ok());
    }
}
