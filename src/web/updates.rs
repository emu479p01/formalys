use super::{
    Shared, cookie,
    db::{self, Error, Result},
    single, valid_scope,
};
use axum::{
    Json, Router,
    body::{Body, HttpBody, to_bytes},
    extract::{FromRequest, Request, State},
    http::{HeaderMap, Method, StatusCode, header},
    response::{IntoResponse, Response},
    routing::any,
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
const BAD_REQUEST: Error = Error(400, "bad_request");
const UNAVAILABLE: Error = Error(503, "unavailable");
const TIMEOUT: Error = Error(408, "timeout");
const BUSY: Error = Error(409, "busy");

#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Operation {
    Status,
    Check,
    Fetch,
    Upload,
    Apply,
    Rollback,
}

const ROUTES: [(&str, Operation); 6] = [
    ("/api/updates", Operation::Status),
    ("/api/updates/check", Operation::Check),
    ("/api/updates/fetch", Operation::Fetch),
    ("/api/updates/upload", Operation::Upload),
    ("/api/updates/apply", Operation::Apply),
    ("/api/updates/rollback", Operation::Rollback),
];

pub(super) fn operation(path: &str) -> Option<Operation> {
    ROUTES.iter().find(|(p, _)| *p == path).map(|(_, op)| *op)
}

pub(super) fn routes() -> Router<Shared> {
    ROUTES
        .into_iter()
        .fold(Router::new(), |router, (path, op)| {
            router.route(path, any(move |State(state), req| handle(state, op, req)))
        })
}

async fn handle(state: Shared, op: Operation, req: Request) -> Result<Response> {
    let started = Instant::now();
    let method = if op == Operation::Status {
        Method::GET
    } else {
        Method::POST
    };
    if req.method() != method {
        return Ok((
            StatusCode::METHOD_NOT_ALLOWED,
            [(header::ALLOW, method.as_str())],
            Json(json!({"error": "bad_request"})),
        )
            .into_response());
    }
    let actor = {
        // The upload bypasses the general request guard only for its transfer.
        let _auth_slot = if op == Operation::Upload {
            Some(state.slots.try_acquire().map_err(|_| BUSY)?)
        } else {
            None
        };
        authenticate(&state, req.headers()).await?
    };
    if op == Operation::Status {
        let receipt = req
            .uri()
            .query()
            .map(|q| {
                q.strip_prefix("id=")
                    .filter(|id| valid_id(id))
                    .ok_or(BAD_REQUEST)
            })
            .transpose()?
            .map(str::to_owned);
        to_bytes(req.into_body(), 0)
            .await
            .map_err(|_| BAD_REQUEST)?;
        let call = Call::new(op, status_id()?, actor, json!({"id": receipt}));
        let client = state.update_client.as_ref().ok_or(UNAVAILABLE)?;
        return Ok(Json(client.control::<UpdateStatus>(&call).await?).into_response());
    }
    if req.uri().query().is_some() {
        return Err(BAD_REQUEST);
    }
    let id = single(
        req.headers(),
        header::HeaderName::from_static("x-formalys-update-id"),
    )
    .filter(|id| valid_id(id))
    .ok_or(BAD_REQUEST)?
    .to_owned();

    let receipt = if op == Operation::Upload {
        let size = upload_size(req.headers())?;
        let client = state.update_client.as_ref().ok_or(UNAVAILABLE)?;
        let _permit = client.upload_slot.try_acquire().map_err(|_| BUSY)?;
        let call = Call::new(op, id, actor, json!({"size": size}));
        timeout_at(
            started + UPLOAD_TIMEOUT,
            client.upload(&call, req.into_body(), size),
        )
        .await
        .map_err(|_| TIMEOUT)??
    } else {
        let args = json_args(op, req).await?;
        let client = state.update_client.as_ref().ok_or(UNAVAILABLE)?;
        let call = Call::new(op, id, actor, args);
        client.control(&call).await?
    };
    Ok((StatusCode::ACCEPTED, Json(receipt)).into_response())
}

#[derive(Serialize)]
struct Actor {
    user: String,
    app: String,
}

async fn authenticate(state: &Shared, headers: &HeaderMap) -> Result<Actor> {
    let token = cookie(headers)
        .map_err(|_| Error(401, "unauthenticated"))?
        .to_owned();
    let db_state = state.clone();
    let worker = tokio::task::spawn_blocking(move || {
        let conn = db_state.db.lock().map_err(|_| Error(503, "storage"))?;
        db::update_actor(&conn, &token).map_err(|err| match err.0 {
            401 => Error(401, "unauthenticated"),
            _ => Error(503, "storage"),
        })
    });
    let (user, app) = timeout(IDLE_TIMEOUT, worker)
        .await
        .map_err(|_| TIMEOUT)?
        .map_err(|_| Error(503, "storage"))??;
    let scope = single(headers, header::HeaderName::from_static("x-formalys-scope"))
        .filter(|value| valid_scope(value))
        .ok_or(BAD_REQUEST)?;
    if scope != format!("{user}/{app}") {
        return Err(Error(412, "scope_mismatch"));
    }
    Ok(Actor { user, app })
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

fn status_id() -> Result<String> {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| UNAVAILABLE)?
        .as_secs();
    let mut random = [0; 16];
    getrandom::fill(&mut random).map_err(|_| UNAVAILABLE)?;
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

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Switch {
    version: String,
    if_current: String,
    confirm: bool,
}

async fn json_args(op: Operation, req: Request) -> Result<Value> {
    let media = single(req.headers(), header::CONTENT_TYPE).and_then(|v| v.split(';').next());
    if media != Some("application/json") {
        return Err(Error(415, "unsupported_media"));
    }
    let bytes = axum::body::Bytes::from_request(req, &())
        .await
        .map_err(|err| {
            if err.status() == StatusCode::PAYLOAD_TOO_LARGE {
                Error(413, "too_large")
            } else {
                BAD_REQUEST
            }
        })?;
    match op {
        Operation::Check => {
            parse::<Check>(&bytes)?;
            Ok(json!({}))
        }
        Operation::Fetch => {
            let args = parse::<Fetch>(&bytes)?;
            if !valid_version(&args.version) {
                return Err(BAD_REQUEST);
            }
            Ok(json!(args))
        }
        Operation::Apply | Operation::Rollback => {
            let args = parse::<Switch>(&bytes)?;
            if !args.confirm || !valid_version(&args.version) || !valid_version(&args.if_current) {
                return Err(BAD_REQUEST);
            }
            Ok(json!(args))
        }
        Operation::Status | Operation::Upload => unreachable!(),
    }
}

fn parse<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    // Deserialize from an object so Serde cannot accept a struct as a positional array.
    if bytes.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
        return Err(BAD_REQUEST);
    }
    serde_json::from_slice(bytes).map_err(|_| BAD_REQUEST)
}

fn upload_size(headers: &HeaderMap) -> Result<usize> {
    if single(headers, header::CONTENT_TYPE) != Some("application/octet-stream") {
        return Err(Error(415, "unsupported_media"));
    }
    if headers.contains_key(header::TRANSFER_ENCODING) {
        return Err(BAD_REQUEST);
    }
    let size = single(headers, header::CONTENT_LENGTH)
        .filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        .ok_or(BAD_REQUEST)?
        .parse::<u64>()
        .map_err(|_| Error(413, "too_large"))?;
    if size > MAX_UPLOAD as u64 {
        return Err(Error(413, "too_large"));
    }
    Ok(size as usize)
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
    fn new(op: Operation, id: String, actor: Actor, args: Value) -> Self {
        Self {
            v: 1,
            id,
            op,
            actor,
            args,
        }
    }
}

pub(super) struct Client {
    path: PathBuf,
    uid: u32,
    upload_slot: Semaphore,
}

impl Client {
    pub(super) fn from_env() -> Result<Option<Self>> {
        let Some(value) = std::env::var_os("FORMALYS_UPDATE_SOCKET") else {
            return Ok(None);
        };
        if value.as_encoded_bytes().len() > 107 {
            return Err(Error(
                400,
                "FORMALYS_UPDATE_SOCKET exceeds the 107-byte Unix socket pathname limit",
            ));
        }
        let path = PathBuf::from(value);
        if !path.is_absolute() || path.file_name().is_none() {
            return Err(Error(
                400,
                "FORMALYS_UPDATE_SOCKET must be an absolute socket pathname",
            ));
        }
        // Linux supplies the process's effective UID on our local socket pair
        // and the supervisor's UID on its connection via SO_PEERCRED.
        let (local, _peer) = UnixStream::pair().map_err(|_| UNAVAILABLE)?;
        let uid = local.peer_cred().map_err(|_| UNAVAILABLE)?.uid();
        Ok(Some(Self {
            path,
            uid,
            upload_slot: Semaphore::new(1),
        }))
    }

    async fn connect(&self, call: &Call) -> Result<BufReader<UnixStream>> {
        let dir = tokio::fs::symlink_metadata(self.path.parent().ok_or(UNAVAILABLE)?)
            .await
            .map_err(|_| UNAVAILABLE)?;
        let socket = tokio::fs::symlink_metadata(&self.path)
            .await
            .map_err(|_| UNAVAILABLE)?;
        if !dir.is_dir()
            || dir.uid() != self.uid
            || dir.mode() & 0o7777 != 0o700
            || !socket.file_type().is_socket()
            || socket.uid() != self.uid
            || socket.mode() & 0o7777 != 0o600
        {
            return Err(UNAVAILABLE);
        }
        let mut stream = UnixStream::connect(&self.path)
            .await
            .map_err(|_| UNAVAILABLE)?;
        if stream.peer_cred().map_err(|_| UNAVAILABLE)?.uid() != self.uid {
            return Err(UNAVAILABLE);
        }
        let mut data = serde_json::to_vec(call).map_err(|_| UNAVAILABLE)?;
        data.push(b'\n');
        if data.len() > MAX_REQUEST {
            return Err(BAD_REQUEST);
        }
        stream.write_all(&data).await.map_err(|_| UNAVAILABLE)?;
        Ok(BufReader::new(stream))
    }

    async fn control<T: DeserializeOwned>(&self, call: &Call) -> Result<T> {
        timeout(CONTROL_TIMEOUT, async {
            let mut socket = self.connect(call).await?;
            decode_reply(&reply_line(&mut socket).await?, &call.id)
        })
        .await
        .map_err(|_| TIMEOUT)?
    }

    async fn upload(&self, call: &Call, body: Body, size: usize) -> Result<Job> {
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
                _ => match decode_reply::<Job>(&reply, &call.id) {
                    Err(error) => Err(error),
                    Ok(_) => Err(UNAVAILABLE),
                },
            }
        })
        .await
        .map_err(|_| TIMEOUT)??;

        stream_upload(socket.get_mut(), body, size).await?;
        // Give the supervisor time to check framing and commit the receipt.
        // The 120-second request deadline still bounds this wait.
        let final_reply = timeout(IDLE_TIMEOUT, reply_line(&mut socket))
            .await
            .map_err(|_| TIMEOUT)??;
        decode_reply(&final_reply, &call.id)
    }
}

async fn stream_upload(
    stream: &mut UnixStream,
    mut body: Body,
    mut remaining: usize,
) -> Result<()> {
    let mut deadline = Instant::now() + IDLE_TIMEOUT;
    while let Some(frame) = timeout_at(deadline, poll_fn(|cx| Pin::new(&mut body).poll_frame(cx)))
        .await
        .map_err(|_| TIMEOUT)?
    {
        let mut bytes = frame
            .map_err(|_| BAD_REQUEST)?
            .into_data()
            .map_err(|_| BAD_REQUEST)?;
        remaining = remaining.checked_sub(bytes.len()).ok_or(BAD_REQUEST)?;
        while !bytes.is_empty() {
            let written = timeout(IDLE_TIMEOUT, stream.write(&bytes))
                .await
                .map_err(|_| TIMEOUT)?
                .map_err(|_| UNAVAILABLE)?;
            if written == 0 {
                return Err(UNAVAILABLE);
            }
            bytes = bytes.slice(written..);
            deadline = Instant::now() + IDLE_TIMEOUT;
        }
    }
    if remaining != 0 {
        return Err(BAD_REQUEST);
    }
    stream.shutdown().await.map_err(|_| UNAVAILABLE)
}

async fn reply_line(socket: &mut BufReader<UnixStream>) -> Result<Vec<u8>> {
    let mut line = Vec::new();
    socket
        .take(MAX_REPLY as u64)
        .read_until(b'\n', &mut line)
        .await
        .map_err(|_| UNAVAILABLE)?;
    if line.pop() != Some(b'\n') {
        return Err(UNAVAILABLE);
    }
    Ok(line)
}

/// The interim reply is a full v1 OK envelope (contract B).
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

fn decode_reply<T: DeserializeOwned>(bytes: &[u8], id: &str) -> Result<T> {
    let reply = parse::<Reply<T>>(bytes).map_err(|_| UNAVAILABLE)?;
    if reply.v != 1 {
        return Err(Error(503, "unsupported_protocol"));
    }
    let echoed = reply.id.as_deref();
    match (reply.ok, reply.result, reply.error) {
        (true, Some(result), None) if echoed == Some(id) => Ok(result),
        (false, None, Some(err)) if echoed.is_none() || echoed == Some(id) => {
            Err(socket_error(&err.code))
        }
        _ => Err(UNAVAILABLE),
    }
}

fn socket_error(code: &str) -> Error {
    match code {
        "forbidden" => Error(403, "forbidden"),
        "not_found" => Error(404, "not_found"),
        "too_large" => Error(413, "too_large"),
        "unsupported_media" => Error(415, "unsupported_media"),
        "bad_request" => BAD_REQUEST,
        "id_expired" => Error(400, "id_expired"),
        "busy" => BUSY,
        "id_conflict" => Error(409, "id_conflict"),
        "stale_selection" => Error(409, "stale_selection"),
        "timeout" => TIMEOUT,
        "unsupported_protocol" => Error(503, "unsupported_protocol"),
        "storage" => Error(503, "storage"),
        _ => UNAVAILABLE,
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct UpdateStatus {
    runner: String,
    #[serde(deserialize_with = "required_nullable")]
    current: Option<String>,
    #[serde(deserialize_with = "required_nullable")]
    previous: Option<Staged>,
    #[serde(deserialize_with = "required_nullable")]
    highest_healthy: Option<String>,
    #[serde(deserialize_with = "required_nullable")]
    latest: Option<Latest>,
    staged: Vec<Staged>,
    #[serde(deserialize_with = "required_nullable")]
    last_switch: Option<Job>,
    #[serde(deserialize_with = "required_nullable")]
    job: Option<Job>,
    now: u64,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Staged {
    version: String,
    source: Source,
    eligible: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Source {
    Signed,
    Bundled,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Latest {
    version: String,
    min_runner: String,
    input_min: u64,
    input_max: u64,
    output: u64,
    notes: String,
    eligible: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Job {
    #[serde(deserialize_with = "required_nullable")]
    id: Option<String>,
    #[serde(deserialize_with = "required_nullable")]
    op: Option<String>,
    state: JobState,
    phase: JobPhase,
    #[serde(deserialize_with = "required_nullable")]
    from: Option<String>,
    #[serde(deserialize_with = "required_nullable")]
    target: Option<String>,
    #[serde(deserialize_with = "required_nullable")]
    txid: Option<String>,
    at: String,
    #[serde(deserialize_with = "required_nullable")]
    error: Option<String>,
    #[serde(deserialize_with = "required_nullable")]
    active_version: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum JobState {
    Queued,
    Running,
    Succeeded,
    Failed,
    Restored,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum JobPhase {
    Queued,
    Checking,
    Downloading,
    Verifying,
    Stopping,
    Snapshot,
    Trial,
    Restoring,
    Done,
}
