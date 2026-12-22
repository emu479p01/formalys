//! The data validation report: one scan shared by concurrent requests and kept
//! for a few minutes so that later pages address the same list.
use crate::access::{ActorVia, PolicyGrants, record_audit};
use crate::auth::Caller;
use crate::data::DataPolicy;
use crate::data::validation::{Violation, check_rows, tables};
use crate::http::error::{ApiError, ApiResult};
use crate::http::state::AppState;
use crate::meta::Registry;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

const TTL: Duration = Duration::from_secs(5 * 60);
const CHUNK_ROWS: i64 = 2_000;
const STORED_LIMIT: usize = 100_000;
const PAGE_SIZE: usize = 500;

struct Scan {
    registry: Arc<Registry>,
    /// Order of this scan's start among all requests.
    started: u64,
    completed: Instant,
    scan_id: String,
    scanned_at: String,
    /// Every problem found, also past the stored limit.
    count: usize,
    violations: Vec<Violation>,
}

#[derive(Default)]
struct Instance {
    cache: Mutex<Option<Arc<Scan>>>,
    scanning: tokio::sync::Mutex<()>,
}

static INSTANCES: LazyLock<Mutex<HashMap<PathBuf, Arc<Instance>>>> = LazyLock::new(Mutex::default);
static SEQUENCE: AtomicU64 = AtomicU64::new(1);

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn instance(directory: &Path) -> Arc<Instance> {
    lock(&INSTANCES)
        .entry(directory.to_path_buf())
        .or_default()
        .clone()
}

fn fresh(completed: Instant, now: Instant) -> bool {
    now.duration_since(completed) < TTL
}

/// The cached scan, if it is young enough and of the current metadata.
fn cached(instance: &Instance, registry: &Arc<Registry>) -> Option<Arc<Scan>> {
    let mut cache = lock(&instance.cache);
    if cache.as_ref().is_some_and(|scan| {
        !fresh(scan.completed, Instant::now()) || !Arc::ptr_eq(&scan.registry, registry)
    }) {
        *cache = None;
    }
    cache.clone()
}

/// Drops the kept scan of an instance, as expiry does.
pub fn forget(directory: &Path) {
    *lock(&instance(directory).cache) = None;
}

fn scan(state: &AppState, caller: &Caller, registry: Arc<Registry>) -> ApiResult<Scan> {
    let started = SEQUENCE.fetch_add(1, Ordering::SeqCst);
    let db = super::open_reader(state).map_err(|_| ApiError::internal())?;
    let scanned_at: String =
        db.query_row("SELECT strftime('%Y-%m-%dT%H:%M:%fZ','now')", [], |row| {
            row.get(0)
        })?;
    let grants = PolicyGrants {
        registry: registry.as_ref(),
    };
    let policy = DataPolicy {
        environment: state.instance.environment,
        owner: true,
        account_id: caller.account_id,
        email: &caller.email,
        via: ActorVia::Session,
        grants: &grants,
    };
    let mut violations = Vec::new();
    let mut count = 0;
    for table in tables(&registry) {
        let mut after = Some(0);
        while let Some(from) = after {
            // Each chunk is its own short read, so writes carry on.
            let (found, next) = check_rows(&db, &registry, &policy, &table, from, CHUNK_ROWS)
                .map_err(|_| ApiError::internal())?;
            count += found.len();
            let room = STORED_LIMIT - violations.len();
            violations.extend(found.into_iter().take(room));
            after = next;
        }
    }
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(|_| ApiError::internal())?;
    drop(policy);
    drop(grants);
    Ok(Scan {
        registry,
        started,
        completed: Instant::now(),
        scan_id: crate::data::files::hex(&random),
        scanned_at,
        count,
        violations,
    })
}

async fn current(
    state: &AppState,
    caller: &Caller,
    instance: &Arc<Instance>,
    registry: Arc<Registry>,
    refresh: bool,
) -> ApiResult<Arc<Scan>> {
    let arrived = SEQUENCE.fetch_add(1, Ordering::SeqCst);
    if !refresh && let Some(scan) = cached(instance, &registry) {
        return Ok(scan);
    }
    let _scanning = instance.scanning.lock().await;
    // A scan that began after this request arrived has read what it asks about.
    if let Some(scan) = cached(instance, &registry)
        && (!refresh || scan.started > arrived)
    {
        return Ok(scan);
    }
    let (state, caller) = (state.clone(), caller.clone());
    let done = tokio::task::spawn_blocking(move || scan(&state, &caller, registry))
        .await
        .map_err(|_| ApiError::internal())??;
    let done = Arc::new(done);
    *lock(&instance.cache) = Some(done.clone());
    // The list can hold 100,000 entries: free it even if nobody asks again.
    let (owner, id) = (Arc::downgrade(instance), done.scan_id.clone());
    tokio::spawn(async move {
        tokio::time::sleep(TTL).await;
        if let Some(instance) = owner.upgrade() {
            let mut cache = lock(&instance.cache);
            if cache.as_ref().is_some_and(|scan| scan.scan_id == id) {
                *cache = None;
            }
        }
    });
    Ok(done)
}

pub async fn report(
    state: AppState,
    caller: Caller,
    query: HashMap<String, String>,
) -> ApiResult<Value> {
    let directory = state.instance.state_dir.clone();
    let account = caller.account_id;
    let registry = state
        .db(move |db| {
            // Ownership is read again in the transaction that records the access.
            let tx = db.transaction()?;
            if !crate::access::account_enabled(&tx, account)
                || !crate::auth::store::is_owner(&tx, account)?
            {
                return Err(ApiError::forbidden());
            }
            record_audit(
                &tx,
                Some(account),
                ActorVia::Session,
                "",
                "data.validation-report",
                "success",
            )?;
            tx.commit()?;
            crate::data::live_registry(&directory, db).map_err(|_| ApiError::internal())
        })
        .await?;
    let offset: usize = query
        .get("offset")
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    let refresh = query.get("refresh").is_some_and(|value| value == "1");
    let instance = instance(&state.instance.state_dir);
    let conflict = |message: &str| ApiError::conflict("conflict", message);
    let scan = if offset == 0 {
        current(&state, &caller, &instance, registry, refresh).await?
    } else {
        cached(&instance, &registry).ok_or_else(|| {
            conflict("The data validation report has expired. Reload it from the first page.")
        })?
    };
    if offset > 0
        && query
            .get("scanId")
            .is_some_and(|id| !id.is_empty() && *id != scan.scan_id)
    {
        return Err(conflict(
            "The report has changed. Reload it from the first page.",
        ));
    }
    let start = offset.min(scan.violations.len());
    let end = start.saturating_add(PAGE_SIZE).min(scan.violations.len());
    Ok(json!({
        "count": scan.count,
        "violations": &scan.violations[start..end],
        "nextOffset": (end < scan.violations.len()).then_some(end),
        "scanId": scan.scan_id,
        "scannedAt": scan.scanned_at,
        "truncated": scan.count > scan.violations.len(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scan_is_kept_for_five_minutes() {
        let done = Instant::now();
        assert!(fresh(done, done + TTL - Duration::from_secs(1)));
        assert!(!fresh(done, done + TTL));
    }
}
