//! Session and OIDC cookies. Tokens never appear in logs.
use axum::http::{HeaderMap, HeaderValue, header};

pub const SESSION_COOKIE: &str = "__Host-formalys";
pub const OIDC_COOKIE: &str = "__Host-formalys-oidc";

pub fn read_cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let mut found = None;
    for value in headers.get_all(header::COOKIE) {
        let Ok(text) = value.to_str() else {
            return None;
        };
        for part in text.split(';') {
            let Some((n, v)) = part.trim().split_once('=') else {
                continue;
            };
            if n == name {
                if found.is_some() {
                    return None;
                }
                found = Some(v);
            }
        }
    }
    found.filter(|v| !v.is_empty())
}

pub fn session_header(token: &str, max_age: i64) -> HeaderValue {
    HeaderValue::from_str(&format!(
        "{SESSION_COOKIE}={token}; Path=/; Secure; HttpOnly; SameSite=Strict; Max-Age={max_age}"
    ))
    .unwrap_or_else(|_| HeaderValue::from_static(""))
}

pub fn clear_session() -> HeaderValue {
    HeaderValue::from_static(
        "__Host-formalys=; Path=/; Secure; HttpOnly; SameSite=Strict; Max-Age=0",
    )
}

pub fn oidc_header(state: &str, max_age: i64) -> HeaderValue {
    HeaderValue::from_str(&format!(
        "{OIDC_COOKIE}={state}; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age={max_age}"
    ))
    .unwrap_or_else(|_| HeaderValue::from_static(""))
}

pub fn clear_oidc() -> HeaderValue {
    HeaderValue::from_static(
        "__Host-formalys-oidc=; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age=0",
    )
}
