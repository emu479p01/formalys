//! Cloudflare Access assertion verification. Service tokens are rejected.
use super::{crypto::normalize_email, http::HttpClient, jwks, store::AuthConfig};

#[derive(Debug, Clone)]
pub struct AccessIdentity {
    pub issuer: String,
    pub subject: String,
    pub email: String,
    pub iat: i64,
}

pub fn verify_assertion(
    http: &dyn HttpClient,
    config: &AuthConfig,
    token: &str,
    loopback_ok: bool,
) -> Result<AccessIdentity, jwks::JwksError> {
    let issuer = config
        .access_issuer
        .as_deref()
        .ok_or(jwks::JwksError::Unavailable)?;
    let audience = config
        .access_aud
        .as_deref()
        .ok_or(jwks::JwksError::Unavailable)?;
    let kid = jwks::jwt_kid(token)?;
    let jwks_url = jwks::resolve_jwks_url(http, issuer, true, loopback_ok)?;
    let key = jwks::decoding_key(http, &jwks_url, &kid)?;
    let claims = jwks::verify_rs256(token, &key, issuer, audience)?;
    if claims
        .get("common_name")
        .and_then(|v| v.as_str())
        .is_some_and(|s| !s.is_empty())
        || claims.get("common_name").is_some_and(|v| !v.is_null())
    {
        return Err(jwks::JwksError::Invalid);
    }
    if claims.get("type").and_then(|v| v.as_str()) != Some("app") {
        return Err(jwks::JwksError::Invalid);
    }
    let email = claims
        .get("email")
        .and_then(|v| v.as_str())
        .and_then(normalize_email)
        .ok_or(jwks::JwksError::Invalid)?;
    let subject = claims
        .get("sub")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or(jwks::JwksError::Invalid)?
        .to_string();
    let iat = claims.get("iat").and_then(|v| v.as_i64()).unwrap_or(0);
    Ok(AccessIdentity {
        issuer: issuer.to_string(),
        subject,
        email,
        iat,
    })
}
