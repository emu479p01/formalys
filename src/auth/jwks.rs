//! JWKS cache. Unknown key IDs refetch once per issuer within a cooldown, then fail closed.
use super::http::{self, HttpClient};
use jsonwebtoken::{Algorithm, DecodingKey};
use serde::Deserialize;
use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

const CACHE_TTL: Duration = Duration::from_secs(300);
const REFETCH_COOLDOWN: Duration = Duration::from_secs(15);

#[derive(Debug)]
pub struct JwksError;

#[derive(Clone)]
struct Cached {
    fetched_at: Instant,
    last_unknown_refresh: Option<Instant>,
    keys: HashMap<String, DecodingKey>,
}

#[derive(Clone)]
struct DiscoveryCache {
    fetched_at: Instant,
    jwks_uri: String,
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

fn discovery_cache() -> &'static Mutex<HashMap<(String, bool), DiscoveryCache>> {
    static CACHE: OnceLock<Mutex<HashMap<(String, bool), DiscoveryCache>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn decoding_key(
    http: &dyn HttpClient,
    jwks_url: &str,
    kid: &str,
) -> Result<DecodingKey, JwksError> {
    if kid.is_empty() {
        return Err(JwksError);
    }
    if let Some(key) = cached_key(jwks_url, kid, false) {
        return Ok(key);
    }
    if cache_fresh(jwks_url) {
        // Claimed before the request, so failures and concurrent callers count.
        if claim_unknown_refresh(jwks_url) {
            refresh(http, jwks_url)?;
        }
        return cached_key(jwks_url, kid, true).ok_or(JwksError);
    }
    // No usable keys. Concurrent first requests may each fetch, but a failure
    // pauses further attempts.
    if recently_failed(jwks_url) {
        return Err(JwksError);
    }
    if refresh(http, jwks_url).is_err() {
        if let Ok(mut map) = failures().lock() {
            map.insert(jwks_url.to_string(), Instant::now());
        }
        return Err(JwksError);
    }
    cached_key(jwks_url, kid, true).ok_or(JwksError)
}

fn failures() -> &'static Mutex<HashMap<String, Instant>> {
    static FAILURES: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();
    FAILURES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn recently_failed(jwks_url: &str) -> bool {
    failures().lock().ok().is_some_and(|map| {
        map.get(jwks_url)
            .is_some_and(|t| t.elapsed() < REFETCH_COOLDOWN)
    })
}

fn cache_fresh(jwks_url: &str) -> bool {
    cache()
        .lock()
        .ok()
        .and_then(|map| {
            map.get(jwks_url)
                .map(|e| e.fetched_at.elapsed() <= CACHE_TTL)
        })
        .unwrap_or(false)
}

/// True for exactly one caller per cooldown.
fn claim_unknown_refresh(jwks_url: &str) -> bool {
    let Ok(mut map) = cache().lock() else {
        return false;
    };
    let Some(entry) = map.get_mut(jwks_url) else {
        return false;
    };
    if entry
        .last_unknown_refresh
        .is_some_and(|t| t.elapsed() < REFETCH_COOLDOWN)
    {
        return false;
    }
    entry.last_unknown_refresh = Some(Instant::now());
    true
}

fn cached_key(jwks_url: &str, kid: &str, allow_stale: bool) -> Option<DecodingKey> {
    let map = cache().lock().ok()?;
    let entry = map.get(jwks_url)?;
    if !allow_stale && entry.fetched_at.elapsed() > CACHE_TTL {
        return None;
    }
    entry.keys.get(kid).cloned()
}

pub fn jwks_has_rs256_key(body: &[u8]) -> Result<(), JwksError> {
    parse_jwks(body).map(|_| ())
}

fn parse_jwks(body: &[u8]) -> Result<HashMap<String, DecodingKey>, JwksError> {
    let parsed: JwkSet = serde_json::from_slice(body).map_err(|_| JwksError)?;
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
            if kid.is_empty() {
                continue;
            }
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
            if kid.is_empty() {
                continue;
            }
            if let Some(key) = rsa_key_from_cert_pem(&pem) {
                keys.insert(kid, key);
            }
        }
    }
    if keys.is_empty() {
        return Err(JwksError);
    }
    Ok(keys)
}

fn refresh(http: &dyn HttpClient, jwks_url: &str) -> Result<(), JwksError> {
    let body = http.get(jwks_url).map_err(|_| JwksError)?;
    let keys = parse_jwks(&body)?;
    if let Ok(mut map) = cache().lock() {
        let last_unknown_refresh = map.get(jwks_url).and_then(|prev| prev.last_unknown_refresh);
        map.insert(
            jwks_url.to_string(),
            Cached {
                fetched_at: Instant::now(),
                last_unknown_refresh,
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
    loopback_ok: bool,
) -> Result<String, JwksError> {
    let issuer = issuer.trim_end_matches('/');
    if let Some(cached) = cached_discovery(issuer, mode_access) {
        return Ok(cached);
    }
    let jwks_uri = if mode_access {
        format!("{issuer}/cdn-cgi/access/certs")
    } else {
        discover_jwks_uri(http, issuer, loopback_ok)?
    };
    http::validate_discovered_url(&jwks_uri, loopback_ok).map_err(|_| JwksError)?;
    if let Ok(mut map) = discovery_cache().lock() {
        map.insert(
            (issuer.to_string(), mode_access),
            DiscoveryCache {
                fetched_at: Instant::now(),
                jwks_uri: jwks_uri.clone(),
            },
        );
    }
    Ok(jwks_uri)
}

fn cached_discovery(issuer: &str, mode_access: bool) -> Option<String> {
    let map = discovery_cache().lock().ok()?;
    let entry = map.get(&(issuer.to_string(), mode_access))?;
    (entry.fetched_at.elapsed() <= CACHE_TTL).then(|| entry.jwks_uri.clone())
}

fn discover_jwks_uri(
    http: &dyn HttpClient,
    issuer: &str,
    loopback_ok: bool,
) -> Result<String, JwksError> {
    let discovery = format!("{issuer}/.well-known/openid-configuration");
    http::validate_discovered_url(&discovery, loopback_ok).map_err(|_| JwksError)?;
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
    validation.validate_nbf = true;
    jsonwebtoken::decode::<serde_json::Value>(token, key, &validation)
        .map(|data| data.claims)
        .map_err(|_| JwksError)
}

pub fn jwt_kid(token: &str) -> Result<String, JwksError> {
    let header = jsonwebtoken::decode_header(token).map_err(|_| JwksError)?;
    if header.alg != Algorithm::RS256 {
        return Err(JwksError);
    }
    header.kid.filter(|k| !k.is_empty()).ok_or(JwksError)
}

/// Extract an RSA public key from an X.509 certificate PEM. Used only when the
/// JWKS `keys` array is empty and Cloudflare supplies `public_certs`.
fn rsa_key_from_cert_pem(pem: &str) -> Option<DecodingKey> {
    let der = pem_to_der(pem)?;
    let spki = x509_spki(&der)?;
    let (n, e) = rsa_ne_from_spki(spki)?;
    Some(DecodingKey::from_rsa_raw_components(&n, &e))
}

fn pem_to_der(pem: &str) -> Option<Vec<u8>> {
    let body: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
    base64::Engine::decode(&base64::engine::general_purpose::STANDARD, body).ok()
}

fn x509_spki(der: &[u8]) -> Option<&[u8]> {
    let cert = der_expect(der, 0x30)?;
    let tbs = der_expect(cert, 0x30)?;
    let mut rest = tbs;
    if rest.first() == Some(&0xa0) {
        rest = der_skip(rest)?;
    }
    // serial, signature, issuer, validity, subject
    for _ in 0..5 {
        rest = der_skip(rest)?;
    }
    der_expect(rest, 0x30)
}

fn rsa_ne_from_spki(spki: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    let mut rest = spki;
    // AlgorithmIdentifier must be rsaEncryption, 1.2.840.113549.1.1.1.
    let algorithm = der_expect(rest, 0x30)?;
    if der_expect(algorithm, 0x06)? != [0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01] {
        return None;
    }
    rest = der_skip(rest)?;
    let bit_string = der_expect(rest, 0x03)?;
    if bit_string.first() != Some(&0) {
        return None;
    }
    let rsa = der_expect(&bit_string[1..], 0x30)?;
    let n = der_expect(rsa, 0x02)?;
    let after_n = der_skip(rsa)?;
    let e = der_expect(after_n, 0x02)?;
    Some((trim_int(n).to_vec(), trim_int(e).to_vec()))
}

fn trim_int(bytes: &[u8]) -> &[u8] {
    if bytes.first() == Some(&0) {
        &bytes[1..]
    } else {
        bytes
    }
}

fn der_expect(data: &[u8], tag: u8) -> Option<&[u8]> {
    if data.first() != Some(&tag) {
        return None;
    }
    let (len, hdr) = der_len(&data[1..])?;
    let start = 1 + hdr;
    data.get(start..start + len)
}

fn der_skip(data: &[u8]) -> Option<&[u8]> {
    let (_, hdr) = der_len(data.get(1..)?)?;
    let len = {
        let (len, _) = der_len(&data[1..])?;
        len
    };
    let start = 1 + hdr;
    data.get(start + len..)
}

fn der_len(data: &[u8]) -> Option<(usize, usize)> {
    let first = *data.first()?;
    if first < 0x80 {
        return Some((first as usize, 1));
    }
    let n = (first & 0x7f) as usize;
    if n == 0 || n > 3 || data.len() < 1 + n {
        return None;
    }
    let mut len = 0usize;
    for b in &data[1..1 + n] {
        len = (len << 8) | (*b as usize);
    }
    Some((len, 1 + n))
}
