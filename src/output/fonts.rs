//! Report fonts: the two bundled families, and families the owner installs from
//! Google Fonts. Nothing is fetched unless an owner asks for it with their own
//! API key, and never while a PDF is made.
use crate::access::{ActorVia, record_audit};
use crate::auth::Caller;
use crate::http::error::{ApiError, ApiResult};
use crate::http::state::AppState;
use crate::meta::Registry;
use axum::http::StatusCode;
use formalys_report::{Family, bundled_face, install_face, usable_face};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{DefaultConnector, NextTimeout};

pub const DEFAULT_FONT: &str = "Roboto";
pub const THAI_FONT: &str = "Noto Sans Thai";
const CATALOG_HOST: &str = "www.googleapis.com";
const FILE_HOST: &str = "fonts.gstatic.com";
const MAX_FONT_BYTES: u64 = 20 * 1024 * 1024;
const MAX_CATALOG_BYTES: u64 = 8 * 1024 * 1024;
const MAX_INSTALLED: i64 = 40;
const VARIANTS: [&str; 4] = ["regular", "700", "italic", "700italic"];
const KEY_FILE: &str = "google-fonts.key";

/// The status the other side answered with, if it answered.
#[derive(Debug)]
pub struct FetchError(pub Option<u16>);

pub trait FontSource: Send + Sync {
    fn get(&self, url: &str, limit: u64) -> Result<Vec<u8>, FetchError>;
}

/// Public addresses only; the transport connects to what this returns.
#[derive(Debug)]
struct PublicOnly(DefaultResolver);

impl Resolver for PublicOnly {
    fn resolve(
        &self,
        uri: &ureq::http::Uri,
        config: &ureq::config::Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let resolved = self.0.resolve(uri, config, timeout)?;
        if resolved.is_empty()
            || resolved
                .iter()
                .any(|address| !crate::auth::http::is_public_ip(address.ip()))
        {
            return Err(ureq::Error::HostNotFound);
        }
        Ok(resolved)
    }

    fn empty(&self) -> ResolvedSocketAddrs {
        self.0.empty()
    }
}

/// An HTTPS address on one of the two hosts, without credentials or a port.
fn allowed(url: &str, host: &str) -> bool {
    url::Url::parse(url).is_ok_and(|url| {
        url.scheme() == "https"
            && url.host_str() == Some(host)
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
    })
}

struct Google;

impl FontSource for Google {
    fn get(&self, url: &str, limit: u64) -> Result<Vec<u8>, FetchError> {
        if !allowed(url, CATALOG_HOST) && !allowed(url, FILE_HOST) {
            return Err(FetchError(None));
        }
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(20)))
            .https_only(true)
            .max_redirects(0)
            .max_redirects_will_error(true)
            .proxy(None)
            .build();
        let agent = ureq::Agent::with_parts(
            config,
            DefaultConnector::default(),
            PublicOnly(DefaultResolver::default()),
        );
        let mut response = agent.get(url).call().map_err(|error| match error {
            ureq::Error::StatusCode(status) => FetchError(Some(status)),
            _ => FetchError(None),
        })?;
        if !response.status().is_success() {
            return Err(FetchError(Some(response.status().as_u16())));
        }
        response
            .body_mut()
            .with_config()
            .limit(limit)
            .read_to_vec()
            .map_err(|_| FetchError(None))
    }
}

/// Debug builds can stand in for Google in one instance, for tests.
#[cfg(debug_assertions)]
pub mod testing {
    use super::FontSource;
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, LazyLock, Mutex};

    type Sources = Mutex<HashMap<PathBuf, Arc<dyn FontSource>>>;
    static SOURCES: LazyLock<Sources> = LazyLock::new(Mutex::default);

    pub fn set_source(directory: &Path, source: Arc<dyn FontSource>) {
        if let Ok(mut sources) = SOURCES.lock() {
            sources.insert(directory.to_path_buf(), source);
        }
    }

    pub(super) fn source(directory: &Path) -> Option<Arc<dyn FontSource>> {
        SOURCES.lock().ok()?.get(directory).cloned()
    }
}

fn source(directory: &Path) -> Arc<dyn FontSource> {
    #[cfg(debug_assertions)]
    if let Some(found) = testing::source(directory) {
        return found;
    }
    let _ = directory;
    Arc::new(Google)
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Installed {
    family: String,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    subsets: Vec<String>,
    /// Variant name to the SHA-256 of its file.
    variants: BTreeMap<String, String>,
    checksum: String,
    license: String,
    installed_at: String,
}

#[derive(Debug, Deserialize)]
struct CatalogFont {
    family: String,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    subsets: Vec<String>,
    #[serde(default)]
    variants: Vec<String>,
    #[serde(default)]
    files: BTreeMap<String, String>,
    #[serde(default)]
    category: Option<String>,
}

fn file_path(directory: &Path, sha: &str) -> PathBuf {
    directory.join("fonts").join(format!("{sha}.ttf"))
}

/// Written beside the target and renamed, readable by the service only.
fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let temporary = path.with_extension("tmp");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temporary)?;
    file.write_all(data)?;
    file.sync_all()?;
    std::fs::rename(&temporary, path)
}

fn api_key(directory: &Path) -> Option<String> {
    let key = std::fs::read_to_string(directory.join(KEY_FILE)).ok()?;
    let key = key.trim();
    (!key.is_empty()).then(|| key.to_string())
}

fn installed(db: &Connection) -> rusqlite::Result<Vec<Installed>> {
    let mut statement = db.prepare("SELECT json FROM FW_Font ORDER BY family")?;
    let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
    let mut out = Vec::new();
    for row in rows {
        out.extend(serde_json::from_str(&row?).ok());
    }
    Ok(out)
}

fn find(db: &Connection, family: &str) -> rusqlite::Result<Option<Installed>> {
    let found: Option<String> = db
        .query_row(
            "SELECT json FROM FW_Font WHERE family=?1",
            [family],
            |row| row.get(0),
        )
        .optional()?;
    Ok(found.and_then(|text| serde_json::from_str(&text).ok()))
}

/// The font names a report layout asks for.
fn requested(value: &Value, out: &mut BTreeSet<String>) {
    match value {
        Value::Object(map) => {
            for (key, value) in map {
                match value {
                    Value::String(name) if key == "defaultFont" || key == "fontFamily" => {
                        out.insert(name.clone());
                    }
                    other => requested(other, out),
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|item| requested(item, out)),
        _ => {}
    }
}

/// The installed faces a layout uses, read from local files. A font that is not
/// installed, or whose file is gone, prints in the default family.
pub(super) fn faces(db: &Connection, directory: &Path, layout: &Value) -> BTreeMap<String, Family> {
    let mut names = BTreeSet::new();
    requested(layout, &mut names);
    let mut out = BTreeMap::new();
    for name in names {
        let Ok(Some(font)) = find(db, &name) else {
            continue;
        };
        let load = |variant: &str| {
            let sha = font.variants.get(variant)?;
            let data = std::fs::read(file_path(directory, sha)).ok()?;
            install_face(sha, data)
        };
        if let Some(regular) = load("regular") {
            let bold = load("700").unwrap_or(regular);
            out.insert(name, Family::Installed { regular, bold });
        }
    }
    out
}

fn require_owner(db: &Connection, caller: &Caller) -> ApiResult<()> {
    let owner = caller.is_owner
        && crate::access::account_enabled(db, caller.account_id)
        && crate::auth::store::is_owner(db, caller.account_id)?;
    if owner {
        Ok(())
    } else {
        Err(ApiError::forbidden())
    }
}

fn audit(db: &Connection, caller: &Caller, operation: &str) -> ApiResult<()> {
    record_audit(
        db,
        Some(caller.account_id),
        ActorVia::Session,
        "",
        operation,
        "success",
    )?;
    Ok(())
}

async fn owner_access(state: &AppState, caller: Caller, operation: &'static str) -> ApiResult<()> {
    state
        .db(move |db| {
            let tx = db.transaction()?;
            require_owner(&tx, &caller)?;
            audit(&tx, &caller, operation)?;
            tx.commit()?;
            Ok(())
        })
        .await
}

async fn signed_in(state: &AppState, caller: &Caller) -> ApiResult<()> {
    let account = caller.account_id;
    state
        .db(move |db| {
            if crate::access::account_enabled(db, account) {
                Ok(())
            } else {
                Err(ApiError::unauthenticated())
            }
        })
        .await
}

/// Variant names only: where the files are is not part of the answer.
fn public(font: &Installed) -> Value {
    let variants: BTreeMap<&str, &str> = font
        .variants
        .keys()
        .map(|key| (key.as_str(), key.as_str()))
        .collect();
    json!({
        "family": font.family,
        "version": font.version,
        "subsets": font.subsets,
        "variants": variants,
        "checksum": font.checksum,
        "license": font.license,
        "installedAt": font.installed_at,
    })
}

pub async fn list(state: AppState, caller: Caller) -> ApiResult<Value> {
    signed_in(&state, &caller).await?;
    let found = state.db(|db| Ok(installed(db)?)).await?;
    let mut fonts = vec![
        json!({"family": DEFAULT_FONT, "builtIn": true}),
        json!({"family": THAI_FONT, "builtIn": true, "subsets": ["latin", "thai"],
            "variants": {"regular": "regular", "700": "700", "italic": "italic", "700italic": "700italic"}}),
    ];
    fonts.extend(found.iter().map(|font| {
        let mut value = public(font);
        value["builtIn"] = json!(false);
        value
    }));
    Ok(json!({"defaultFont": DEFAULT_FONT, "fonts": fonts}))
}

pub async fn settings(state: AppState, caller: Caller) -> ApiResult<Value> {
    owner_access(&state, caller, "font.settings.read").await?;
    let key = api_key(&state.instance.state_dir);
    let masked = key.as_deref().map(|key| {
        let tail: String = key
            .chars()
            .skip(key.chars().count().saturating_sub(4))
            .collect();
        format!("••••{tail}")
    });
    Ok(json!({"configured": key.is_some(), "maskedKey": masked.unwrap_or_default()}))
}

/// The key is kept in a private file of the state directory, not in the
/// database, so it is in no export. An empty key removes it.
pub async fn save_settings(state: AppState, caller: Caller, key: String) -> ApiResult<Value> {
    let key = key.trim().to_string();
    let shaped = key.len() <= 200
        && key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));
    if !shaped {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid",
            "This is not a Google Fonts API key",
        ));
    }
    owner_access(&state, caller, "font.settings.write").await?;
    let path = state.instance.state_dir.join(KEY_FILE);
    if key.is_empty() {
        match std::fs::remove_file(path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(ApiError::internal());
            }
            _ => {}
        }
    } else {
        write_private(&path, key.as_bytes()).map_err(|_| ApiError::internal())?;
    }
    Ok(json!({"ok": true, "configured": !key.is_empty()}))
}

fn upstream(message: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::BAD_GATEWAY, "upstream", message)
}

fn fetch_catalog(source: &dyn FontSource, key: &str) -> ApiResult<Vec<CatalogFont>> {
    #[derive(Deserialize)]
    struct Catalog {
        items: Vec<CatalogFont>,
    }
    // The key is checked when saved, so it needs no escaping. The address is
    // never put into an error or a log.
    let url = format!("https://{CATALOG_HOST}/webfonts/v1/webfonts?sort=alpha&key={key}");
    let body = source
        .get(&url, MAX_CATALOG_BYTES)
        .map_err(|error| match error.0 {
            Some(status) => upstream(format!("Google Fonts returned HTTP {status}")),
            None => upstream("Google Fonts could not be reached"),
        })?;
    serde_json::from_slice::<Catalog>(&body)
        .map(|catalog| catalog.items)
        .map_err(|_| upstream("Google Fonts returned an unreadable catalogue"))
}

fn configured_key(directory: &Path) -> ApiResult<String> {
    api_key(directory)
        .ok_or_else(|| ApiError::conflict("conflict", "Google Fonts API key is not configured"))
}

pub async fn catalog(state: AppState, caller: Caller) -> ApiResult<Value> {
    owner_access(&state, caller, "font.catalog").await?;
    let directory = state.instance.state_dir.clone();
    let key = configured_key(&directory)?;
    let source = source(&directory);
    let fonts = tokio::task::spawn_blocking(move || fetch_catalog(source.as_ref(), &key))
        .await
        .map_err(|_| ApiError::internal())??;
    let fonts: Vec<Value> = fonts
        .iter()
        .map(|font| {
            json!({"family": font.family, "variants": font.variants, "subsets": font.subsets,
                "category": font.category, "version": font.version})
        })
        .collect();
    Ok(json!({ "fonts": fonts }))
}

/// Letters, digits, spaces, `_` and `-`.
fn safe_family(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 100
        && name.trim() == name
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '_' | '-'))
}

fn is_font(data: &[u8]) -> bool {
    (data.starts_with(&[0, 1, 0, 0]) || data.starts_with(b"OTTO")) && usable_face(data)
}

/// Variant name, source address and font bytes.
type VariantFile = (&'static str, String, Vec<u8>);

/// Downloads the four variants of one family and checks each before any is stored.
fn download(
    source: &dyn FontSource,
    key: &str,
    family: &str,
) -> ApiResult<(CatalogFont, Vec<VariantFile>)> {
    let item = fetch_catalog(source, key)?
        .into_iter()
        .find(|font| font.family == family)
        .ok_or_else(ApiError::not_found)?;
    let mut files = Vec::new();
    for variant in VARIANTS {
        let Some(address) = item.files.get(variant) else {
            continue;
        };
        let address = match address.strip_prefix("http:") {
            Some(rest) => format!("https:{rest}"),
            None => address.clone(),
        };
        if !allowed(&address, FILE_HOST) {
            return Err(upstream("Google Fonts returned an untrusted font URL"));
        }
        let data = source
            .get(&address, MAX_FONT_BYTES)
            .map_err(|_| upstream("A font file could not be downloaded"))?;
        if data.len() as u64 > MAX_FONT_BYTES || !is_font(&data) {
            return Err(upstream("Downloaded font is not a supported TTF/OTF file"));
        }
        let sha = crate::data::files::hex(&Sha256::digest(&data));
        files.push((variant, sha, data));
    }
    if !files.iter().any(|(variant, _, _)| *variant == "regular") {
        return Err(upstream("The font has no regular TTF variant"));
    }
    Ok((item, files))
}

/// One install or removal at a time, so files and rows stay in step.
static CHANGES: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub async fn install(state: AppState, caller: Caller, family: String) -> ApiResult<Value> {
    owner_access(&state, caller.clone(), "font.install.start").await?;
    if family == DEFAULT_FONT || family == THAI_FONT {
        return Err(ApiError::conflict("conflict", "This font is built in"));
    }
    if !safe_family(&family) {
        return Err(ApiError::not_found());
    }
    let _changes = CHANGES.lock().await;
    let directory = state.instance.state_dir.clone();
    let key = configured_key(&directory)?;
    let source = source(&directory);
    let name = family.clone();
    let stored = directory.clone();
    let (item, variants, checksum) = tokio::task::spawn_blocking(move || {
        let (item, files) = download(source.as_ref(), &key, &name)?;
        std::fs::create_dir_all(stored.join("fonts")).map_err(|_| ApiError::internal())?;
        let mut variants = BTreeMap::new();
        let mut all = Sha256::new();
        for (variant, sha, data) in files {
            write_private(&file_path(&stored, &sha), &data).map_err(|_| ApiError::internal())?;
            all.update(sha.as_bytes());
            variants.insert(variant.to_string(), sha);
        }
        Ok::<_, ApiError>((item, variants, crate::data::files::hex(&all.finalize())))
    })
    .await
    .map_err(|_| ApiError::internal())??;
    state
        .db(move |db| {
            let tx = db.transaction()?;
            require_owner(&tx, &caller)?;
            let others: i64 = tx.query_row(
                "SELECT count(*) FROM FW_Font WHERE family<>?1",
                [&family],
                |row| row.get(0),
            )?;
            if others >= MAX_INSTALLED {
                return Err(ApiError::conflict(
                    "conflict",
                    "Too many fonts. Remove one first",
                ));
            }
            let installed_at: String =
                tx.query_row("SELECT strftime('%Y-%m-%dT%H:%M:%SZ','now')", [], |row| {
                    row.get(0)
                })?;
            let font = Installed {
                family: family.clone(),
                version: item.version,
                subsets: item.subsets,
                variants,
                checksum,
                license: "See Google Fonts family license".into(),
                installed_at,
            };
            let text = serde_json::to_string(&font).map_err(|_| ApiError::internal())?;
            tx.execute(
                "INSERT INTO FW_Font(family, json) VALUES(?1, ?2)
                 ON CONFLICT(family) DO UPDATE SET json=excluded.json, installedAt=unixepoch()",
                [&family, &text],
            )?;
            audit(&tx, &caller, "font.install")?;
            tx.commit()?;
            Ok(public(&font))
        })
        .await
}

pub async fn remove(
    state: AppState,
    caller: Caller,
    registry: Arc<Registry>,
    family: String,
) -> ApiResult<Value> {
    let _changes = CHANGES.lock().await;
    let directory = state.instance.state_dir.clone();
    state
        .db(move |db| {
            let tx = db.transaction()?;
            require_owner(&tx, &caller)?;
            let used: Vec<&str> = registry
                .all_reports()
                .into_iter()
                .filter(|report| {
                    let mut names = BTreeSet::new();
                    if let Ok(value) = serde_json::to_value(report) {
                        requested(&value, &mut names);
                    }
                    names.contains(&family)
                })
                .map(|report| report.name.as_str())
                .collect();
            if !used.is_empty() {
                return Err(ApiError::conflict(
                    "conflict",
                    format!("Font is used by: {}", used.join(", ")),
                ));
            }
            let gone = find(&tx, &family)?;
            tx.execute("DELETE FROM FW_Font WHERE family=?1", [&family])?;
            let kept: BTreeSet<String> = installed(&tx)?
                .into_iter()
                .flat_map(|font| font.variants.into_values())
                .collect();
            audit(&tx, &caller, "font.remove")?;
            tx.commit()?;
            for sha in gone
                .into_iter()
                .flat_map(|font| font.variants.into_values())
            {
                if !kept.contains(&sha) {
                    let _ = std::fs::remove_file(file_path(&directory, &sha));
                }
            }
            Ok(json!({"ok": true}))
        })
        .await
}

pub async fn file(
    state: AppState,
    caller: Caller,
    family: String,
    variant: String,
) -> ApiResult<Vec<u8>> {
    signed_in(&state, &caller).await?;
    let bold = variant.starts_with("700");
    if family == THAI_FONT {
        return bundled_face(Family::NotoSansThai, bold)
            .map(<[u8]>::to_vec)
            .ok_or_else(ApiError::not_found);
    }
    let name = family.clone();
    let font = state.db(move |db| Ok(find(db, &name)?)).await?;
    let fallback = if variant.contains("italic") {
        "italic"
    } else if variant == "700" {
        "700"
    } else {
        "regular"
    };
    let sha = font
        .as_ref()
        .and_then(|font| {
            [variant.as_str(), fallback, "regular"]
                .into_iter()
                .find_map(|key| font.variants.get(key))
        })
        .ok_or_else(ApiError::not_found)?;
    std::fs::read(file_path(&state.instance.state_dir, sha)).map_err(|_| ApiError::not_found())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_two_hosts_over_https_are_fetched() {
        assert!(allowed("https://fonts.gstatic.com/s/a.ttf", FILE_HOST));
        for url in [
            "http://fonts.gstatic.com/a.ttf",
            "https://fonts.gstatic.com.example.test/a.ttf",
            "https://fonts.gstatic.com:8443/a.ttf",
            "https://user@fonts.gstatic.com/a.ttf",
            "https://127.0.0.1/a.ttf",
        ] {
            assert!(!allowed(url, FILE_HOST), "{url}");
        }
        assert!(Google.get("https://example.test/", 10).is_err());
    }
}
