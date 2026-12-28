//! Backups in the browser. Only the owner may call these; the work is in
//! [`crate::system::backup`].
use crate::{
    auth::{self, Caller, SessionBinding, crypto, store},
    data::archive,
    http::{
        error::{ApiError, ApiResult},
        state::AppState,
    },
    system::backup::{self, Failure},
};
use axum::{
    Extension, Json, Router,
    body::{Body, Bytes},
    extract::{Path, Query, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::{
    collections::HashMap,
    io::Write,
    path::PathBuf,
    sync::{LazyLock, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};
use tokio::sync::mpsc;

const TICKET_SECS: i64 = 60;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/system/backups", get(list).post(create))
        .route("/api/system/backups/{name}", delete(remove))
        .route("/api/system/backups/{name}/verify", post(verify))
        .route("/api/system/backups/{name}/preview", get(preview))
        .route("/api/system/backups/{name}/download-ticket", post(ticket))
        .route("/api/system/backups/{name}/download", get(download))
}

// ---------------------------------------------------------------- jobs and tickets

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Job {
    id: String,
    op: &'static str,
    name: String,
    state: &'static str,
    phase: &'static str,
    error: Option<&'static str>,
    started_at: i64,
    finished_at: Option<i64>,
}

/// One job or deletion at a time for an instance. Kept in memory only.
#[derive(Default)]
struct Slot {
    job: Option<Job>,
    deleting: bool,
}

impl Slot {
    fn busy(&self) -> bool {
        self.deleting || self.job.as_ref().is_some_and(|job| job.state == "running")
    }
}

/// The slot's reservation for a delete, given back when the worker ends.
struct Deleting(PathBuf);

impl Drop for Deleting {
    fn drop(&mut self) {
        if let Some(slot) = lock(&SLOTS).get_mut(&self.0) {
            slot.deleting = false;
        }
    }
}

struct Ticket {
    state_dir: PathBuf,
    name: String,
    account_id: i64,
    session: SessionBinding,
    expires_at: i64,
}

static SLOTS: LazyLock<Mutex<HashMap<PathBuf, Slot>>> = LazyLock::new(Mutex::default);
/// Keyed by the digest of the ticket, so the ticket itself is never kept.
static TICKETS: LazyLock<Mutex<HashMap<Vec<u8>, Ticket>>> = LazyLock::new(Mutex::default);

/// Taken to start a job or a delete, and for as long as a restore request is open. What
/// the runner accepted is then seen by whoever takes it next.
static GATE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// For the restore route: refused while a backup job or a delete runs.
pub(super) async fn hold_for_restore(
    state: &AppState,
) -> ApiResult<tokio::sync::MutexGuard<'static, ()>> {
    let gate = GATE.lock().await;
    if with_slot(state, |slot| slot.busy()) {
        return Err(busy());
    }
    Ok(gate)
}

/// For work that must not meet a backup, a delete or a restore: the gate, refused
/// while any of them runs.
pub(super) async fn hold_idle(
    state: &AppState,
    account_id: i64,
) -> ApiResult<tokio::sync::MutexGuard<'static, ()>> {
    let gate = no_restore(state, account_id).await?;
    if with_slot(state, |slot| slot.busy()) {
        return Err(busy());
    }
    Ok(gate)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn with_slot<T>(state: &AppState, work: impl FnOnce(&mut Slot) -> T) -> T {
    let mut slots = lock(&SLOTS);
    work(slots.entry(state.instance.state_dir.clone()).or_default())
}

fn busy() -> ApiError {
    ApiError::conflict("busy", "Another backup task is running")
}

fn failure(error: Failure) -> ApiError {
    let (status, message) = match error {
        Failure::NoSpace => (
            StatusCode::INSUFFICIENT_STORAGE,
            "There is not enough free space",
        ),
        Failure::Storage => (StatusCode::SERVICE_UNAVAILABLE, "Storage failed"),
        Failure::Incomplete => (StatusCode::CONFLICT, "The backup is incomplete"),
        Failure::Corrupt => (StatusCode::CONFLICT, "The backup is damaged"),
        Failure::WrongInstance => (
            StatusCode::CONFLICT,
            "The backup belongs to a different instance",
        ),
        Failure::KeyMismatch => (
            StatusCode::CONFLICT,
            "The backup needs a different encryption key",
        ),
        Failure::Busy => (StatusCode::CONFLICT, "Another backup task is running"),
    };
    ApiError::new(status, error.code(), message)
}

/// Drops the download tickets of an account that lost the right to them.
pub(super) fn forget_tickets(state_dir: &std::path::Path, account_id: i64) {
    lock(&TICKETS)
        .retain(|_, ticket| ticket.state_dir != state_dir || ticket.account_id != account_id);
}

// ---------------------------------------------------------------- shared checks

async fn require_owner(state: &AppState, caller: &Caller) -> ApiResult<()> {
    let account_id = caller.account_id;
    let owner = state
        .db(move |db| Ok(store::is_owner(db, account_id)?))
        .await?;
    if owner {
        Ok(())
    } else {
        Err(ApiError::forbidden())
    }
}

async fn audit(
    state: &AppState,
    account_id: i64,
    operation: &'static str,
    outcome: &'static str,
) -> ApiResult<()> {
    state
        .db(move |db| {
            store::audit(db, Some(account_id), operation, outcome, None);
            Ok(())
        })
        .await
}

async fn fresh(
    state: &AppState,
    caller: &Caller,
    via: Option<Extension<store::SessionVia>>,
    operation: &'static str,
) -> ApiResult<()> {
    let checked = auth::request_via(via.as_ref().map(|via| &via.0))
        .and_then(|via| auth::fresh_sign_in(caller, via));
    if checked.is_err() {
        audit(state, caller.account_id, operation, "denied").await?;
    }
    checked
}

/// Refuses a bad name before any path is built, and a set that is not there.
fn known(state: &AppState, name: &str) -> ApiResult<PathBuf> {
    backup::existing_set(&state.instance.state_dir, name).ok_or_else(ApiError::not_found)
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> ApiResult<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| ApiError::internal())
}

fn empty(body: &Map<String, Value>) -> ApiResult<()> {
    if body.is_empty() {
        Ok(())
    } else {
        Err(ApiError::invalid("bad_request", "Unexpected fields"))
    }
}

// ---------------------------------------------------------------- list

/// Whether the runner can restore. A missing, slow or broken runner is an answer here,
/// never an error.
async fn restore_support(account_id: i64) -> Value {
    let reason = match super::updates::runner_status(account_id).await {
        Ok(status) => {
            let restores = status["features"]
                .as_array()
                .is_some_and(|features| features.iter().any(|feature| feature == "restore"));
            (!restores).then_some("runner_old")
        }
        Err(error) if error.code == "updates_not_granted" => Some("not_granted"),
        Err(_) => Some("runner_missing"),
    };
    json!({"available": reason.is_none(), "reason": reason})
}

/// Whether a restore is queued or running. A configured runner that cannot be asked
/// counts as maybe: it could be the one that is restoring.
async fn restore_state(account_id: i64) -> ApiResult<bool> {
    if !super::updates::runner_configured() {
        return Ok(false);
    }
    match super::updates::runner_status(account_id).await {
        Ok(status) => Ok(status["job"]["op"] == "restore"
            && matches!(status["job"]["state"].as_str(), Some("queued" | "running"))),
        // Without the grant this server cannot have started a restore.
        Err(error) if error.code == "updates_not_granted" => Ok(false),
        Err(_) => Err(ApiError::conflict(
            "busy",
            "The server cannot tell whether a restore is running. Try again in a moment.",
        )),
    }
}

async fn list(State(state): State<AppState>, caller: Caller) -> ApiResult<Json<Value>> {
    require_owner(&state, &caller).await?;
    let primary = primary_owner(&state, caller.account_id).await?;
    let restore = if primary == caller.account_id {
        restore_support(primary).await
    } else {
        json!({"available": false, "reason": "primary_only"})
    };
    let state_dir = state.instance.state_dir.clone();
    let mut body = blocking(move || {
        let (total, free) = archive::filesystem(&state_dir).unwrap_or_default();
        backup::list(&state_dir).map(|backups| {
            json!({
                "backups": backups,
                "filesystem": {"total": total, "free": free},
                "estimateBytes": backup::estimate_bytes(&state_dir),
            })
        })
    })
    .await?
    .map_err(failure)?;
    body["restore"] = restore;
    body["job"] = json!(with_slot(&state, |slot| slot.job.clone()));
    audit(&state, caller.account_id, "backup.list", "success").await?;
    Ok(Json(body))
}

// ---------------------------------------------------------------- create and verify

/// The account the runner knows: it answers only for the primary owner.
async fn primary_owner(state: &AppState, fallback: i64) -> ApiResult<i64> {
    state
        .db(move |db| Ok(store::owner_account_id(db)?.unwrap_or(fallback)))
        .await
}

/// The gate, refused while the runner has a restore queued or running.
async fn no_restore(
    state: &AppState,
    account_id: i64,
) -> ApiResult<tokio::sync::MutexGuard<'static, ()>> {
    let primary = primary_owner(state, account_id).await?;
    let gate = GATE.lock().await;
    if restore_state(primary).await? {
        return Err(busy());
    }
    Ok(gate)
}

/// The name of a new set, after the leftovers of earlier jobs are gone so that they do not
/// count against the free space. The gate goes with the work, also when the request is
/// cancelled.
async fn new_set_name(
    state: &AppState,
    account_id: i64,
    gate: tokio::sync::MutexGuard<'static, ()>,
) -> ApiResult<(tokio::sync::MutexGuard<'static, ()>, String)> {
    let state_dir = state.instance.state_dir.clone();
    let (gate, name) = blocking(move || {
        backup::remove_stale(&state_dir);
        let name = backup::check_space(&state_dir).map(|()| backup::new_name(&state_dir));
        (gate, name)
    })
    .await?;
    match name {
        Ok(name) => Ok((gate, name)),
        Err(error) => {
            audit(state, account_id, "backup.create", "failed").await?;
            Err(failure(error))
        }
    }
}

/// Takes the slot and runs the job on a blocking thread. The job's end is audited.
/// Without a name a new set is made.
async fn start(
    state: &AppState,
    account_id: i64,
    op: &'static str,
    name: Option<String>,
) -> ApiResult<Job> {
    let gate = no_restore(state, account_id).await?;
    if with_slot(state, |slot| slot.busy()) {
        return Err(busy());
    }
    let (gate, name) = match name {
        Some(name) => (gate, name),
        None => new_set_name(state, account_id, gate).await?,
    };
    let job = with_slot(state, |slot| {
        if slot.busy() {
            return Err(busy());
        }
        let job = Job {
            id: crate::data::files::new_id(),
            op,
            name,
            state: "running",
            phase: "queued",
            error: None,
            started_at: crypto::now(),
            finished_at: None,
        };
        slot.job = Some(job.clone());
        Ok(job)
    })?;
    drop(gate);
    let (state, name) = (state.clone(), job.name.clone());
    tokio::spawn(async move {
        let worker = state.clone();
        let result = tokio::task::spawn_blocking(move || {
            let state_dir = worker.instance.state_dir.clone();
            let phase = |phase: &'static str| {
                with_slot(&worker, |slot| {
                    if let Some(job) = &mut slot.job {
                        job.phase = phase;
                    }
                });
            };
            if op == "create" {
                backup::create(&state_dir, &name, &|step| worker.hold_writer(step), &phase)
            } else {
                backup::remove_stale(&state_dir);
                phase("verifying");
                backup::verify(&state_dir, &name)
            }
        })
        .await
        .unwrap_or(Err(Failure::Storage));
        let (operation, outcome) = (
            if op == "create" {
                "backup.create"
            } else {
                "backup.verify"
            },
            if result.is_ok() { "success" } else { "failed" },
        );
        // The audit comes first: a finished job is one that has been recorded.
        let _ = audit(&state, account_id, operation, outcome).await;
        with_slot(&state, |slot| {
            if let Some(job) = &mut slot.job {
                job.state = if result.is_ok() {
                    "succeeded"
                } else {
                    "failed"
                };
                job.phase = if result.is_ok() { "done" } else { job.phase };
                job.error = result.err().map(Failure::code);
                job.finished_at = Some(crypto::now());
            }
        });
    });
    Ok(job)
}

fn accepted(job: Job) -> Response {
    (StatusCode::ACCEPTED, Json(json!({"job": job}))).into_response()
}

async fn create(
    State(state): State<AppState>,
    caller: Caller,
    Json(body): Json<Map<String, Value>>,
) -> ApiResult<Response> {
    require_owner(&state, &caller).await?;
    empty(&body)?;
    start(&state, caller.account_id, "create", None)
        .await
        .map(accepted)
}

async fn verify(
    State(state): State<AppState>,
    caller: Caller,
    Path(name): Path<String>,
    Json(body): Json<Map<String, Value>>,
) -> ApiResult<Response> {
    require_owner(&state, &caller).await?;
    empty(&body)?;
    known(&state, &name)?;
    start(&state, caller.account_id, "verify", Some(name))
        .await
        .map(accepted)
}

// ---------------------------------------------------------------- preview and delete

async fn preview(
    State(state): State<AppState>,
    caller: Caller,
    Path(name): Path<String>,
) -> ApiResult<Json<Value>> {
    require_owner(&state, &caller).await?;
    known(&state, &name)?;
    let state_dir = state.instance.state_dir.clone();
    let result = blocking(move || backup::preview(&state_dir, &name)).await?;
    let outcome = if result.is_ok() { "success" } else { "failed" };
    audit(&state, caller.account_id, "backup.preview", outcome).await?;
    result.map(Json).map_err(failure)
}

async fn remove(
    State(state): State<AppState>,
    caller: Caller,
    via: Option<Extension<store::SessionVia>>,
    Path(name): Path<String>,
) -> ApiResult<StatusCode> {
    require_owner(&state, &caller).await?;
    fresh(&state, &caller, via, "backup.delete").await?;
    known(&state, &name)?;
    let gate = no_restore(&state, caller.account_id).await?;
    let reservation = with_slot(&state, |slot| {
        if slot.busy() {
            return Err(busy());
        }
        slot.deleting = true;
        Ok(Deleting(state.instance.state_dir.clone()))
    })?;
    drop(gate);
    // A task of its own: the delete is finished and recorded also when the request is not.
    let task = tokio::spawn(async move {
        let result = blocking(move || {
            let result = backup::delete(&reservation.0, &name);
            drop(reservation);
            result
        })
        .await?;
        let outcome = if result.is_ok() { "success" } else { "failed" };
        audit(&state, caller.account_id, "backup.delete", outcome).await?;
        result.map_err(failure)
    });
    task.await.map_err(|_| ApiError::internal())??;
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------- download

async fn ticket(
    State(state): State<AppState>,
    caller: Caller,
    via: Option<Extension<store::SessionVia>>,
    session: Option<Extension<SessionBinding>>,
    Path(name): Path<String>,
    Json(body): Json<Map<String, Value>>,
) -> ApiResult<Json<Value>> {
    require_owner(&state, &caller).await?;
    fresh(&state, &caller, via, "backup.download_ticket").await?;
    empty(&body)?;
    let Extension(session) = session.ok_or_else(ApiError::unauthenticated)?;
    let set = known(&state, &name)?;
    blocking(move || backup::entries(&set).map(|_| ()))
        .await?
        .map_err(failure)?;
    let token = crypto::random_token().map_err(|_| ApiError::internal())?;
    let now = crypto::now();
    let expires_at = now + TICKET_SECS;
    {
        let mut tickets = lock(&TICKETS);
        tickets.retain(|_, ticket| ticket.expires_at > now);
        tickets.insert(
            crypto::digest_token(&token),
            Ticket {
                state_dir: state.instance.state_dir.clone(),
                name: name.clone(),
                account_id: caller.account_id,
                session,
                expires_at,
            },
        );
    }
    audit(
        &state,
        caller.account_id,
        "backup.download_ticket",
        "success",
    )
    .await?;
    Ok(Json(json!({
        "url": format!("/api/system/backups/{name}/download?ticket={token}"),
        "expiresAt": expires_at,
    })))
}

/// Spends a ticket. A request that does not match it leaves it for its owner.
fn redeem(
    state: &AppState,
    token: &str,
    name: &str,
    account_id: i64,
    session: &SessionBinding,
) -> bool {
    let key = crypto::digest_token(token);
    let mut tickets = lock(&TICKETS);
    let valid = tickets.get(&key).is_some_and(|ticket| {
        ticket.state_dir == state.instance.state_dir
            && ticket.name == name
            && ticket.account_id == account_id
            && &ticket.session == session
            && ticket.expires_at > crypto::now()
    });
    if valid {
        tickets.remove(&key);
    }
    valid
}

/// Hands the archive to the response in pieces, so a large set is never held in memory.
struct Pieces(mpsc::Sender<std::io::Result<Bytes>>);

impl Write for Pieces {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.0
            .blocking_send(Ok(Bytes::copy_from_slice(data)))
            .map_err(|_| std::io::ErrorKind::BrokenPipe)?;
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

const RECHECK_EVERY: Duration = Duration::from_secs(1);

async fn still_reading(state: &AppState, account_id: i64, session: &SessionBinding) -> bool {
    let session = session.clone();
    state
        .db(move |db| Ok(session.active(db, account_id) && store::is_owner(db, account_id)?))
        .await
        .unwrap_or(false)
}

async fn download(
    State(state): State<AppState>,
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
    Path(name): Path<String>,
    Query(query): Query<HashMap<String, String>>,
) -> ApiResult<Response> {
    require_owner(&state, &caller).await?;
    let set = known(&state, &name)?;
    let session = session.map(|Extension(session)| session);
    let redeemed = session.as_ref().is_some_and(|session| {
        query
            .get("ticket")
            .is_some_and(|token| redeem(&state, token, &name, caller.account_id, session))
    });
    if !redeemed {
        audit(&state, caller.account_id, "backup.download", "denied").await?;
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "ticket_invalid",
            "This download link has expired. Start the download again.",
        ));
    }
    let checked = set.clone();
    blocking(move || backup::entries(&checked).map(|_| ()))
        .await?
        .map_err(failure)?;
    audit(&state, caller.account_id, "backup.download", "success").await?;
    let (sender, receiver) = mpsc::channel::<std::io::Result<Bytes>>(4);
    let file_name = name.clone();
    // A thread of its own: a slow reader must not use up the blocking pool.
    std::thread::spawn(move || {
        let failed = sender.clone();
        let mut out = std::io::BufWriter::with_capacity(64 * 1024, Pieces(sender));
        if let Err(error) = backup::write_tar(&set, &file_name, &mut out) {
            // Ends the response with an error, so a cut archive is not taken as whole.
            let _ = failed.blocking_send(Err(error));
        }
    });
    let reader = session.map(|session| (state.clone(), caller.account_id, session));
    let stream =
        futures_util::stream::unfold(Some((receiver, reader, None::<Instant>)), |open| async {
            let (mut receiver, reader, mut checked) = open?;
            let piece = receiver.recv().await?;
            // A long download ends soon after the sign-out or the loss of the right.
            if let Some((state, account_id, session)) = &reader
                && checked.is_none_or(|at| at.elapsed() >= RECHECK_EVERY)
            {
                if !still_reading(state, *account_id, session).await {
                    let error = std::io::Error::other("the download is no longer allowed");
                    return Some((Err(error), None));
                }
                checked = Some(Instant::now());
            }
            Some((piece, Some((receiver, reader, checked))))
        });
    Ok((
        [
            (header::CONTENT_TYPE, "application/x-tar".to_owned()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{name}.tar\""),
            ),
        ],
        Body::from_stream(stream),
    )
        .into_response())
}
