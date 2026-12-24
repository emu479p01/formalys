//! Owner-only instance information and a read-only database diagnostic.
//! The diagnostic runs on its own connection, one at a time, off the async threads.
use crate::auth::Caller;
use crate::http::error::{ApiError, ApiResult};
use crate::http::state::AppState;
use axum::{
    Json, Router,
    extract::State,
    http::header,
    response::{IntoResponse, Response},
    routing::get,
};
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::Semaphore;

/// A diagnostic that runs longer than this is stopped and answered with 409 `busy`.
const CHECK_DEADLINE: Duration = Duration::from_secs(60);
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
        return Some(zone.trim_start_matches(':').to_owned());
    }
    std::fs::read_to_string("/etc/timezone")
        .ok()
        .map(|zone| zone.trim().to_owned())
        .filter(|zone| !zone.is_empty())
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
        run_check(&path, CHECK_DEADLINE)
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
            "The database check ran longer than 60 seconds and was stopped. Try again when the database is less busy.",
        )),
        Err(CheckError::Internal) => Err(ApiError::internal()),
    }
}

#[derive(Debug)]
enum CheckError {
    Busy,
    Internal,
}

/// Runs every diagnostic query on a fresh read-only connection. The progress handler
/// stops the work once `deadline` has passed. Errors never carry the path.
fn run_check(path: &Path, deadline: Duration) -> Result<Value, CheckError> {
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(|_| CheckError::Internal)?;
    db.busy_timeout(BUSY_WAIT)
        .map_err(|_| CheckError::Internal)?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON;")
        .map_err(|_| CheckError::Internal)?;
    let started = Instant::now();
    let expired = Arc::new(AtomicBool::new(false));
    let flag = expired.clone();
    db.progress_handler(
        PROGRESS_STEPS,
        Some(move || {
            let late = started.elapsed() > deadline;
            if late {
                flag.store(true, Ordering::SeqCst);
            }
            late
        }),
    );
    match collect(&db, path) {
        Ok(report) => Ok(report),
        Err(_) if expired.load(Ordering::SeqCst) => Err(CheckError::Busy),
        Err(_) => Err(CheckError::Internal),
    }
}

fn collect(db: &Connection, path: &Path) -> rusqlite::Result<Value> {
    let quick_check = {
        let mut stmt = db.prepare("PRAGMA quick_check")?;
        stmt.query_map([], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?
    };
    let foreign_key_violations: i64 = {
        let mut stmt = db.prepare("PRAGMA foreign_key_check")?;
        stmt.query_map([], |_| Ok(()))?.count() as i64
    };
    let journal_mode: String = db.query_row("PRAGMA journal_mode", [], |row| row.get(0))?;
    let page_count: i64 = db.query_row("PRAGMA page_count", [], |row| row.get(0))?;
    let page_size: i64 = db.query_row("PRAGMA page_size", [], |row| row.get(0))?;
    let freelist_count: i64 = db.query_row("PRAGMA freelist_count", [], |row| row.get(0))?;
    let wal_bytes = wal_size(path);
    let tables = top_tables(db)?;
    Ok(json!({
        "data": {
            "quickCheck": quick_check,
            "foreignKeyViolations": foreign_key_violations,
            "journalMode": journal_mode,
            "busyTimeoutMs": BUSY_WAIT.as_millis() as u64,
            "pageCount": page_count,
            "pageSize": page_size,
            "freelistCount": freelist_count,
            "bytes": page_count * page_size,
            "reclaimableBytes": freelist_count * page_size,
            "walBytes": wal_bytes,
        },
        "tables": tables,
    }))
}

/// Size of the write-ahead log beside the database, or 0 when there is none.
fn wal_size(path: &Path) -> u64 {
    let mut wal = path.as_os_str().to_owned();
    wal.push("-wal");
    std::fs::metadata(wal).map(|m| m.len()).unwrap_or(0)
}

/// Quotes an identifier for SQL. Table names come from the schema, so the quote
/// is doubled inside the name and the result cannot end the identifier early.
fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// The largest user tables. Bytes come from `dbstat` (table and its indexes) when the
/// SQLite build has it, otherwise from a row-count estimate.
fn top_tables(db: &Connection) -> rusqlite::Result<Vec<Value>> {
    let names: Vec<String> = {
        let mut stmt = db.prepare(
            "SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
        )?;
        stmt.query_map([], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<_>>()?
    };
    let exact: Option<std::collections::HashMap<String, i64>> = db
        .prepare(
            "SELECT s.tbl_name, SUM(d.pgsize) FROM dbstat d \
             JOIN sqlite_schema s ON s.name = d.name GROUP BY s.tbl_name",
        )
        .and_then(|mut stmt| {
            stmt.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })?
            .collect::<rusqlite::Result<_>>()
        })
        .ok();
    let mut tables = Vec::with_capacity(names.len());
    for name in names {
        let rows: i64 = db.query_row(
            &format!("SELECT count(*) FROM {}", quote_ident(&name)),
            [],
            |row| row.get(0),
        )?;
        let bytes = match &exact {
            Some(sizes) => sizes.get(&name).copied().unwrap_or(0),
            None => rows * ESTIMATED_ROW_BYTES,
        };
        tables.push((name, rows, bytes));
    }
    tables.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
    tables.truncate(TOP_TABLES);
    Ok(tables
        .into_iter()
        .map(|(name, rows, bytes)| json!({"name": name, "rows": rows, "bytes": bytes}))
        .collect())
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
    fn identifiers_are_quoted() {
        assert_eq!(quote_ident("FW_Account"), "\"FW_Account\"");
        assert_eq!(quote_ident("a\"b"), "\"a\"\"b\"");
    }

    #[test]
    fn a_check_past_its_deadline_is_busy() {
        let dir =
            std::env::temp_dir().join(format!("formalys-diag-{:032x}", getrandom::u64().unwrap()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("web.db");
        {
            let db = Connection::open(&path).unwrap();
            db.execute_batch(
                "CREATE TABLE t(id INTEGER PRIMARY KEY, v TEXT);
                 WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM c WHERE x < 20000)
                 INSERT INTO t(v) SELECT hex(randomblob(40)) FROM c;",
            )
            .unwrap();
        }
        let outcome = run_check(&path, Duration::ZERO);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(matches!(outcome, Err(CheckError::Busy)), "{outcome:?}");
    }
}
