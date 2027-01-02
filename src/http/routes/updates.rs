//! Browser updates against the signed runner. Only the current owner may call them.
use crate::{
    auth::{self, Caller, client_address::ClientAddress, store},
    http::{
        error::{ApiError, ApiResult},
        state::AppState,
    },
    system::backup,
};
use axum::{
    Extension, Json, Router,
    body::{Body, HttpBody, to_bytes},
    extract::{DefaultBodyLimit, FromRequest, Path, Request, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::{Deserialize, Deserializer, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    future::poll_fn,
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::PathBuf,
    pin::Pin,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::UnixStream,
    sync::Semaphore,
    time::{Instant, timeout, timeout_at},
};

const CONTROL_TIMEOUT: Duration = Duration::from_secs(2);
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(120);
const IDLE_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_REQUEST: usize = 4 * 1024;
const MAX_REPLY: usize = 16 * 1024;
const MAX_UPLOAD: usize = 80 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Operation {
    Status,
    Check,
    Fetch,
    Upload,
    Apply,
    Rollback,
    Restore,
    Delete,
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/updates", get(status).fallback(method_not_allowed_get))
        .route(
            "/api/updates/check",
            post(check).fallback(method_not_allowed_post),
        )
        .route(
            "/api/updates/fetch",
            post(fetch).fallback(method_not_allowed_post),
        )
        .route(
            "/api/updates/upload",
            post(upload)
                .layer(DefaultBodyLimit::max(MAX_UPLOAD))
                .fallback(method_not_allowed_post),
        )
        .route(
            "/api/updates/apply",
            post(apply).fallback(method_not_allowed_post),
        )
        .route(
            "/api/updates/rollback",
            post(rollback).fallback(method_not_allowed_post),
        )
        .route(
            "/api/updates/delete",
            post(delete).fallback(method_not_allowed_post),
        )
        .route(
            "/api/system/backups/{name}/restore",
            post(restore).fallback(method_not_allowed_post),
        )
}

async fn method_not_allowed_get() -> Response {
    (
        StatusCode::METHOD_NOT_ALLOWED,
        [(header::ALLOW, "GET")],
        Json(json!({"error": "Use GET", "code": "bad_request"})),
    )
        .into_response()
}

async fn method_not_allowed_post() -> Response {
    (
        StatusCode::METHOD_NOT_ALLOWED,
        [(header::ALLOW, "POST")],
        Json(json!({"error": "Use POST", "code": "bad_request"})),
    )
        .into_response()
}

/// Updates and restore stay with the primary owner: the host grants them to that account,
/// and a restore can bring back an earlier list of Master Admins.
async fn require_primary_owner(state: &AppState, caller: &Caller) -> ApiResult<()> {
    let account_id = caller.account_id;
    let primary = state
        .db(move |db| Ok(store::is_primary_owner(db, account_id)?))
        .await?;
    if primary {
        Ok(())
    } else {
        Err(ApiError::forbidden())
    }
}

async fn status(
    State(state): State<AppState>,
    caller: Caller,
    req: Request,
) -> ApiResult<Response> {
    require_primary_owner(&state, &caller).await?;
    let receipt = req
        .uri()
        .query()
        .map(|q| {
            q.strip_prefix("id=")
                .filter(|id| valid_id(id))
                .ok_or_else(|| ApiError::invalid("bad_request", "Unknown receipt"))
        })
        .transpose()?
        .map(str::to_owned);
    to_bytes(req.into_body(), 0)
        .await
        .map_err(|_| ApiError::invalid("bad_request", "Unexpected body"))?;
    let call = Call::new(
        Operation::Status,
        status_id()?,
        caller.account_id,
        json!({"id": receipt}),
    );
    let mut value: Value = client()?.control(&call).await?;
    explain_network_failure(&mut value, has_ca_certificates());
    // The Compose file sets this variable. The page uses it to choose the command it shows.
    value["compose"] = json!(std::env::var_os("FORMALYS_VOLUME").is_some());
    Ok(Json(value).into_response())
}

/// Where curl looks for CA certificates on the common Linux distributions.
const CA_FILES: [&str; 5] = [
    "/etc/ssl/certs/ca-certificates.crt",
    "/etc/pki/tls/certs/ca-bundle.crt",
    "/etc/pki/ca-trust/extracted/pem/tls-ca-bundle.pem",
    "/etc/ssl/ca-bundle.pem",
    "/etc/ssl/cert.pem",
];

fn has_ca_certificates() -> bool {
    let filled = |path: &std::path::Path| std::fs::metadata(path).is_ok_and(|m| m.len() > 0);
    // curl reads these variables too, and uses them instead of the usual places.
    if let Some(path) = ["CURL_CA_BUNDLE", "SSL_CERT_FILE"]
        .iter()
        .find_map(std::env::var_os)
    {
        return filled(path.as_ref());
    }
    std::env::var_os("SSL_CERT_DIR").is_some() || CA_FILES.iter().any(|path| filled(path.as_ref()))
}

/// The runner belongs to the image or kit, which a browser update does not replace. A runner
/// before 1.2.1 reports every failed download as `network`, so name the missing certificates here.
fn explain_network_failure(status: &mut Value, has_certificates: bool) {
    if !has_certificates
        && let Some(error) = status.pointer_mut("/job/error")
        && error == "network"
    {
        *error = json!("certificates");
    }
}

async fn check(State(state): State<AppState>, caller: Caller, req: Request) -> ApiResult<Response> {
    mutate(state, caller, Operation::Check, req).await
}
async fn fetch(State(state): State<AppState>, caller: Caller, req: Request) -> ApiResult<Response> {
    mutate(state, caller, Operation::Fetch, req).await
}
async fn apply(State(state): State<AppState>, caller: Caller, req: Request) -> ApiResult<Response> {
    mutate(state, caller, Operation::Apply, req).await
}
async fn rollback(
    State(state): State<AppState>,
    caller: Caller,
    req: Request,
) -> ApiResult<Response> {
    mutate(state, caller, Operation::Rollback, req).await
}

/// Asks the runner to delete a staged release. It refuses the ones still needed.
async fn delete(
    State(state): State<AppState>,
    caller: Caller,
    req: Request,
) -> ApiResult<Response> {
    mutate(state, caller, Operation::Delete, req).await
}

/// Asks the runner to restore a backup set of this instance. It stops the server,
/// so it needs a fresh password sign-in and the instance name typed by the owner.
async fn restore(
    State(state): State<AppState>,
    Path(name): Path<String>,
    ClientAddress(source): ClientAddress,
    caller: Caller,
    via: Option<Extension<store::SessionVia>>,
    req: Request,
) -> ApiResult<Response> {
    require_primary_owner(&state, &caller).await?;
    let via = auth::request_via(via.as_ref().map(|v| &v.0))?;
    let account_id = caller.account_id;
    let result = start_restore(&state, &caller, via, &name, req).await;
    let outcome = match &result {
        Ok(_) => "success",
        Err(error) if error.status == StatusCode::FORBIDDEN => "denied",
        Err(_) => "failed",
    };
    state
        .db(move |db| {
            store::audit_via(
                db,
                Some(account_id),
                Some(via.as_str()),
                "backup.restore",
                outcome,
                Some(&source),
            );
            Ok(())
        })
        .await?;
    Ok((StatusCode::ACCEPTED, Json(result?)).into_response())
}

async fn start_restore(
    state: &AppState,
    caller: &Caller,
    via: store::SessionVia,
    name: &str,
    req: Request,
) -> ApiResult<Value> {
    auth::fresh_sign_in(caller, via)?;
    // Checked before the name goes anywhere: it becomes a directory name in the runner.
    if !backup::valid_name(name) {
        return Err(ApiError::not_found());
    }
    if req.uri().query().is_some() {
        return Err(ApiError::invalid("bad_request", "Unexpected query"));
    }
    let id = single_header(req.headers(), "x-formalys-update-id")
        .filter(|id| valid_id(id))
        .ok_or_else(|| ApiError::invalid("bad_request", "The request id is missing"))?
        .to_owned();
    let body = parse::<Restore>(&json_body(req).await?)?;
    if body.confirm != state.instance.name {
        return Err(ApiError::invalid(
            "confirm_mismatch",
            "Type the instance name to restore",
        ));
    }
    let (state_dir, set) = (state.instance.state_dir.clone(), name.to_owned());
    let pending =
        tokio::task::spawn_blocking(move || backup::owner_setup_pending(&state_dir, &set))
            .await
            .map_err(|_| ApiError::internal())?;
    if pending {
        return Err(ApiError::conflict(
            "owner_setup_pending",
            "This backup was taken before the owner setup was finished. Restore it on the server",
        ));
    }
    // Held until the runner has answered, so that no backup job starts in between.
    let _gate = super::backups::hold_for_restore(state).await?;
    // A runner from before restore support would only answer that the request is bad.
    let status = runner_status(caller.account_id)
        .await
        .map_err(|error| match error.code {
            "updates_not_granted" => ApiError::conflict(
                "not_granted",
                "Restoring from the browser is not allowed on this server yet",
            ),
            _ => ApiError::conflict(
                "runner_missing",
                "This server cannot restore from the browser",
            ),
        })?;
    if !has_feature(&status, "restore") {
        return Err(ApiError::conflict(
            "runner_old",
            "Restoring from the browser needs a newer server image or kit",
        ));
    }
    let call = Call::new(
        Operation::Restore,
        id,
        caller.account_id,
        json!({"name": name, "confirm": true}),
    );
    client()?.control(&call).await
}

/// The runner belongs to the image or kit, so it can be older than this server.
fn has_feature(status: &Value, name: &str) -> bool {
    status["features"]
        .as_array()
        .is_some_and(|features| features.iter().any(|feature| feature == name))
}

async fn mutate(
    state: AppState,
    caller: Caller,
    op: Operation,
    req: Request,
) -> ApiResult<Response> {
    require_primary_owner(&state, &caller).await?;
    if req.uri().query().is_some() {
        return Err(ApiError::invalid("bad_request", "Unexpected query"));
    }
    let id = single_header(req.headers(), "x-formalys-update-id")
        .filter(|id| valid_id(id))
        .ok_or_else(|| ApiError::invalid("bad_request", "The request id is missing"))?
        .to_owned();
    let args = json_args(op, req).await?;
    // An older runner would only answer that the request is bad.
    if op == Operation::Delete
        && !has_feature(&runner_status(caller.account_id).await?, "delete_staged")
    {
        return Err(ApiError::conflict(
            "runner_old",
            "Deleting a release needs a newer server image or kit",
        ));
    }
    let call = Call::new(op, id, caller.account_id, args);
    let receipt: Value = client()?.control(&call).await?;
    Ok((StatusCode::ACCEPTED, Json(receipt)).into_response())
}

async fn upload(
    State(state): State<AppState>,
    caller: Caller,
    req: Request,
) -> ApiResult<Response> {
    require_primary_owner(&state, &caller).await?;
    if req.uri().query().is_some() {
        return Err(ApiError::invalid("bad_request", "Unexpected query"));
    }
    let id = single_header(req.headers(), "x-formalys-update-id")
        .filter(|id| valid_id(id))
        .ok_or_else(|| ApiError::invalid("bad_request", "The request id is missing"))?
        .to_owned();
    let size = upload_size(req.headers())?;
    let client = client()?;
    let _permit = client
        .upload_slot
        .try_acquire()
        .map_err(|_| ApiError::conflict("busy", "An upload is already running"))?;
    let call = Call::new(
        Operation::Upload,
        id,
        caller.account_id,
        json!({"size": size}),
    );
    let started = Instant::now();
    let receipt = timeout_at(
        started + UPLOAD_TIMEOUT,
        client.upload(&call, req.into_body(), size),
    )
    .await
    .map_err(|_| {
        ApiError::new(
            StatusCode::REQUEST_TIMEOUT,
            "timeout",
            "The upload timed out",
        )
    })??;
    Ok((StatusCode::ACCEPTED, Json(receipt)).into_response())
}

/// Whether this server was given a runner socket at all.
pub(crate) fn runner_configured() -> bool {
    std::env::var_os("FORMALYS_UPDATE_SOCKET").is_some()
}

/// The runner's status, for other pages that need to know what it can do.
pub(crate) async fn runner_status(account_id: i64) -> ApiResult<Value> {
    let call = Call::new(
        Operation::Status,
        status_id()?,
        account_id,
        json!({"id": null}),
    );
    client()?.control(&call).await
}

fn client() -> ApiResult<Client> {
    Client::from_env().map_err(|_| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "unavailable",
            "Updates are not available",
        )
    })
}

fn single_header<'a>(headers: &'a HeaderMap, name: &'static str) -> Option<&'a str> {
    crate::http::guard::single(headers, header::HeaderName::from_static(name))
}

fn valid_id(id: &str) -> bool {
    id.split_once('-').is_some_and(|(seconds, random)| {
        !seconds.is_empty()
            && seconds.bytes().all(|b| b.is_ascii_digit())
            && seconds.parse::<u64>().is_ok()
            && random.len() == 32
            && random
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

fn status_id() -> ApiResult<String> {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| ApiError::internal())?
        .as_secs();
    let mut random = [0; 16];
    getrandom::fill(&mut random).map_err(|_| ApiError::internal())?;
    Ok(format!("{seconds}-{:032x}", u128::from_be_bytes(random)))
}

fn valid_version(version: &str) -> bool {
    let mut parts = version.split('.');
    (0..3).all(|_| {
        parts.next().is_some_and(|part| {
            !part.is_empty()
                && part.len() <= 9
                && (part == "0" || !part.starts_with('0'))
                && part.bytes().all(|b| b.is_ascii_digit())
        })
    }) && parts.next().is_none()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Check {}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Fetch {
    version: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Restore {
    confirm: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Switch {
    version: String,
    if_current: String,
    confirm: bool,
}

async fn json_body(req: Request) -> ApiResult<axum::body::Bytes> {
    let media = single_header(req.headers(), "content-type").and_then(|v| v.split(';').next());
    if media != Some("application/json") {
        return Err(ApiError::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "unsupported_media",
            "Send JSON",
        ));
    }
    axum::body::Bytes::from_request(req, &())
        .await
        .map_err(|_| ApiError::invalid("bad_request", "Invalid JSON"))
}

async fn json_args(op: Operation, req: Request) -> ApiResult<Value> {
    let bytes = json_body(req).await?;
    match op {
        Operation::Check => {
            parse::<Check>(&bytes)?;
            Ok(json!({}))
        }
        Operation::Fetch => {
            let args = parse::<Fetch>(&bytes)?;
            if !valid_version(&args.version) {
                return Err(ApiError::invalid("bad_request", "Invalid version"));
            }
            Ok(json!(args))
        }
        Operation::Apply | Operation::Rollback | Operation::Delete => {
            let args = parse::<Switch>(&bytes)?;
            if !args.confirm || !valid_version(&args.version) || !valid_version(&args.if_current) {
                return Err(ApiError::invalid("bad_request", "Invalid switch"));
            }
            Ok(json!(args))
        }
        Operation::Status | Operation::Upload | Operation::Restore => unreachable!(),
    }
}

fn parse<T: DeserializeOwned>(bytes: &[u8]) -> ApiResult<T> {
    if bytes.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
        return Err(ApiError::invalid("bad_request", "Invalid JSON"));
    }
    serde_json::from_slice(bytes).map_err(|_| ApiError::invalid("bad_request", "Invalid JSON"))
}

fn upload_size(headers: &HeaderMap) -> ApiResult<usize> {
    if single_header(headers, "content-type") != Some("application/octet-stream") {
        return Err(ApiError::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "unsupported_media",
            "Send the signed bundle",
        ));
    }
    if headers.contains_key(header::TRANSFER_ENCODING) {
        return Err(ApiError::invalid("bad_request", "Invalid upload"));
    }
    let size = single_header(headers, "content-length")
        .filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        .ok_or_else(|| ApiError::invalid("bad_request", "Missing length"))?
        .parse::<u64>()
        .map_err(|_| {
            ApiError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "too_large",
                "Upload is too large",
            )
        })?;
    if size > MAX_UPLOAD as u64 {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "too_large",
            "Upload is too large",
        ));
    }
    Ok(size as usize)
}

#[derive(Serialize)]
struct Actor {
    account_id: i64,
}

#[derive(Serialize)]
struct Call {
    v: u8,
    id: String,
    op: Operation,
    actor: Actor,
    args: Value,
}

impl Call {
    fn new(op: Operation, id: String, account_id: i64, args: Value) -> Self {
        Self {
            v: 1,
            id,
            op,
            actor: Actor { account_id },
            args,
        }
    }
}

struct Client {
    path: PathBuf,
    uid: u32,
    upload_slot: Semaphore,
}

impl Client {
    fn from_env() -> Result<Self, ()> {
        let Some(value) = std::env::var_os("FORMALYS_UPDATE_SOCKET") else {
            return Err(());
        };
        if value.as_encoded_bytes().len() > 107 {
            return Err(());
        }
        let path = PathBuf::from(value);
        if !path.is_absolute() || path.file_name().is_none() {
            return Err(());
        }
        let (local, _peer) = UnixStream::pair().map_err(|_| ())?;
        let uid = local.peer_cred().map_err(|_| ())?.uid();
        Ok(Self {
            path,
            uid,
            upload_slot: Semaphore::new(1),
        })
    }

    async fn connect(&self, call: &Call) -> ApiResult<BufReader<UnixStream>> {
        let dir = tokio::fs::symlink_metadata(self.path.parent().ok_or_else(unavailable)?)
            .await
            .map_err(|_| unavailable())?;
        let socket = tokio::fs::symlink_metadata(&self.path)
            .await
            .map_err(|_| unavailable())?;
        if !dir.is_dir()
            || dir.uid() != self.uid
            || dir.mode() & 0o7777 != 0o700
            || !socket.file_type().is_socket()
            || socket.uid() != self.uid
            || socket.mode() & 0o7777 != 0o600
        {
            return Err(unavailable());
        }
        let mut stream = UnixStream::connect(&self.path)
            .await
            .map_err(|_| unavailable())?;
        if stream.peer_cred().map_err(|_| unavailable())?.uid() != self.uid {
            return Err(unavailable());
        }
        let mut data = serde_json::to_vec(call).map_err(|_| unavailable())?;
        data.push(b'\n');
        if data.len() > MAX_REQUEST {
            return Err(ApiError::invalid("bad_request", "Request is too large"));
        }
        stream.write_all(&data).await.map_err(|_| unavailable())?;
        Ok(BufReader::new(stream))
    }

    async fn control<T: DeserializeOwned>(&self, call: &Call) -> ApiResult<T> {
        timeout(CONTROL_TIMEOUT, async {
            let mut socket = self.connect(call).await?;
            decode_reply(&reply_line(&mut socket).await?, &call.id)
        })
        .await
        .map_err(|_| {
            ApiError::new(
                StatusCode::REQUEST_TIMEOUT,
                "timeout",
                "The runner timed out",
            )
        })?
    }

    async fn upload(&self, call: &Call, body: Body, size: usize) -> ApiResult<Value> {
        let mut socket = timeout(CONTROL_TIMEOUT, async {
            let mut socket = self.connect(call).await?;
            let reply = reply_line(&mut socket).await?;
            match parse::<ReadyReply>(&reply) {
                Ok(ReadyReply {
                    v: 1,
                    id,
                    ok: true,
                    result: Ready { ready: true },
                    error: None,
                }) if id == call.id => Ok(socket),
                _ => match decode_reply::<Value>(&reply, &call.id) {
                    Err(error) => Err(error),
                    Ok(_) => Err(unavailable()),
                },
            }
        })
        .await
        .map_err(|_| {
            ApiError::new(
                StatusCode::REQUEST_TIMEOUT,
                "timeout",
                "The runner timed out",
            )
        })??;

        stream_upload(socket.get_mut(), body, size).await?;
        let final_reply = timeout(IDLE_TIMEOUT, reply_line(&mut socket))
            .await
            .map_err(|_| {
                ApiError::new(
                    StatusCode::REQUEST_TIMEOUT,
                    "timeout",
                    "The runner timed out",
                )
            })??;
        decode_reply(&final_reply, &call.id)
    }
}

async fn stream_upload(
    stream: &mut UnixStream,
    mut body: Body,
    mut remaining: usize,
) -> ApiResult<()> {
    let mut deadline = Instant::now() + IDLE_TIMEOUT;
    while let Some(frame) = timeout_at(deadline, poll_fn(|cx| Pin::new(&mut body).poll_frame(cx)))
        .await
        .map_err(|_| {
            ApiError::new(
                StatusCode::REQUEST_TIMEOUT,
                "timeout",
                "The upload timed out",
            )
        })?
    {
        let mut bytes = frame
            .map_err(|_| ApiError::invalid("bad_request", "Invalid upload"))?
            .into_data()
            .map_err(|_| ApiError::invalid("bad_request", "Invalid upload"))?;
        remaining = remaining
            .checked_sub(bytes.len())
            .ok_or_else(|| ApiError::invalid("bad_request", "Invalid upload"))?;
        while !bytes.is_empty() {
            let written = timeout(IDLE_TIMEOUT, stream.write(&bytes))
                .await
                .map_err(|_| {
                    ApiError::new(
                        StatusCode::REQUEST_TIMEOUT,
                        "timeout",
                        "The upload timed out",
                    )
                })?
                .map_err(|_| unavailable())?;
            if written == 0 {
                return Err(unavailable());
            }
            bytes = bytes.slice(written..);
            deadline = Instant::now() + IDLE_TIMEOUT;
        }
    }
    if remaining != 0 {
        return Err(ApiError::invalid("bad_request", "Invalid upload"));
    }
    stream.shutdown().await.map_err(|_| unavailable())
}

async fn reply_line(socket: &mut BufReader<UnixStream>) -> ApiResult<Vec<u8>> {
    let mut line = Vec::new();
    socket
        .take(MAX_REPLY as u64)
        .read_until(b'\n', &mut line)
        .await
        .map_err(|_| unavailable())?;
    if line.pop() != Some(b'\n') {
        return Err(unavailable());
    }
    Ok(line)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadyReply {
    v: u8,
    id: String,
    ok: bool,
    result: Ready,
    error: Option<serde_json::Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ready {
    ready: bool,
}

fn required_nullable<'de, D, T>(de: D) -> std::result::Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::deserialize(de)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply<T> {
    v: u8,
    #[serde(deserialize_with = "required_nullable")]
    id: Option<String>,
    ok: bool,
    #[serde(
        deserialize_with = "required_nullable",
        bound(deserialize = "T: Deserialize<'de>")
    )]
    result: Option<T>,
    #[serde(deserialize_with = "required_nullable")]
    error: Option<ReplyError>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReplyError {
    code: String,
}

fn decode_reply<T: DeserializeOwned>(bytes: &[u8], id: &str) -> ApiResult<T> {
    let reply = parse::<Reply<T>>(bytes).map_err(|_| unavailable())?;
    if reply.v != 1 {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "unsupported_protocol",
            "The runner protocol is not supported",
        ));
    }
    let echoed = reply.id.as_deref();
    match (reply.ok, reply.result, reply.error) {
        (true, Some(result), None) if echoed == Some(id) => Ok(result),
        (false, None, Some(err)) if echoed.is_none() || echoed == Some(id) => {
            // Without an id the runner refused this process before it read the call.
            if echoed.is_none() && err.code == "forbidden" {
                return Err(unavailable());
            }
            Err(socket_error(&err.code))
        }
        _ => Err(unavailable()),
    }
}

fn socket_error(code: &str) -> ApiError {
    match code {
        // The caller is already known to be the owner, so the host has not granted browser updates.
        "forbidden" => ApiError::new(
            StatusCode::FORBIDDEN,
            "updates_not_granted",
            "Browser updates are not allowed on this server yet",
        ),
        "not_found" => ApiError::not_found(),
        "too_large" => ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "too_large",
            "Upload is too large",
        ),
        "unsupported_media" => ApiError::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "unsupported_media",
            "Send the signed bundle",
        ),
        "bad_request" => ApiError::invalid("bad_request", "The runner refused the request"),
        "id_expired" => ApiError::invalid("id_expired", "The request expired. Start again."),
        "busy" => ApiError::conflict("busy", "The runner is busy"),
        "id_conflict" => ApiError::conflict("id_conflict", "The request id was used before"),
        "stale_selection" => ApiError::conflict("stale_selection", "The selected version changed"),
        "timeout" => ApiError::new(
            StatusCode::REQUEST_TIMEOUT,
            "timeout",
            "The runner timed out",
        ),
        "unsupported_protocol" => ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "unsupported_protocol",
            "The runner protocol is not supported",
        ),
        "storage" => ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "storage", "Storage failed"),
        _ => unavailable(),
    }
}

fn unavailable() -> ApiError {
    ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "unavailable",
        "Updates are not available",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_network_failure_without_ca_certificates_names_the_certificates() {
        for (error, has_certificates, expected) in [
            (json!("network"), false, json!("certificates")),
            (json!("network"), true, json!("network")),
            (json!("rate_limited"), false, json!("rate_limited")),
            (json!(null), false, json!(null)),
        ] {
            let mut status = json!({"job": {"state": "failed", "error": error}});
            explain_network_failure(&mut status, has_certificates);
            assert_eq!(status["job"]["error"], expected);
        }
        let mut idle = json!({"job": null});
        explain_network_failure(&mut idle, false);
        assert_eq!(idle, json!({"job": null}));
    }
}
