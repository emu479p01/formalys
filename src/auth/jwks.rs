//! JWKS cache. Unknown key IDs refetch once, then fail closed.
use super::http::HttpClient;
use jsonwebtoken::{Algorithm, DecodingKey};
use serde::Deserialize;
use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

const CACHE_TTL: Duration = Duration::from_secs(300);

#[derive(Debug)]
pub struct JwksError;

#[derive(Clone)]
struct Cached {
    fetched_at: Instant,
    keys: HashMap<String, DecodingKey>,
}

#[derive(Deserialize)]
struct JwkSet {
    keys: Option<Vec<Jwk>>,
    public_certs: Option<Vec<PublicCert>>,
}

#[derive(Deserialize)]
struct PublicCert {
    kid: Option<String>,
    cert: Option<String>,
}

#[derive(Deserialize)]
struct Jwk {
    kty: Option<String>,
    kid: Option<String>,
    alg: Option<String>,
    n: Option<String>,
    e: Option<String>,
    #[serde(rename = "use")]
    use_: Option<String>,
}

fn cache() -> &'static Mutex<HashMap<String, Cached>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Cached>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn decoding_key(
    http: &dyn HttpClient,
    jwks_url: &str,
    kid: &str,
) -> Result<DecodingKey, JwksError> {
    if let Some(key) = cached_key(jwks_url, kid, false) {
        return Ok(key);
    }
    refresh(http, jwks_url)?;
    if let Some(key) = cached_key(jwks_url, kid, true) {
        return Ok(key);
    }
    // Unknown kid: one forced refetch, then fail closed.
    refresh(http, jwks_url)?;
    cached_key(jwks_url, kid, true).ok_or(JwksError)
}

fn cached_key(jwks_url: &str, kid: &str, allow_stale: bool) -> Option<DecodingKey> {
    let map = cache().lock().ok()?;
    let entry = map.get(jwks_url)?;
    if !allow_stale && entry.fetched_at.elapsed() > CACHE_TTL {
        return None;
    }
    entry.keys.get(kid).cloned()
}

fn refresh(http: &dyn HttpClient, jwks_url: &str) -> Result<(), JwksError> {
    let body = http.get(jwks_url).map_err(|_| JwksError)?;
    let parsed: JwkSet = serde_json::from_slice(&body).map_err(|_| JwksError)?;
    let mut keys = HashMap::new();
    if let Some(jwks) = parsed.keys {
        for jwk in jwks {
            if jwk.kty.as_deref() != Some("RSA") {
                continue;
            }
            if let Some(alg) = jwk.alg.as_deref()
                && alg != "RS256"
            {
                continue;
            }
            if let Some(use_) = jwk.use_.as_deref()
                && use_ != "sig"
            {
                continue;
            }
            let (Some(kid), Some(n), Some(e)) = (jwk.kid, jwk.n, jwk.e) else {
                continue;
            };
            if let Ok(key) = DecodingKey::from_rsa_components(&n, &e) {
                keys.insert(kid, key);
            }
        }
    }
    if keys.is_empty()
        && let Some(certs) = parsed.public_certs
    {
        for cert in certs {
            let (Some(kid), Some(pem)) = (cert.kid, cert.cert) else {
                continue;
            };
            if let Ok(key) = DecodingKey::from_rsa_pem(pem.as_bytes()) {
                keys.insert(kid, key);
            }
        }
    }
    if keys.is_empty() {
        return Err(JwksError);
    }
    if let Ok(mut map) = cache().lock() {
        map.insert(
            jwks_url.to_string(),
            Cached {
                fetched_at: Instant::now(),
                keys,
            },
        );
    }
    Ok(())
}

pub fn resolve_jwks_url(
    http: &dyn HttpClient,
    issuer: &str,
    mode_access: bool,
) -> Result<String, JwksError> {
    let issuer = issuer.trim_end_matches('/');
    if mode_access {
        let cloudflare = format!("{issuer}/cdn-cgi/access/certs");
        if http.get(&cloudflare).is_ok() {
            return Ok(cloudflare);
        }
        let jwks = format!("{issuer}/jwks");
        if http.get(&jwks).is_ok() {
            return Ok(jwks);
        }
    }
    let discovery = format!("{issuer}/.well-known/openid-configuration");
    let body = http.get(&discovery).map_err(|_| JwksError)?;
    let value: serde_json::Value = serde_json::from_slice(&body).map_err(|_| JwksError)?;
    value
        .get("jwks_uri")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .ok_or(JwksError)
}

pub fn verify_rs256(
    token: &str,
    key: &DecodingKey,
    issuer: &str,
    audience: &str,
) -> Result<serde_json::Value, JwksError> {
    let mut validation = jsonwebtoken::Validation::new(Algorithm::RS256);
    validation.set_issuer(&[issuer]);
    validation.set_audience(&[audience]);
    validation.set_required_spec_claims(&["exp", "iss", "aud"]);
    validation.algorithms = vec![Algorithm::RS256];
    validation.leeway = 0;
    jsonwebtoken::decode::<serde_json::Value>(token, key, &validation)
        .map(|data| data.claims)
        .map_err(|_| JwksError)
}

pub fn jwt_kid(token: &str) -> Result<String, JwksError> {
    let header = jsonwebtoken::decode_header(token).map_err(|_| JwksError)?;
    if header.alg != Algorithm::RS256 {
        return Err(JwksError);
    }
    header.kid.ok_or(JwksError)
}
