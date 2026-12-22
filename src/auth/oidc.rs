//! OpenID Connect authorization-code flow with PKCE, state and nonce.
use super::{
    crypto::{self, normalize_email},
    http::{self, HttpClient},
    jwks,
    store::AuthConfig,
};
use serde::Deserialize;

#[derive(Debug, Clone)]
pub struct OidcIdentity {
    pub issuer: String,
    pub subject: String,
    pub email: String,
    pub auth_time: i64,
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
    loopback_ok: bool,
) -> Result<(String, String, String, String), OidcError> {
    let issuer = issuer.trim_end_matches('/');
    let url = format!("{issuer}/.well-known/openid-configuration");
    http::validate_discovered_url(&url, loopback_ok).map_err(|_| OidcError)?;
    let body = http.get(&url).map_err(|_| OidcError)?;
    let doc: Discovery = serde_json::from_slice(&body).map_err(|_| OidcError)?;
    if doc.issuer.trim_end_matches('/') != issuer {
        return Err(OidcError);
    }
    http::validate_discovered_url(&doc.authorization_endpoint, loopback_ok)
        .map_err(|_| OidcError)?;
    http::validate_discovered_url(&doc.token_endpoint, loopback_ok).map_err(|_| OidcError)?;
    http::validate_discovered_url(&doc.jwks_uri, loopback_ok).map_err(|_| OidcError)?;
    let auth = url::Url::parse(&doc.authorization_endpoint).map_err(|_| OidcError)?;
    if auth.scheme() != "https" && !(loopback_ok && auth.scheme() == "http") {
        return Err(OidcError);
    }
    Ok((
        doc.issuer,
        doc.authorization_endpoint,
        doc.token_endpoint,
        doc.jwks_uri,
    ))
}

#[allow(clippy::too_many_arguments)]
pub fn authorization_url(
    http: &dyn HttpClient,
    config: &AuthConfig,
    origin: &str,
    state: &str,
    nonce: &str,
    verifier: &str,
    loopback_ok: bool,
    force_login: bool,
) -> Result<String, OidcError> {
    let issuer = config.oidc_issuer.as_deref().ok_or(OidcError)?;
    let client_id = config.oidc_client_id.as_deref().ok_or(OidcError)?;
    let (_, authorization_endpoint, _, _) = discover(http, issuer, loopback_ok)?;
    let redirect = format!("{origin}/api/auth/oidc/callback");
    let challenge = crypto::pkce_challenge(verifier);
    let mut url = url::Url::parse(&authorization_endpoint).map_err(|_| OidcError)?;
    {
        let mut pairs = url.query_pairs_mut();
        pairs
            .append_pair("response_type", "code")
            .append_pair("client_id", client_id)
            .append_pair("redirect_uri", &redirect)
            .append_pair("scope", "openid email profile")
            .append_pair("state", state)
            .append_pair("nonce", nonce)
            .append_pair("code_challenge", &challenge)
            .append_pair("code_challenge_method", "S256");
        if force_login {
            pairs.append_pair("prompt", "login");
            pairs.append_pair("max_age", "0");
        }
    }
    Ok(url.to_string())
}

#[allow(clippy::too_many_arguments)]
pub fn exchange_code(
    http: &dyn HttpClient,
    config: &AuthConfig,
    secret: &str,
    origin: &str,
    code: &str,
    verifier: &str,
    nonce: &str,
    loopback_ok: bool,
) -> Result<OidcIdentity, OidcError> {
    let issuer = config.oidc_issuer.as_deref().ok_or(OidcError)?;
    let client_id = config.oidc_client_id.as_deref().ok_or(OidcError)?;
    let (discovered_issuer, _, token_endpoint, jwks_uri) = discover(http, issuer, loopback_ok)?;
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
    if !crypto::constant_eq(
        claims
            .get("nonce")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .as_bytes(),
        nonce.as_bytes(),
    ) {
        return Err(OidcError);
    }
    if claims.get("email_verified").and_then(|v| v.as_bool()) != Some(true) {
        return Err(OidcError);
    }
    // OIDC Core 3.1.3.7: a present azp must name us; several audiences require it.
    let many = claims
        .get("aud")
        .and_then(|aud| aud.as_array())
        .is_some_and(|a| a.len() > 1);
    let azp = claims.get("azp");
    if (many || azp.is_some()) && azp.and_then(|v| v.as_str()) != Some(client_id) {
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
    let auth_time = claims
        .get("auth_time")
        .and_then(|v| v.as_i64())
        .or_else(|| claims.get("iat").and_then(|v| v.as_i64()))
        .unwrap_or(0);
    Ok(OidcIdentity {
        issuer: discovered_issuer,
        subject,
        email,
        auth_time,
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

pub fn read_secret(state_dir: &std::path::Path) -> Result<String, OidcError> {
    let path = state_dir.join("oidc-secret");
    let meta = std::fs::symlink_metadata(&path).map_err(|_| OidcError)?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(OidcError);
    }
    let text = std::fs::read_to_string(&path).map_err(|_| OidcError)?;
    let value = text.trim_end_matches(['\n', '\r']).to_string();
    if value.is_empty() {
        return Err(OidcError);
    }
    Ok(value)
}

pub fn secret_digest(secret: &str) -> Vec<u8> {
    // The same trimming as `read_secret`.
    crypto::sha256(secret.trim_end_matches(['\n', '\r']).as_bytes()).to_vec()
}

/// The secret file holds the secret the settings were saved with.
pub fn secret_matches(state_dir: &std::path::Path, config: &AuthConfig) -> bool {
    read_secret(state_dir)
        .is_ok_and(|secret| Some(secret_digest(&secret)) == config.oidc_secret_digest)
}

pub fn write_secret(state_dir: &std::path::Path, secret: &str) -> Result<(), OidcError> {
    let path = state_dir.join("oidc-secret");
    if std::fs::symlink_metadata(&path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
    {
        return Err(OidcError);
    }
    let tmp = state_dir.join(format!(
        "oidc-secret.{}.tmp",
        crypto::random_token().map_err(|_| OidcError)?
    ));
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&tmp)
            .map_err(|_| OidcError)?;
        file.write_all(secret.as_bytes()).map_err(|_| OidcError)?;
        file.sync_all().map_err(|_| OidcError)?;
    }
    #[cfg(not(unix))]
    {
        std::fs::write(&tmp, secret).map_err(|_| OidcError)?;
    }
    std::fs::rename(&tmp, &path).map_err(|_| OidcError)?;
    std::fs::File::open(state_dir)
        .and_then(|dir| dir.sync_all())
        .map_err(|_| OidcError)?;
    Ok(())
}

pub fn test_client(
    http: &dyn HttpClient,
    config: &AuthConfig,
    secret: &str,
    loopback_ok: bool,
) -> Result<(), OidcError> {
    let issuer = config.oidc_issuer.as_deref().ok_or(OidcError)?;
    let client_id = config.oidc_client_id.as_deref().ok_or(OidcError)?;
    if secret.is_empty() {
        return Err(OidcError);
    }
    let (_, _, token_endpoint, jwks_uri) = discover(http, issuer, loopback_ok)?;
    let jwks = http.get(&jwks_uri).map_err(|_| OidcError)?;
    jwks::jwks_has_rs256_key(&jwks).map_err(|_| OidcError)?;
    let body = format!(
        "grant_type=authorization_code&code=formalys-test&redirect_uri={}&client_id={}&client_secret={}&code_verifier=formalys-test",
        urlencoding("https://formalys.invalid/api/auth/oidc/callback"),
        urlencoding(client_id),
        urlencoding(secret)
    );
    let (status, response) = http
        .post_form_any_status(&token_endpoint, &body)
        .map_err(|_| OidcError)?;
    // The code is made up. Only a complaint about the code itself shows that
    // the provider got past authenticating the client. Some answer it with 403.
    let error = serde_json::from_slice::<serde_json::Value>(&response)
        .ok()
        .and_then(|value| value.get("error")?.as_str().map(str::to_string));
    if matches!(status, 400 | 403) && error.as_deref() == Some("invalid_grant") {
        Ok(())
    } else {
        Err(OidcError)
    }
}
