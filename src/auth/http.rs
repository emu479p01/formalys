//! Injectable outbound HTTP for JWKS and OIDC. Tests bind a loopback issuer.
#[cfg(debug_assertions)]
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Mutex, OnceLock},
};
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    path::Path,
    sync::Arc,
    time::Duration,
};
use ureq::unversioned::{
    resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver},
    transport::{DefaultConnector, NextTimeout},
};
use url::{Host, Url};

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
        Self::with_resolver(DefaultResolver::default())
    }

    /// Whatever the resolver answers, only public addresses are connected to.
    pub fn with_resolver(resolver: impl Resolver) -> Self {
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(8)))
            .http_status_as_error(true)
            .https_only(true)
            .max_redirects(0)
            .max_redirects_will_error(true)
            .proxy(None)
            .build();
        let agent =
            ureq::Agent::with_parts(config, DefaultConnector::default(), PinPublic(resolver));
        Self { agent }
    }
}

/// Refuses a whole answer that holds any non-public address. The transport
/// connects only to what is returned here, so DNS is not asked a second time.
#[derive(Debug)]
struct PinPublic<R>(R);

impl<R: Resolver> Resolver for PinPublic<R> {
    fn resolve(
        &self,
        uri: &ureq::http::Uri,
        config: &ureq::config::Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        pin_public_addrs(&self.0.resolve(uri, config, timeout)?)
    }

    fn empty(&self) -> ResolvedSocketAddrs {
        self.0.empty()
    }
}

fn pin_public_addrs(resolved: &ResolvedSocketAddrs) -> Result<ResolvedSocketAddrs, ureq::Error> {
    let mut checked = DefaultResolver::default().empty();
    if resolved.is_empty() {
        return Err(ureq::Error::HostNotFound);
    }
    for addr in resolved {
        if !is_public_ip(addr.ip()) {
            return Err(ureq::Error::HostNotFound);
        }
        checked.push(*addr);
    }
    Ok(checked)
}

impl Default for UreqClient {
    fn default() -> Self {
        Self::new()
    }
}

impl HttpClient for UreqClient {
    fn get(&self, url: &str) -> Result<Vec<u8>, HttpError> {
        validate_public_https(url)?;
        let response = self.agent.get(url).call().map_err(|_| HttpError)?;
        success_body(response)
    }

    fn post_form(&self, url: &str, body: &str) -> Result<Vec<u8>, HttpError> {
        validate_public_https(url)?;
        let response = self
            .agent
            .post(url)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .send(body)
            .map_err(|_| HttpError)?;
        success_body(response)
    }

    fn post_form_any_status(&self, url: &str, body: &str) -> Result<(u16, Vec<u8>), HttpError> {
        validate_public_https(url)?;
        post_any_status(&self.agent, url, body)
    }
}

/// Loopback HTTP is available only through this client. It exists in debug
/// builds for tests; a release build does not contain it.
#[cfg(debug_assertions)]
pub struct LoopbackClient {
    agent: ureq::Agent,
}

#[cfg(debug_assertions)]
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

#[cfg(debug_assertions)]
impl Default for LoopbackClient {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(debug_assertions)]
impl HttpClient for LoopbackClient {
    fn get(&self, url: &str) -> Result<Vec<u8>, HttpError> {
        validate_loopback_http(url)?;
        let response = self.agent.get(url).call().map_err(|_| HttpError)?;
        success_body(response)
    }

    fn post_form(&self, url: &str, body: &str) -> Result<Vec<u8>, HttpError> {
        validate_loopback_http(url)?;
        let response = self
            .agent
            .post(url)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .send(body)
            .map_err(|_| HttpError)?;
        success_body(response)
    }

    fn post_form_any_status(&self, url: &str, body: &str) -> Result<(u16, Vec<u8>), HttpError> {
        validate_loopback_http(url)?;
        post_any_status(&self.agent, url, body)
    }
}

/// An unfollowed redirect is not an answer: only 2xx carries a usable body.
fn success_body(mut response: ureq::http::Response<ureq::Body>) -> Result<Vec<u8>, HttpError> {
    if !response.status().is_success() {
        return Err(HttpError);
    }
    response
        .body_mut()
        .with_config()
        .limit(256 * 1024)
        .read_to_vec()
        .map_err(|_| HttpError)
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
    if response.status().is_redirection() {
        return Err(HttpError);
    }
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
    if parsed.host().is_none() {
        return Err(HttpError);
    }
    Ok(parsed)
}

pub fn validate_discovered_url(url: &str, loopback_ok: bool) -> Result<(), HttpError> {
    #[cfg(debug_assertions)]
    if loopback_ok && validate_loopback_http(url).is_ok() {
        return Ok(());
    }
    #[cfg(not(debug_assertions))]
    let _ = loopback_ok;
    validate_public_https(url)
}

fn validate_public_https(url: &str) -> Result<(), HttpError> {
    let parsed = parse_https_url(url)?;
    match parsed.host() {
        Some(Host::Domain(host)) if host.eq_ignore_ascii_case("localhost") => Err(HttpError),
        Some(Host::Ipv4(ip)) if !is_public_v4(ip) => Err(HttpError),
        Some(Host::Ipv6(ip)) if !is_public_v6(ip) => Err(HttpError),
        Some(_) => Ok(()),
        None => Err(HttpError),
    }
}

#[cfg(debug_assertions)]
fn validate_loopback_http(url: &str) -> Result<(), HttpError> {
    let parsed = Url::parse(url).map_err(|_| HttpError)?;
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return Err(HttpError);
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(HttpError);
    }
    match parsed.host() {
        Some(Host::Domain(host)) if host.eq_ignore_ascii_case("localhost") => Ok(()),
        Some(Host::Ipv4(ip)) if ip.is_loopback() => Ok(()),
        Some(Host::Ipv6(ip)) if ip.is_loopback() => Ok(()),
        _ => Err(HttpError),
    }
}

pub fn is_public_ip(ip: IpAddr) -> bool {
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
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_public_v4(v4);
    }
    let s = ip.segments();
    if (s[0] & 0xe000) != 0x2000 {
        return false;
    }
    // 2001::/23 IETF protocol assignments, including Teredo, benchmarking and ORCHID.
    if s[0] == 0x2001 && s[1] < 0x0200 {
        return false;
    }
    // 2001:db8::/32 documentation
    if s[0] == 0x2001 && s[1] == 0x0db8 {
        return false;
    }
    // 2002::/16 6to4
    if s[0] == 0x2002 {
        return false;
    }
    // 3fff::/20 documentation
    if s[0] == 0x3fff && (s[1] & 0xf000) == 0 {
        return false;
    }
    true
}

#[cfg(debug_assertions)]
fn registry() -> &'static Mutex<HashMap<PathBuf, Arc<dyn HttpClient>>> {
    static REGISTRY: OnceLock<Mutex<HashMap<PathBuf, Arc<dyn HttpClient>>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Bind a test client for one state directory. Debug builds only.
#[cfg(debug_assertions)]
pub fn install(state_dir: &Path, client: Arc<dyn HttpClient>) {
    if let Ok(mut map) = registry().lock() {
        map.insert(state_dir.to_path_buf(), client);
    }
}

pub fn client_for(state_dir: &Path) -> Arc<dyn HttpClient> {
    #[cfg(debug_assertions)]
    if let Ok(map) = registry().lock()
        && let Some(client) = map.get(state_dir)
    {
        return client.clone();
    }
    #[cfg(not(debug_assertions))]
    let _ = state_dir;
    Arc::new(UreqClient::new())
}

/// Always false in a release build.
pub fn loopback_allowed(state_dir: &Path) -> bool {
    #[cfg(debug_assertions)]
    {
        registry()
            .lock()
            .ok()
            .is_some_and(|map| map.contains_key(state_dir))
    }
    #[cfg(not(debug_assertions))]
    {
        let _ = state_dir;
        false
    }
}
