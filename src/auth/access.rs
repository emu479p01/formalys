//! Cloudflare Access assertion verification. Service tokens are rejected.
use super::{crypto::normalize_email, http::HttpClient, jwks, store::AuthConfig};

#[derive(Debug, Clone)]
pub struct AccessIdentity {
    pub issuer: String,
    pub subject: String,
    pub email: String,
}

pub fn verify_assertion(
    http: &dyn HttpClient,
    config: &AuthConfig,
    token: &str,
) -> Result<AccessIdentity, jwks::JwksError> {
    let issuer = config.access_issuer.as_deref().ok_or(jwks::JwksError)?;
    let audience = config.access_aud.as_deref().ok_or(jwks::JwksError)?;
    let kid = jwks::jwt_kid(token)?;
    let jwks_url = jwks::resolve_jwks_url(http, issuer, true)?;
    let key = jwks::decoding_key(http, &jwks_url, &kid)?;
    let claims = jwks::verify_rs256(token, &key, issuer, audience)?;
    if claims.get("common_name").and_then(|v| v.as_str()).is_some()
        && claims.get("email").and_then(|v| v.as_str()).is_none()
    {
        return Err(jwks::JwksError);
    }
    if claims.get("type").and_then(|v| v.as_str()) == Some("service") {
        return Err(jwks::JwksError);
    }
    let email = claims
        .get("email")
        .and_then(|v| v.as_str())
        .and_then(normalize_email)
        .ok_or(jwks::JwksError)?;
    let subject = claims
        .get("sub")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or(jwks::JwksError)?
        .to_string();
    Ok(AccessIdentity {
        issuer: issuer.to_string(),
        subject,
        email,
    })
}
