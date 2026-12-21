//! Injectable outbound HTTP for JWKS and OIDC. Tests bind a loopback issuer.
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};

#[derive(Debug)]
pub struct HttpError;

pub trait HttpClient: Send + Sync {
    fn get(&self, url: &str) -> Result<Vec<u8>, HttpError>;
    fn post_form(&self, url: &str, body: &str) -> Result<Vec<u8>, HttpError>;
}

pub struct UreqClient {
    agent: ureq::Agent,
}

impl UreqClient {
    pub fn new() -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(8)))
            .http_status_as_error(true)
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
        if !allowed_url(url) {
            return Err(HttpError);
        }
        let mut response = self.agent.get(url).call().map_err(|_| HttpError)?;
        response
            .body_mut()
            .with_config()
            .limit(256 * 1024)
            .read_to_vec()
            .map_err(|_| HttpError)
    }

    fn post_form(&self, url: &str, body: &str) -> Result<Vec<u8>, HttpError> {
        if !allowed_url(url) {
            return Err(HttpError);
        }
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
}

fn allowed_url(url: &str) -> bool {
    if url.starts_with("https://") {
        return true;
    }
    let Some(rest) = url.strip_prefix("http://") else {
        return false;
    };
    let host = rest.split(['/', ':']).next().unwrap_or("");
    matches!(host, "127.0.0.1" | "localhost" | "[::1]")
}

fn registry() -> &'static Mutex<HashMap<PathBuf, Arc<dyn HttpClient>>> {
    static REGISTRY: OnceLock<Mutex<HashMap<PathBuf, Arc<dyn HttpClient>>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Bind a client for one state directory. Production uses [`UreqClient`].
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
