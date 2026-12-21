//! OpenID Connect authorization-code flow with PKCE, state and nonce.
use super::{
    crypto::{self, normalize_email},
    http::HttpClient,
    jwks,
    store::AuthConfig,
};
use serde::Deserialize;

#[derive(Debug, Clone)]
pub struct OidcIdentity {
    pub issuer: String,
    pub subject: String,
    pub email: String,
}

#[derive(Deserialize)]
struct Discovery {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    jwks_uri: String,
}

#[derive(Deserialize)]
struct TokenResponse {
    id_token: Option<String>,
}

#[derive(Debug)]
pub struct OidcError;

pub fn discover(
    http: &dyn HttpClient,
    issuer: &str,
) -> Result<(String, String, String, String), OidcError> {
    let issuer = issuer.trim_end_matches('/');
    let url = format!("{issuer}/.well-known/openid-configuration");
    let body = http.get(&url).map_err(|_| OidcError)?;
    let doc: Discovery = serde_json::from_slice(&body).map_err(|_| OidcError)?;
    if doc.issuer.trim_end_matches('/') != issuer && doc.issuer != issuer {
        // Accept the issuer advertised by discovery when it matches the configured value exactly
        // after trimming a trailing slash on either side.
        if doc.issuer.trim_end_matches('/') != issuer {
            return Err(OidcError);
        }
    }
    Ok((
        doc.issuer,
        doc.authorization_endpoint,
        doc.token_endpoint,
        doc.jwks_uri,
    ))
}

pub fn authorization_url(
    http: &dyn HttpClient,
    config: &AuthConfig,
    origin: &str,
    state: &str,
    nonce: &str,
    verifier: &str,
) -> Result<String, OidcError> {
    let issuer = config.oidc_issuer.as_deref().ok_or(OidcError)?;
    let client_id = config.oidc_client_id.as_deref().ok_or(OidcError)?;
    let (_, authorization_endpoint, _, _) = discover(http, issuer)?;
    let redirect = format!("{origin}/api/auth/oidc/callback");
    let challenge = crypto::pkce_challenge(verifier);
    let mut url = url::Url::parse(&authorization_endpoint).map_err(|_| OidcError)?;
    url.query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", client_id)
        .append_pair("redirect_uri", &redirect)
        .append_pair("scope", "openid email profile")
        .append_pair("state", state)
        .append_pair("nonce", nonce)
        .append_pair("code_challenge", &challenge)
        .append_pair("code_challenge_method", "S256");
    Ok(url.to_string())
}

pub fn exchange_code(
    http: &dyn HttpClient,
    config: &AuthConfig,
    origin: &str,
    code: &str,
    verifier: &str,
    nonce: &str,
) -> Result<OidcIdentity, OidcError> {
    let issuer = config.oidc_issuer.as_deref().ok_or(OidcError)?;
    let client_id = config.oidc_client_id.as_deref().ok_or(OidcError)?;
    let secret = config.oidc_secret.as_deref().ok_or(OidcError)?;
    let (discovered_issuer, _, token_endpoint, jwks_uri) = discover(http, issuer)?;
    let redirect = format!("{origin}/api/auth/oidc/callback");
    let body = format!(
        "grant_type=authorization_code&code={}&redirect_uri={}&client_id={}&client_secret={}&code_verifier={}",
        urlencoding(code),
        urlencoding(&redirect),
        urlencoding(client_id),
        urlencoding(secret),
        urlencoding(verifier)
    );
    let response = http
        .post_form(&token_endpoint, &body)
        .map_err(|_| OidcError)?;
    let tokens: TokenResponse = serde_json::from_slice(&response).map_err(|_| OidcError)?;
    let id_token = tokens.id_token.ok_or(OidcError)?;
    let kid = jwks::jwt_kid(&id_token).map_err(|_| OidcError)?;
    let key = jwks::decoding_key(http, &jwks_uri, &kid).map_err(|_| OidcError)?;
    let claims = jwks::verify_rs256(&id_token, &key, &discovered_issuer, client_id)
        .map_err(|_| OidcError)?;
    if claims.get("nonce").and_then(|v| v.as_str()) != Some(nonce) {
        return Err(OidcError);
    }
    if claims.get("email_verified") == Some(&serde_json::Value::Bool(false)) {
        return Err(OidcError);
    }
    if claims.get("email_verified").and_then(|v| v.as_bool()) != Some(true) {
        return Err(OidcError);
    }
    let email = claims
        .get("email")
        .and_then(|v| v.as_str())
        .and_then(normalize_email)
        .ok_or(OidcError)?;
    let subject = claims
        .get("sub")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or(OidcError)?
        .to_string();
    Ok(OidcIdentity {
        issuer: discovered_issuer,
        subject,
        email,
    })
}

fn urlencoding(value: &str) -> String {
    let mut out = String::new();
    for b in value.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}
