//! Owner-only instance information and a read-only database diagnostic.
//! The diagnostic runs on its own connection, one at a time, off the async threads.
use crate::auth::Caller;
use crate::data::stats;
use crate::http::error::{ApiError, ApiResult};
use crate::http::state::AppState;
use axum::{
    Json, Router,
    extract::State,
    http::header,
    response::{IntoResponse, Response},
    routing::get,
};
use rusqlite::{Connection, ErrorCode, OpenFlags};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    path::Path,
    sync::{Arc, Mutex, OnceLock, PoisonError},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::Semaphore;

/// A diagnostic that runs longer than this is stopped and answered with 409 `busy`.
const CHECK_DEADLINE: Duration = Duration::from_secs(60);
/// The longest one statement, and with it one read lock, may run. Saves must never fail
/// because of the diagnostic, so a table that takes longer is left out and reported.
const STATEMENT_DEADLINE: Duration = Duration::from_millis(1500);
/// Integrity messages kept in the report.
const MAX_FINDINGS: usize = 100;
/// How long the diagnostic connection waits for a lock before it gives up.
const BUSY_WAIT: Duration = Duration::from_secs(5);
/// SQLite calls the progress handler every this many virtual machine steps.
const PROGRESS_STEPS: std::os::raw::c_int = 1_000;
/// Largest tables listed by the diagnostic.
const TOP_TABLES: usize = 20;
/// Bytes per row used when the SQLite build has no `dbstat` table.
const ESTIMATED_ROW_BYTES: i64 = 256;

/// When the process started, taken when the routes are first built at startup.
static STARTED: OnceLock<(u64, Instant)> = OnceLock::new();

pub fn router() -> Router<AppState> {
    STARTED.get_or_init(|| (unix_now(), Instant::now()));
    Router::new()
        .route("/api/system/info", get(info))
        .route("/api/system/database/diagnostics", get(diagnostics))
}

/// One diagnostic at a time. A second caller is answered with 409 `busy` at once.
fn diagnostics_slot() -> Arc<Semaphore> {
    static SLOT: OnceLock<Arc<Semaphore>> = OnceLock::new();
    SLOT.get_or_init(|| Arc::new(Semaphore::new(1))).clone()
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn no_store(value: Value) -> Response {
    ([(header::CACHE_CONTROL, "no-store")], Json(value)).into_response()
}

async fn info(_caller: Caller) -> ApiResult<Response> {
    let (started_at, started) = STARTED
        .get()
        .copied()
        .unwrap_or((unix_now(), Instant::now()));
    let memory =
        read_meminfo().map(|(total, available)| json!({"total": total, "available": available}));
    Ok(no_store(json!({
        "version": env!("CARGO_PKG_VERSION"),
        "backupSchemaVersion": crate::schema::VERSION,
        "startedAt": started_at,
        "uptimeSeconds": started.elapsed().as_secs(),
        "deployment": deployment(),
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "cpus": std::thread::available_parallelism().map(|n| n.get()).ok(),
        "memory": memory,
        "sqliteVersion": rusqlite::version(),
        "timezone": timezone(),
    })))
}

/// "compose" when the Compose file sets FORMALYS_VOLUME, "home" when the update
/// socket is set, otherwise "other". The same variables the update routes read.
fn deployment() -> &'static str {
    if std::env::var_os("FORMALYS_VOLUME").is_some() {
        "compose"
    } else if std::env::var_os("FORMALYS_UPDATE_SOCKET").is_some() {
        "home"
    } else {
        "other"
    }
}

fn timezone() -> Option<String> {
    if let Some(zone) = std::env::var("TZ").ok().filter(|z| !z.trim().is_empty()) {
        return zone_name(&zone);
    }
    zone_name(&std::fs::read_to_string("/etc/timezone").ok()?)
}

/// A zone name such as `Asia/Bangkok`. An absolute value is a file path and is not shown.
fn zone_name(value: &str) -> Option<String> {
    let zone = value.trim().trim_start_matches(':');
    (!zone.is_empty() && !zone.starts_with('/')).then(|| zone.to_owned())
}

/// Total and available memory in bytes from /proc/meminfo, or None when it cannot be read.
fn read_meminfo() -> Option<(u64, u64)> {
    parse_meminfo(&std::fs::read_to_string("/proc/meminfo").ok()?)
}

fn parse_meminfo(text: &str) -> Option<(u64, u64)> {
    let field = |key: &str| -> Option<u64> {
        let line = text.lines().find(|line| line.starts_with(key))?;
        let kib: u64 = line[key.len()..].split_whitespace().next()?.parse().ok()?;
        kib.checked_mul(1024)
    };
    Some((field("MemTotal:")?, field("MemAvailable:")?))
}

async fn diagnostics(State(state): State<AppState>, _caller: Caller) -> ApiResult<Response> {
    let permit = diagnostics_slot().try_acquire_owned().map_err(|_| {
        ApiError::conflict(
            "busy",
            "Another database check is running. Try again when it finishes.",
        )
    })?;
    let path = state.instance.state_dir.join("web.db");
    let checked_at = unix_now();
    let started = Instant::now();
    let outcome = tokio::task::spawn_blocking(move || {
        // The permit is held until the blocking work ends, even if the caller has gone.
        let _permit = permit;
        run_check(&path, CHECK_DEADLINE, STATEMENT_DEADLINE, BUSY_WAIT)
    })
    .await
    .map_err(|_| ApiError::internal())?;
    match outcome {
        Ok(mut report) => {
            report["checkedAt"] = json!(checked_at);
            report["durationMs"] = json!(started.elapsed().as_millis() as u64);
            Ok(no_store(report))
        }
        Err(CheckError::Busy) => Err(ApiError::conflict(
            "busy",
            "The database is busy or the check took too long. Try again when the database is less busy.",
        )),
        Err(CheckError::Internal) => Err(ApiError::internal()),
    }
}

#[derive(Debug)]
enum CheckError {
    Busy,
    Internal,
}

/// One read-only connection whose statements are each limited in time. A statement runs in
/// its own read transaction, so the lock is released between two of them.
struct Checker {
    db: Connection,
    started: Instant,
    total: Duration,
    statement: Arc<Mutex<Instant>>,
}

impl Checker {
    fn open(
        path: &Path,
        total: Duration,
        statement: Duration,
        busy_wait: Duration,
    ) -> Result<Self, CheckError> {
        let db = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY
                | OpenFlags::SQLITE_OPEN_NO_MUTEX
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )
        .map_err(|_| CheckError::Internal)?;
        db.busy_timeout(busy_wait)
            .map_err(|_| CheckError::Internal)?;
        let started = Instant::now();
        let clock = Arc::new(Mutex::new(started));
        let mark = clock.clone();
        db.progress_handler(
            PROGRESS_STEPS,
            Some(move || {
                let since = *mark.lock().unwrap_or_else(PoisonError::into_inner);
                since.elapsed() > statement || started.elapsed() > total
            }),
        );
        Ok(Self {
            db,
            started,
            total,
            statement: clock,
        })
    }

    /// `None` when the statement was stopped for taking too long.
    fn step<T>(
        &self,
        work: impl FnOnce(&Connection) -> rusqlite::Result<T>,
    ) -> Result<Option<T>, CheckError> {
        if self.started.elapsed() > self.total {
            return Err(CheckError::Busy);
        }
        *self
            .statement
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Instant::now();
        match work(&self.db) {
            Ok(value) => Ok(Some(value)),
            Err(error) => match error.sqlite_error_code() {
                Some(ErrorCode::OperationInterrupted) if self.started.elapsed() <= self.total => {
                    Ok(None)
                }
                Some(
                    ErrorCode::OperationInterrupted
                    | ErrorCode::DatabaseBusy
                    | ErrorCode::DatabaseLocked,
                ) => Err(CheckError::Busy),
                _ => Err(CheckError::Internal),
            },
        }
    }

    /// A statement that is over in an instant, so being stopped is not expected.
    fn value<T: rusqlite::types::FromSql>(&self, sql: &str) -> Result<T, CheckError> {
        self.step(|db| db.query_row(sql, [], |row| row.get(0)))?
            .ok_or(CheckError::Busy)
    }
}

/// Runs the diagnostic on a fresh read-only connection, table by table. Errors never carry
/// the path.
fn run_check(
    path: &Path,
    total: Duration,
    statement: Duration,
    busy_wait: Duration,
) -> Result<Value, CheckError> {
    let check = Checker::open(path, total, statement, busy_wait)?;
    check
        .step(|db| db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON;"))?
        .ok_or(CheckError::Busy)?;
    let names = check.step(stats::table_names)?.ok_or(CheckError::Busy)?;

    let mut findings: Vec<String> = Vec::new();
    let mut violations: i64 = 0;
    let mut not_checked = BTreeSet::new();
    let mut tables = Vec::new();
    for name in &names {
        match check.step(|db| stats::quick_check(db, name))? {
            Some(rows) => findings.extend(rows),
            None => {
                not_checked.insert(name.clone());
            }
        }
        match check.step(|db| stats::foreign_key_violations(db, name))? {
            Some(count) => violations += count,
            None => {
                not_checked.insert(name.clone());
            }
        }
        if name.starts_with("sqlite_") {
            continue;
        }
        let rows = check.step(|db| stats::row_count(db, name))?;
        if rows.is_none() {
            not_checked.insert(name.clone());
        }
        // An estimate stands in when the sizes cannot be read or take too long.
        let bytes = check
            .step(|db| stats::table_bytes(db, name))?
            .flatten()
            .unwrap_or_else(|| rows.unwrap_or(0) * ESTIMATED_ROW_BYTES);
        tables.push((name.clone(), rows, bytes));
    }
    findings.truncate(MAX_FINDINGS);
    if findings.is_empty() {
        findings.push("ok".to_owned());
    }
    tables.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
    tables.truncate(TOP_TABLES);

    let journal_mode: String = check.value("PRAGMA journal_mode")?;
    let page_count: i64 = check.value("PRAGMA page_count")?;
    let page_size: i64 = check.value("PRAGMA page_size")?;
    let freelist_count: i64 = check.value("PRAGMA freelist_count")?;
    Ok(json!({
        "data": {
            "quickCheck": findings,
            "foreignKeyViolations": violations,
            "journalMode": journal_mode,
            "busyTimeoutMs": busy_wait.as_millis() as u64,
            "pageCount": page_count,
            "pageSize": page_size,
            "freelistCount": freelist_count,
            "bytes": page_count * page_size,
            "reclaimableBytes": freelist_count * page_size,
            "walBytes": wal_size(path),
        },
        "tables": tables
            .into_iter()
            .map(|(name, rows, bytes)| json!({"name": name, "rows": rows, "bytes": bytes}))
            .collect::<Vec<_>>(),
        "notChecked": not_checked,
    }))
}

/// Size of the write-ahead log beside the database, or 0 when there is none.
fn wal_size(path: &Path) -> u64 {
    let mut wal = path.as_os_str().to_owned();
    wal.push("-wal");
    std::fs::metadata(wal).map(|m| m.len()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meminfo_is_read_in_bytes() {
        let text = "MemTotal:       16000 kB\nMemFree:  1 kB\nMemAvailable:    8000 kB\n";
        assert_eq!(parse_meminfo(text), Some((16_000 * 1024, 8_000 * 1024)));
        assert_eq!(parse_meminfo("MemTotal: 5 kB\n"), None);
        assert_eq!(parse_meminfo("garbage"), None);
    }

    #[test]
    fn an_absolute_time_zone_is_not_shown() {
        assert_eq!(zone_name("Asia/Bangkok\n"), Some("Asia/Bangkok".into()));
        assert_eq!(zone_name(":UTC"), Some("UTC".into()));
        assert_eq!(zone_name("/etc/localtime"), None);
        assert_eq!(zone_name(":/usr/share/zoneinfo/UTC"), None);
        assert_eq!(zone_name(" "), None);
    }

    /// A database with one large table, in a directory removed also on failure.
    struct Sample(std::path::PathBuf);

    impl Sample {
        fn new() -> Self {
            let dir = std::env::temp_dir()
                .join(format!("formalys-diag-{:032x}", getrandom::u64().unwrap()));
            std::fs::create_dir(&dir).unwrap();
            let sample = Self(dir);
            stats::sample_database(&sample.path());
            sample
        }

        fn path(&self) -> std::path::PathBuf {
            self.0.join("web.db")
        }
    }

    impl Drop for Sample {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const LONG: Duration = Duration::from_secs(60);

    #[test]
    fn a_check_past_its_deadline_is_busy() {
        let sample = Sample::new();
        let outcome = run_check(&sample.path(), Duration::ZERO, LONG, BUSY_WAIT);
        assert!(matches!(outcome, Err(CheckError::Busy)), "{outcome:?}");
    }

    #[test]
    fn a_slow_table_is_stopped_and_reported_as_not_checked() {
        let sample = Sample::new();
        let report = run_check(&sample.path(), LONG, Duration::ZERO, BUSY_WAIT).unwrap();
        let skipped = report["notChecked"].as_array().unwrap();
        assert!(skipped.contains(&json!("bulk")), "{report}");
        // A stopped statement is not counted as a violation or a finding.
        assert_eq!(report["data"]["foreignKeyViolations"], 0);
        assert_eq!(report["data"]["quickCheck"], json!(["ok"]));
        let report = run_check(&sample.path(), LONG, LONG, BUSY_WAIT).unwrap();
        assert_eq!(report["notChecked"], json!([]));
    }

    #[test]
    fn a_locked_database_is_busy() {
        let sample = Sample::new();
        let holder = Connection::open(sample.path()).unwrap();
        stats::lock_out_readers(&holder);
        let outcome = run_check(&sample.path(), LONG, LONG, Duration::from_millis(50));
        assert!(matches!(outcome, Err(CheckError::Busy)), "{outcome:?}");
    }
}
