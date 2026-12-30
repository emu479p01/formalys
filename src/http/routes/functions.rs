//! Functions for programs (`/api/v1/functions`) and the management of their tokens.
use crate::{
    access::{ActorVia, record_audit},
    auth::{self, Caller, SessionBinding, client_address::ClientAddress, store::SessionVia},
    data::live_registry,
    http::{
        error::{ApiError, ApiResult},
        guard,
        state::AppState,
    },
    js::{
        action::{Action, Credential},
        function_token::{self as token, Live},
        idempotency::{self, Repeat},
    },
};
use axum::{
    Extension, Json, Router,
    extract::{Path, State, rejection::JsonRejection},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde_json::{Value, json};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/functions", get(available))
        .route("/api/v1/functions/{name}", post(run).get(describe))
        .route(
            "/api/system/function-tokens",
            get(list_tokens).post(create_token),
        )
        .route(
            "/api/system/function-tokens/{id}/revoke",
            post(revoke_token),
        )
}

fn too_many(seconds: u64) -> Response {
    refused("rate_limit", "Try again later", seconds)
}

fn refused(code: &'static str, message: &'static str, seconds: u64) -> Response {
    let mut response = ApiError::new(StatusCode::TOO_MANY_REQUESTS, code, message).into_response();
    response
        .headers_mut()
        .insert(header::RETRY_AFTER, seconds.into());
    response
}

enum SignIn {
    Token(Live, String),
    Wait(u64),
    Refused,
}

/// Reads the token and its run-as email. Failed attempts are slowed per source.
async fn sign_in(
    state: &AppState,
    headers: &HeaderMap,
    source: String,
) -> Result<SignIn, ApiError> {
    let secret = guard::single(headers, header::AUTHORIZATION).and_then(token::presented);
    state
        .db(move |db| {
            let tx = db.transaction()?;
            idempotency::expire(&tx)?;
            let found = match secret {
                Some(secret) => token::find(&tx, &secret)?,
                None => None,
            };
            let key = found.map_or_else(
                || format!("function:source:{source}"),
                |token| format!("function:token:{}", token.id),
            );
            let wait = auth::store::source_delay_secs(&tx, &key)?;
            if wait > 0 {
                return Ok(SignIn::Wait(wait.unsigned_abs()));
            }
            let outcome = match found {
                Some(token) => {
                    tx.execute(
                        "UPDATE FW_FunctionToken SET lastUsedAt=unixepoch() WHERE id=?1",
                        [token.id],
                    )?;
                    let email = tx.query_row(
                        "SELECT email FROM FW_Account WHERE id=?1",
                        [token.run_as],
                        |row| row.get(0),
                    )?;
                    SignIn::Token(token, email)
                }
                None => {
                    auth::store::record_source_failure(&tx, &key)?;
                    record_audit(&tx, None, ActorVia::Token, "", "function-token", "denied")?;
                    SignIn::Refused
                }
            };
            tx.commit()?;
            Ok(outcome)
        })
        .await
}

async fn available(
    State(state): State<AppState>,
    ClientAddress(source): ClientAddress,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let live = match sign_in(&state, &headers, source).await? {
        SignIn::Token(live, _) => live,
        SignIn::Wait(seconds) => return Ok(too_many(seconds)),
        SignIn::Refused => return Err(ApiError::unauthenticated()),
    };
    if let Err(seconds) = state.function_calls.count(live.id) {
        return Ok(too_many(seconds));
    }
    let directory = state.instance.state_dir.clone();
    let value = state
        .db(move |db| {
            let registry = live_registry(&directory, db).map_err(|_| ApiError::internal())?;
            token::runnable(db, &registry, live)
        })
        .await?;
    Ok(Json(value).into_response())
}

fn token_action(state: &AppState, live: Live, email: String, name: String, args: Value) -> Action {
    Action {
        caller: Caller {
            account_id: live.run_as,
            email,
            is_owner: false,
            signed_in_at: 0,
        },
        credential: Credential::FunctionToken(live.id),
        name,
        args,
        state_dir: state.instance.state_dir.clone(),
        environment: state.instance.environment,
        repeat: None,
    }
}

/// Whether a call that has no place to run in can still be told what its key holds.
/// It counts against the limit like any call.
async fn stored_for(
    state: &AppState,
    token: i64,
    name: &str,
    key: Option<[u8; 32]>,
) -> ApiResult<bool> {
    let Some(key) = key else {
        return Ok(false);
    };
    let name = name.to_owned();
    let known = state
        .db(move |db| Ok(idempotency::known(db, token, &name, &key)?))
        .await?;
    Ok(known && state.function_calls.count(token).is_ok())
}

/// What the function takes, for a token that may run it.
async fn describe(
    State(state): State<AppState>,
    ClientAddress(source): ClientAddress,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> ApiResult<Response> {
    let (live, email) = match sign_in(&state, &headers, source).await? {
        SignIn::Token(live, email) => (live, email),
        SignIn::Wait(seconds) => return Ok(too_many(seconds)),
        SignIn::Refused => return Err(ApiError::unauthenticated()),
    };
    if let Err(seconds) = state.function_calls.count(live.id) {
        return Ok(too_many(seconds));
    }
    let action = token_action(&state, live, email, name, Value::Null);
    let value = state.db(move |db| action.describe(db)).await?;
    Ok(Json(value).into_response())
}

async fn run(
    State(state): State<AppState>,
    ClientAddress(source): ClientAddress,
    headers: HeaderMap,
    Path(name): Path<String>,
    body: Result<Option<Json<Value>>, JsonRejection>,
) -> ApiResult<Response> {
    let (live, email) = match sign_in(&state, &headers, source).await? {
        SignIn::Token(live, email) => (live, email),
        SignIn::Wait(seconds) => return Ok(too_many(seconds)),
        SignIn::Refused => return Err(ApiError::unauthenticated()),
    };
    let key = idempotency::key(&headers);
    let running = match state.function_calls.start(live.id) {
        Ok(running) => Some(running),
        Err(refusal) => {
            let asked = key.as_ref().ok().copied().flatten();
            if !stored_for(&state, live.id, &name, asked).await? {
                return Ok(match refusal {
                    token::Refusal::OwnLimit(seconds) => too_many(seconds),
                    token::Refusal::Busy => refused(
                        "busy",
                        "The server is busy with other calls. Try again later",
                        token::BUSY_RETRY_SECONDS,
                    ),
                });
            }
            None
        }
    };
    let key = key?;
    let args = match body {
        Ok(body) => body.map_or_else(|| json!({}), |Json(value)| value),
        Err(rejection) => return Ok(rejection.into_response()),
    };
    let mut action = token_action(&state, live, email, name.clone(), args);
    action.repeat = key.map(|key| Repeat {
        token: live.id,
        key,
        args: [0; 32],
        only_stored: running.is_none(),
    });
    // Its own task: the call, its audit row and its place in the limits end
    // together, also when the program stops waiting.
    tokio::spawn(async move {
        let _running = running;
        let result = super::actions::execute(&state, action).await;
        // A replayed answer may be a failure with its own status.
        let status = result
            .as_ref()
            .map_or_else(|error| error.status, |response| response.status());
        let outcome = match status {
            status if status.is_success() => "success",
            status if status.is_server_error() => "failed",
            _ => "denied",
        };
        state
            .db(move |db| {
                // A name the token does not hold is the program's text and is left out.
                let named: bool = db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM FW_FunctionTokenScope
                         WHERE tokenId=?1 AND functionName=?2)",
                    rusqlite::params![live.id, name],
                    |row| row.get(0),
                )?;
                let operation = if named {
                    format!("function-token.run:{}:{name}", live.id)
                } else {
                    format!("function-token.run:{}", live.id)
                };
                record_audit(
                    db,
                    Some(live.run_as),
                    ActorVia::Token,
                    "",
                    &operation,
                    outcome,
                )?;
                Ok(())
            })
            .await?;
        result
    })
    .await
    .map_err(|_| ApiError::internal())?
}

async fn list_tokens(State(state): State<AppState>, caller: Caller) -> ApiResult<Json<Value>> {
    let directory = state.instance.state_dir.clone();
    state
        .db(move |db| {
            let registry = live_registry(&directory, db).map_err(|_| ApiError::internal())?;
            token::list(db, &caller, &registry)
        })
        .await
        .map(Json)
}

async fn create_token(
    State(state): State<AppState>,
    caller: Caller,
    via: Option<Extension<SessionVia>>,
    session: Option<Extension<SessionBinding>>,
    Json(request): Json<token::NewToken>,
) -> ApiResult<Response> {
    auth::require_owner(&caller)?;
    auth::fresh_sign_in(&caller, auth::request_via(via.as_ref().map(|v| &v.0))?)?;
    let directory = state.instance.state_dir.clone();
    let value = state
        .db(move |db| {
            let registry = live_registry(&directory, db).map_err(|_| ApiError::internal())?;
            token::create(
                db,
                &caller,
                session.as_ref().map(|s| &s.0),
                &registry,
                request,
            )
        })
        .await?;
    Ok((StatusCode::CREATED, Json(value)).into_response())
}

async fn revoke_token(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    state
        .db(move |db| token::revoke(db, &caller, &id))
        .await
        .map(Json)
}
