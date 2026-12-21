//! Injectable outbound HTTP for JWKS and OIDC. Tests bind a loopback issuer.
use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, ToSocketAddrs},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};
use url::Url;

#[derive(Debug)]
pub struct HttpError;

pub trait HttpClient: Send + Sync {
    fn get(&self, url: &str) -> Result<Vec<u8>, HttpError>;
    fn post_form(&self, url: &str, body: &str) -> Result<Vec<u8>, HttpError>;
    fn post_form_any_status(&self, url: &str, body: &str) -> Result<(u16, Vec<u8>), HttpError> {
        self.post_form(url, body).map(|body| (200, body))
    }
}

pub struct UreqClient {
    agent: ureq::Agent,
}

impl UreqClient {
    pub fn new() -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(8)))
            .http_status_as_error(true)
            .https_only(true)
            .max_redirects(0)
            .max_redirects_will_error(true)
            .proxy(None)
            .build()
            .into();
        Self { agent }
    }
}

impl Default for UreqClient {
    fn default() -> Self {
        Self::new()
    }
}

impl HttpClient for UreqClient {
    fn get(&self, url: &str) -> Result<Vec<u8>, HttpError> {
        validate_public_https(url)?;
        let mut response = self.agent.get(url).call().map_err(|_| HttpError)?;
        response
            .body_mut()
            .with_config()
            .limit(256 * 1024)
            .read_to_vec()
            .map_err(|_| HttpError)
    }

    fn post_form(&self, url: &str, body: &str) -> Result<Vec<u8>, HttpError> {
        validate_public_https(url)?;
        let mut response = self
            .agent
            .post(url)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .send(body)
            .map_err(|_| HttpError)?;
        response
            .body_mut()
            .with_config()
            .limit(256 * 1024)
            .read_to_vec()
            .map_err(|_| HttpError)
    }

    fn post_form_any_status(&self, url: &str, body: &str) -> Result<(u16, Vec<u8>), HttpError> {
        validate_public_https(url)?;
        post_any_status(&self.agent, url, body)
    }
}

/// Loopback HTTP is available only through this client. Production `serve` never
/// installs it, and a release binary has no other path that constructs it.
pub struct LoopbackClient {
    agent: ureq::Agent,
}

impl LoopbackClient {
    pub fn new() -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(8)))
            .http_status_as_error(true)
            .https_only(false)
            .max_redirects(0)
            .max_redirects_will_error(true)
            .proxy(None)
            .build()
            .into();
        Self { agent }
    }
}

impl Default for LoopbackClient {
    fn default() -> Self {
        Self::new()
    }
}

impl HttpClient for LoopbackClient {
    fn get(&self, url: &str) -> Result<Vec<u8>, HttpError> {
        validate_loopback_http(url)?;
        let mut response = self.agent.get(url).call().map_err(|_| HttpError)?;
        response
            .body_mut()
            .with_config()
            .limit(256 * 1024)
            .read_to_vec()
            .map_err(|_| HttpError)
    }

    fn post_form(&self, url: &str, body: &str) -> Result<Vec<u8>, HttpError> {
        validate_loopback_http(url)?;
        let mut response = self
            .agent
            .post(url)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .send(body)
            .map_err(|_| HttpError)?;
        response
            .body_mut()
            .with_config()
            .limit(256 * 1024)
            .read_to_vec()
            .map_err(|_| HttpError)
    }

    fn post_form_any_status(&self, url: &str, body: &str) -> Result<(u16, Vec<u8>), HttpError> {
        validate_loopback_http(url)?;
        post_any_status(&self.agent, url, body)
    }
}

fn post_any_status(
    agent: &ureq::Agent,
    url: &str,
    body: &str,
) -> Result<(u16, Vec<u8>), HttpError> {
    let mut response = agent
        .post(url)
        .config()
        .http_status_as_error(false)
        .build()
        .header("Content-Type", "application/x-www-form-urlencoded")
        .send(body)
        .map_err(|_| HttpError)?;
    let status = response.status().as_u16();
    let bytes = response
        .body_mut()
        .with_config()
        .limit(256 * 1024)
        .read_to_vec()
        .map_err(|_| HttpError)?;
    Ok((status, bytes))
}

pub fn parse_https_url(url: &str) -> Result<Url, HttpError> {
    let parsed = Url::parse(url).map_err(|_| HttpError)?;
    if parsed.scheme() != "https" {
        return Err(HttpError);
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(HttpError);
    }
    if parsed.host_str().is_none() {
        return Err(HttpError);
    }
    Ok(parsed)
}

pub fn validate_discovered_url(url: &str, loopback_ok: bool) -> Result<(), HttpError> {
    if loopback_ok && validate_loopback_http(url).is_ok() {
        return Ok(());
    }
    validate_public_https(url)
}

fn validate_public_https(url: &str) -> Result<(), HttpError> {
    let parsed = parse_https_url(url)?;
    let host = parsed.host_str().ok_or(HttpError)?;
    if host.eq_ignore_ascii_case("localhost") {
        return Err(HttpError);
    }
    let port = parsed.port_or_known_default().unwrap_or(443);
    let addrs = (host, port).to_socket_addrs().map_err(|_| HttpError)?;
    let mut any = false;
    for addr in addrs {
        any = true;
        if !is_public_ip(addr.ip()) {
            return Err(HttpError);
        }
    }
    if !any {
        return Err(HttpError);
    }
    Ok(())
}

fn validate_loopback_http(url: &str) -> Result<(), HttpError> {
    let parsed = Url::parse(url).map_err(|_| HttpError)?;
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return Err(HttpError);
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(HttpError);
    }
    match parsed.host_str() {
        Some("127.0.0.1" | "localhost" | "::1") => Ok(()),
        _ => Err(HttpError),
    }
}

fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => is_public_v4(v),
        IpAddr::V6(v) => is_public_v6(v),
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    !(ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_unspecified()
        || ip.is_multicast()
        || o[0] == 0
        || o[0] >= 224
        || (o[0] == 100 && (o[1] & 0xc0) == 64)
        || (o[0] == 169 && o[1] == 254)
        || (o[0] == 192 && o[1] == 0 && o[2] == 0)
        || (o[0] == 192 && o[1] == 0 && o[2] == 2)
        || (o[0] == 198 && (o[1] == 18 || o[1] == 19))
        || (o[0] == 198 && o[1] == 51 && o[2] == 100)
        || (o[0] == 203 && o[1] == 0 && o[2] == 113))
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    if ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() {
        return false;
    }
    let s = ip.segments();
    if (s[0] & 0xfe00) == 0xfc00 {
        return false;
    }
    if (s[0] & 0xffc0) == 0xfe80 {
        return false;
    }
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_public_v4(v4);
    }
    true
}

fn registry() -> &'static Mutex<HashMap<PathBuf, Arc<dyn HttpClient>>> {
    static REGISTRY: OnceLock<Mutex<HashMap<PathBuf, Arc<dyn HttpClient>>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Bind a client for one state directory. Production uses [`UreqClient`].
/// Tests install [`LoopbackClient`]. A release `serve` never calls this.
pub fn install(state_dir: &Path, client: Arc<dyn HttpClient>) {
    if let Ok(mut map) = registry().lock() {
        map.insert(state_dir.to_path_buf(), client);
    }
}

pub fn client_for(state_dir: &Path) -> Arc<dyn HttpClient> {
    if let Ok(map) = registry().lock()
        && let Some(client) = map.get(state_dir)
    {
        return client.clone();
    }
    Arc::new(UreqClient::new())
}

pub fn loopback_allowed(state_dir: &Path) -> bool {
    registry()
        .lock()
        .ok()
        .is_some_and(|map| map.contains_key(state_dir))
}
