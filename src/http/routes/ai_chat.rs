//! Chat routes: connections, settings, conversations and runs, of the Designer chat and of the
//! AI assistant. Handlers stay thin; the rules live in `ai::chat`. Every write runs in one
//! transaction that re-reads the caller's rights. Design chat is refused outside DEV; the
//! assistant works in every environment.
use crate::{
    access::{self, ActorVia},
    ai::{
        chat::{
            self, harness, policy,
            runs::{self, End, Live},
            store::{self, ConnectionRow, ConversationRow, MessageRow},
        },
        data::store::{self as data_store, Mode},
        proposals, tokens,
    },
    auth::{self, Caller, SessionBinding, crypto::now, store::SessionVia},
    http::{
        error::{ApiError, ApiResult},
        routes::ai as tools,
        state::AppState,
    },
};
use axum::{
    Extension, Json, Router,
    extract::{Path, Query, State, rejection::JsonRejection},
    http::StatusCode,
    routing::{get, post},
};
use rusqlite::{Connection, TransactionBehavior};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

/// Newest messages of a conversation that the transcript route returns.
const MESSAGE_LIMIT: usize = 200;

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/ai/connections",
            get(list_connections).post(create_connection),
        )
        .route(
            "/api/ai/connections/{id}",
            axum::routing::patch(update_connection).delete(delete_connection),
        )
        .route("/api/ai/connections/{id}/test", post(test_connection))
        .route("/api/ai/connections/{id}/consent", post(accept_consent))
        .route("/api/ai/assistant", get(assistant))
        .route("/api/ai/settings", get(settings).put(save_settings))
        .route("/api/ai/cli-status", get(cli_status))
        .route(
            "/api/ai/conversations",
            get(list_conversations).post(create_conversation),
        )
        .route(
            "/api/ai/conversations/{id}",
            get(get_conversation).delete(delete_conversation),
        )
        .route("/api/ai/conversations/{id}/messages", post(send_message))
        .route("/api/ai/runs/{id}", get(poll_run))
        .route("/api/ai/runs/{id}/stop", post(stop_run))
}

/// The caller and the session it came from, for work in one transaction.
#[derive(Clone)]
struct Ctx {
    caller: Caller,
    binding: Option<SessionBinding>,
    via: Option<SessionVia>,
}

fn ctx(
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
    via: Option<Extension<SessionVia>>,
) -> Ctx {
    Ctx {
        caller,
        binding: session.map(|value| value.0),
        via: via.map(|value| value.0),
    }
}

/// Who may use a route at all. The handler checks the conversation, app and connection.
#[derive(Clone, Copy)]
enum Gate {
    /// Connections and settings: Designer's people in DEV, the Master Admin everywhere.
    Manage,
    /// Conversations and consent: also a person who may use the assistant in some app.
    Chat,
}

/// The Designer chat is open to this person: DEV, and owner or Customize somewhere.
fn designs(state: &AppState, db: &Connection, account: i64, owner: bool) -> bool {
    proposals::enabled(state).is_ok() && (owner || access::has_any_customize(db, account, false))
}

/// Some app is on for AI and this person may open it.
fn assists(db: &Connection, account: i64, owner: bool) -> ApiResult<bool> {
    let apps = db
        .prepare("SELECT app FROM FW_AiDataApp WHERE enabled=1")?
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(apps
        .iter()
        .any(|app| access::app_grant(db, account, app, owner).open))
}

/// Refuses a person the gate does not let through. It answers the same before the session is
/// looked at, whatever the request names.
fn pass(state: &AppState, db: &Connection, caller: &Caller, gate: Gate) -> ApiResult<()> {
    let account = caller.account_id;
    let owner = caller.is_owner && auth::store::is_owner(db, account)?;
    let allowed = access::account_enabled(db, account)
        && (owner
            || designs(state, db, account, owner)
            || matches!(gate, Gate::Chat) && assists(db, account, owner)?);
    if allowed {
        Ok(())
    } else {
        Err(ApiError::forbidden())
    }
}

/// `pass` for a route that does its own transaction. A refusal is audited.
async fn admit(state: &AppState, caller: Caller, operation: &'static str) -> ApiResult<()> {
    let context = state.clone();
    state
        .db(move |db| {
            let result = pass(&context, db, &caller, Gate::Chat);
            if result.is_err() {
                access::record_audit(
                    db,
                    Some(caller.account_id),
                    ActorVia::Ai,
                    "",
                    operation,
                    "denied",
                )?;
            }
            result
        })
        .await
}

/// Runs `body` in an immediate transaction. Refusals are audited; server errors roll back.
/// Chat must have recovered at startup. Due retention is purged first, in the same transaction.
async fn work<T: Send + 'static>(
    state: &AppState,
    ctx: Ctx,
    operation: &'static str,
    gate: Gate,
    body: impl FnOnce(&Connection, &Ctx, bool) -> ApiResult<T> + Send + 'static,
) -> ApiResult<T> {
    ready(state).await?;
    let registry = runs::store_for(&state.instance.state_dir);
    let context = state.clone();
    state
        .db(move |db| {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let purge = registry.purge_due();
            if purge {
                store::purge(&tx, now())?;
            }
            let result = (|| {
                pass(&context, &tx, &ctx.caller, gate)?;
                let owner = tokens::session_owner(&tx, &ctx.caller, ctx.binding.as_ref())?;
                body(&tx, &ctx, owner)
            })();
            match &result {
                Err(error) if error.status.is_server_error() => return Err(error.clone()),
                Err(_) => access::record_audit(
                    &tx,
                    Some(ctx.caller.account_id),
                    ActorVia::Ai,
                    "",
                    operation,
                    "denied",
                )?,
                Ok(_) => {}
            }
            tx.commit()?;
            if purge {
                registry.mark_purged();
            }
            result
        })
        .await
}

/// Chat refuses until startup recovery has succeeded. Recovery is retried here.
pub(crate) async fn ready(state: &AppState) -> ApiResult<()> {
    let registry = runs::store_for(&state.instance.state_dir);
    if registry.recovered() {
        return Ok(());
    }
    let shared = registry.clone();
    state
        .db(move |db| {
            chat::store::recover_runs(db)?;
            shared.set_recovered(true);
            Ok(())
        })
        .await
        .map_err(|_| {
            ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "chat_unavailable",
                "AI chat is unavailable until the server has finished starting",
            )
        })
}

fn parse<T>(body: Result<Json<T>, JsonRejection>) -> ApiResult<T> {
    body.map(|Json(value)| value)
        .map_err(|_| ApiError::invalid("invalid_json", "Provide a valid JSON request"))
}

fn invalid_connection() -> ApiError {
    ApiError::invalid("invalid_connection", "Check the connection fields")
}

fn unavailable() -> ApiError {
    ApiError::conflict(
        "connection_unavailable",
        "The AI connection is not available",
    )
}

/// Organization connections, and personal ones of the caller. CLI ones are the primary
/// owner's; other Master Admins see one only while it is on, to switch it off.
fn visible(db: &Connection, row: &ConnectionRow, account: i64, owner: bool) -> ApiResult<bool> {
    Ok(match row.account_id {
        None => {
            (owner || row.enabled)
                && (!row.is_cli()
                    || auth::store::is_primary_owner(db, account)?
                    || (owner && row.enabled))
        }
        Some(author) => author == account,
    })
}

/// A visible connection that the caller may also use or manage in full.
fn reserved(db: &Connection, row: &ConnectionRow, account: i64) -> ApiResult<bool> {
    Ok(row.is_cli() && !auth::store::is_primary_owner(db, account)?)
}

fn visible_row(db: &Connection, id: i64, account: i64, owner: bool) -> ApiResult<ConnectionRow> {
    let row = store::connection(db, id)?.ok_or_else(ApiError::not_found)?;
    if visible(db, &row, account, owner)? {
        Ok(row)
    } else {
        Err(ApiError::not_found())
    }
}

fn data_to(row: &ConnectionRow) -> &'static str {
    match row.provider.as_str() {
        "anthropic" => "Anthropic (its API)",
        "openai" => "OpenAI (its API)",
        "openai_compatible" => "The address the administrator set",
        _ => "This server's Claude Code command",
    }
}

/// The host of a compatible address, with its port; never the path, query or credentials.
fn destination_host(row: &ConnectionRow) -> Option<String> {
    if row.provider != "openai_compatible" {
        return None;
    }
    let url = url::Url::parse(row.base_url.as_deref()?).ok()?;
    let host = url.host_str()?;
    Some(match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_string(),
    })
}

/// Whether a run could start on this connection now, and why not when it cannot.
fn usable(
    state: &AppState,
    db: &Connection,
    row: &ConnectionRow,
) -> ApiResult<(bool, Option<&'static str>)> {
    if !row.enabled {
        return Ok((false, Some("disabled")));
    }
    if matches!(row.provider.as_str(), "anthropic" | "openai") && row.secret_enc.is_none() {
        return Ok((false, Some("secret_missing")));
    }
    let secret = match &row.secret_enc {
        Some(encrypted) => match store::decrypt_secret(db, &state.instance.state_dir, encrypted) {
            Ok(secret) => Some(secret),
            Err(_) => return Ok((false, Some("secret_unreadable"))),
        },
        None => None,
    };
    match chat::connector_for(&state.instance.state_dir, row, secret) {
        Ok(_) => Ok((true, None)),
        Err(_) if row.is_cli() => Ok((false, Some("cli_unavailable"))),
        Err(_) => Ok((false, Some("provider_unavailable"))),
    }
}

fn connection_json(
    state: &AppState,
    db: &Connection,
    row: &ConnectionRow,
    account: i64,
    owner: bool,
) -> ApiResult<Value> {
    let (usable, reason) = if reserved(db, row, account)? {
        (false, Some("primary_only"))
    } else {
        usable(state, db, row)?
    };
    let (runs, input, output) = store::usage_person(db, &store::day(now()), account, row.id)?;
    Ok(json!({
        "id": row.id,
        "scope": if row.is_organization() { "organization" } else { "personal" },
        "provider": row.provider,
        "name": row.name,
        "model": row.model,
        "baseUrl": owner.then(|| row.base_url.clone()).flatten(),
        "enabled": row.enabled,
        "hasSecret": row.secret_enc.is_some(),
        "usable": usable,
        "unusableReason": reason,
        "consented": store::consented(db, account, row.id)?,
        "dataTo": data_to(row),
        "destinationHost": destination_host(row),
        "destinationRevision": store::destination_revision(db, row.id)?,
        "dailyTokensPerson": row.daily_tokens_person,
        "dailyTokensTotal": row.daily_tokens_total,
        "dailyRuns": row.daily_runs,
        "usageToday": {"runs": runs, "inputTokens": input, "outputTokens": output},
        "warningAcknowledged": row.warning_ack_at.is_some(),
    }))
}

async fn list_connections(
    State(state): State<AppState>,
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
    via: Option<Extension<SessionVia>>,
) -> ApiResult<Json<Value>> {
    warm_cli(&state).await;
    let context = state.clone();
    work(
        &state,
        ctx(caller, session, via),
        "ai.connection.list",
        Gate::Manage,
        move |db, ctx, owner| {
            let account = ctx.caller.account_id;
            let data = store::connections_visible(db, account, owner)?
                .iter()
                .map(|row| connection_json(&context, db, row, account, owner))
                .collect::<ApiResult<Vec<_>>>()?;
            Ok(Json(json!({"data": data, "canManage": owner})))
        },
    )
    .await
}

/// The fields of a connection. Each is optional here; creation checks the required ones.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ConnectionInput {
    scope: Option<String>,
    provider: Option<String>,
    name: Option<String>,
    model: Option<String>,
    base_url: Option<String>,
    secret: Option<String>,
    enabled: Option<bool>,
    daily_tokens_person: Option<i64>,
    daily_tokens_total: Option<i64>,
    daily_runs: Option<i64>,
    acknowledge_warning: Option<bool>,
}

impl ConnectionInput {
    /// `{"enabled": false}` and nothing that changes the connection otherwise.
    fn only_switches_off(&self) -> bool {
        self.enabled == Some(false)
            && self.provider.is_none()
            && self.name.is_none()
            && self.model.is_none()
            && self.base_url.is_none()
            && self.secret.is_none()
            && self.daily_tokens_person.is_none()
            && self.daily_tokens_total.is_none()
            && self.daily_runs.is_none()
            && self.acknowledge_warning.is_none()
    }
}

fn provider_of(raw: &str) -> ApiResult<&'static str> {
    match raw {
        "anthropic" => Ok("anthropic"),
        "openai" => Ok("openai"),
        "openai_compatible" => Ok("openai_compatible"),
        "claude_cli" => Ok("claude_cli"),
        "codex_cli" => Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "unsupported_provider",
            "Codex is not available in this version",
        )),
        _ => Err(invalid_connection()),
    }
}

fn short_text(raw: &str, max: usize) -> ApiResult<String> {
    let text = raw.trim();
    if text.is_empty() || text.chars().count() > max || text.chars().any(char::is_control) {
        return Err(invalid_connection());
    }
    Ok(text.to_string())
}

fn limit(value: Option<i64>, current: i64, max: i64) -> ApiResult<i64> {
    match value {
        None => Ok(current),
        Some(value) if (1..=max).contains(&value) => Ok(value),
        Some(_) => Err(invalid_connection()),
    }
}

/// A daily token limit. Below 20000 the reservation of one call would not fit, so it is refused.
const MIN_TOKEN_LIMIT: i64 = 20_000;

fn token_limit(value: Option<i64>, current: i64) -> ApiResult<i64> {
    match value {
        Some(value) if value < MIN_TOKEN_LIMIT => Err(ApiError::invalid(
            "invalid_token_limit",
            "A daily token limit must be at least 20000",
        )),
        _ => limit(value, current, 100_000_000),
    }
}

/// An https address, or http for a loopback or private address. No userinfo, query or fragment.
fn base_url(raw: &str) -> ApiResult<String> {
    let invalid = || {
        ApiError::invalid(
            "invalid_base_url",
            "Use an https address, or http for a private or loopback address",
        )
    };
    let url = url::Url::parse(raw.trim()).map_err(|_| invalid())?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(invalid());
    }
    let local = match url.host() {
        Some(url::Host::Domain(name)) => name.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback() || ip.is_private(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback() || (ip.segments()[0] & 0xfe00) == 0xfc00,
        None => return Err(invalid()),
    };
    match url.scheme() {
        "https" => {}
        "http" if local => {}
        _ => return Err(invalid()),
    }
    Ok(url.as_str().trim_end_matches('/').to_string())
}

/// Applies the fields that were sent. Checks what a connection may hold; never enables an
/// incomplete connection.
fn apply(
    state: &AppState,
    db: &Connection,
    ctx: &Ctx,
    owner: bool,
    row: &mut ConnectionRow,
    input: &ConnectionInput,
) -> ApiResult<()> {
    if let Some(provider) = &input.provider {
        row.provider = provider_of(provider)?.to_string();
    }
    if !row.is_organization() && !matches!(row.provider.as_str(), "anthropic" | "openai") {
        return Err(invalid_connection());
    }
    let cli = row.is_cli();
    let needs_owner = cli || row.provider == "openai_compatible" || row.is_organization();
    if (needs_owner && !owner) || reserved(db, row, ctx.caller.account_id)? {
        return Err(ApiError::forbidden());
    }
    if let Some(name) = &input.name {
        row.name = short_text(name, 80)?;
    }
    if let Some(model) = &input.model {
        row.model = short_text(model, 120)?;
    }
    row.daily_tokens_person = token_limit(input.daily_tokens_person, row.daily_tokens_person)?;
    row.daily_tokens_total = token_limit(input.daily_tokens_total, row.daily_tokens_total)?;
    row.daily_runs = limit(input.daily_runs, row.daily_runs, 10_000)?;
    if let Some(raw) = &input.base_url {
        if !owner {
            return Err(ApiError::forbidden());
        }
        if cli {
            return Err(invalid_connection());
        }
        row.base_url = if raw.trim().is_empty() {
            None
        } else {
            Some(base_url(raw)?)
        };
    }
    if let Some(secret) = &input.secret {
        if cli || secret.is_empty() || secret.len() > 4096 {
            return Err(invalid_connection());
        }
        row.secret_enc = Some(store::encrypt_secret(
            db,
            &state.instance.state_dir,
            secret,
        )?);
    }
    if let Some(enabled) = input.enabled {
        row.enabled = enabled;
    }
    if input.acknowledge_warning == Some(true) && cli {
        row.warning_ack_by = Some(ctx.caller.account_id);
        row.warning_ack_at = Some(now());
    }
    if row.enabled
        && matches!(row.provider.as_str(), "anthropic" | "openai")
        && row.secret_enc.is_none()
    {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "secret_required",
            "Enter the API key first",
        ));
    }
    if row.enabled && cli {
        if row.warning_ack_at.is_none() {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "warning_required",
                "Read and accept the subscription warning first",
            ));
        }
        if chat::connector_for(&state.instance.state_dir, row, None).is_err() {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "cli_not_ready",
                "The command-line tool is not ready on this server",
            ));
        }
    }
    Ok(())
}

/// Organization changes need a fresh interactive sign-in.
fn fresh_for(row: Option<&ConnectionRow>, ctx: &Ctx) -> ApiResult<()> {
    if row.is_none_or(ConnectionRow::is_organization) {
        auth::fresh_sign_in(&ctx.caller, auth::request_via(ctx.via.as_ref())?)?;
    }
    Ok(())
}

fn create_in(
    state: &AppState,
    db: &Connection,
    ctx: &Ctx,
    owner: bool,
    input: ConnectionInput,
) -> ApiResult<Value> {
    let organization = match input.scope.as_deref() {
        Some("organization") => true,
        Some("personal") => false,
        _ => return Err(invalid_connection()),
    };
    if organization && !owner {
        return Err(ApiError::forbidden());
    }
    if !organization
        && store::personal_count(db, ctx.caller.account_id)? >= store::MAX_PERSONAL_CONNECTIONS
    {
        return Err(ApiError::conflict(
            "personal_limit",
            "At most 5 personal connections are allowed",
        ));
    }
    let provider = provider_of(input.provider.as_deref().ok_or_else(invalid_connection)?)?;
    let name = short_text(input.name.as_deref().ok_or_else(invalid_connection)?, 80)?;
    let model = short_text(input.model.as_deref().ok_or_else(invalid_connection)?, 120)?;
    let mut row = ConnectionRow {
        id: 0,
        account_id: (!organization).then_some(ctx.caller.account_id),
        provider: provider.into(),
        name,
        base_url: None,
        model,
        secret_enc: None,
        enabled: false,
        warning_ack_by: None,
        warning_ack_at: None,
        daily_tokens_person: store::DEFAULT_DAILY_TOKENS_PERSON,
        daily_tokens_total: store::DEFAULT_DAILY_TOKENS_TOTAL,
        daily_runs: store::DEFAULT_DAILY_RUNS,
        created_at: now(),
    };
    apply(state, db, ctx, owner, &mut row, &input)?;
    let id = store::insert_connection(db, &row)?;
    access::record_audit(
        db,
        Some(ctx.caller.account_id),
        ActorVia::Ai,
        "",
        "ai.connection.create",
        "success",
    )?;
    let saved = store::connection(db, id)?.ok_or_else(ApiError::internal)?;
    connection_json(state, db, &saved, ctx.caller.account_id, owner)
}

/// Runs the command-line readiness check before any transaction, on a blocking thread. The check
/// reads files and runs the launcher, so it never runs under the database writer.
async fn warm_cli(state: &AppState) {
    let config = chat::connector::CliConfig {
        home: state.instance.state_dir.join("ai-cli"),
    };
    let _ = tokio::task::spawn_blocking(move || chat::cli::warm(&config)).await;
}

async fn create_connection(
    State(state): State<AppState>,
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
    via: Option<Extension<SessionVia>>,
    body: Result<Json<ConnectionInput>, JsonRejection>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let input = parse(body)?;
    warm_cli(&state).await;
    let context = state.clone();
    let value = work(
        &state,
        ctx(caller, session, via),
        "ai.connection.create",
        Gate::Manage,
        move |db, ctx, owner| {
            if input.scope.as_deref() == Some("organization") {
                fresh_for(None, ctx)?;
            }
            create_in(&context, db, ctx, owner, input)
        },
    )
    .await?;
    Ok((StatusCode::CREATED, Json(value)))
}

async fn update_connection(
    State(state): State<AppState>,
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
    via: Option<Extension<SessionVia>>,
    Path(id): Path<i64>,
    body: Result<Json<ConnectionInput>, JsonRejection>,
) -> ApiResult<Json<Value>> {
    let input = parse(body)?;
    warm_cli(&state).await;
    let context = state.clone();
    let value = work(
        &state,
        ctx(caller, session, via),
        "ai.connection.update",
        Gate::Manage,
        move |db, ctx, owner| {
            let account = ctx.caller.account_id;
            let mut row = visible_row(db, id, account, owner)?;
            if let Some(scope) = &input.scope {
                let current = if row.is_organization() {
                    "organization"
                } else {
                    "personal"
                };
                if scope != current {
                    return Err(invalid_connection());
                }
            }
            fresh_for(Some(&row), ctx)?;
            let before = row.clone();
            if reserved(db, &row, account)? {
                // Switching it off is all another Master Admin may do.
                if !input.only_switches_off() {
                    return Err(ApiError::forbidden());
                }
                row.enabled = false;
            } else {
                apply(&context, db, ctx, owner, &mut row, &input)?;
            }
            // A stored key goes only to the same provider and address. Otherwise a new key is
            // needed in this request, and the old consent and the runs on it end.
            let moved = before.destination() != row.destination();
            if moved && input.secret.is_none() && before.secret_enc.is_some() {
                return Err(ApiError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "secret_required",
                    "Enter the API key for the new provider or address",
                ));
            }
            if moved {
                store::clear_consent(db, id)?;
            }
            store::save_connection(db, &row)?;
            access::record_audit(
                db,
                Some(account),
                ActorVia::Ai,
                "",
                "ai.connection.update",
                "success",
            )?;
            let saved = store::connection(db, id)?.ok_or_else(ApiError::internal)?;
            // The runs and tests that the change stops end in this same write. A new destination
            // ends only the ones admitted with the old one.
            if moved {
                end_connection(
                    &context,
                    id,
                    Some(saved.destination()),
                    "connection_disabled",
                );
            } else if !saved.enabled {
                end_connection(&context, id, None, "connection_disabled");
            }
            connection_json(&context, db, &saved, account, owner)
        },
    )
    .await?;
    Ok(Json(value))
}

/// Asks the runs on the connection to end, and cancels its connection tests. With `change`, only
/// the ones admitted with another destination end. Called inside the write's closure.
fn end_connection(
    state: &AppState,
    connection: i64,
    change: Option<(String, String)>,
    reason: &'static str,
) {
    runs::store_for(&state.instance.state_dir).end_connection(
        connection,
        change,
        End::because(reason),
    );
}

async fn delete_connection(
    State(state): State<AppState>,
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
    via: Option<Extension<SessionVia>>,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let context = state.clone();
    work(
        &state,
        ctx(caller, session, via),
        "ai.connection.delete",
        Gate::Manage,
        move |db, ctx, owner| {
            let account = ctx.caller.account_id;
            let row = visible_row(db, id, account, owner)?;
            fresh_for(Some(&row), ctx)?;
            if (row.is_organization() && !owner) || reserved(db, &row, account)? {
                return Err(ApiError::forbidden());
            }
            store::delete_connection(db, id)?;
            access::record_audit(
                db,
                Some(account),
                ActorVia::Ai,
                "",
                "ai.connection.delete",
                "success",
            )?;
            // The runs end in this same write. Each one still writes its own end row.
            end_connection(&context, id, None, "connection_disabled");
            Ok(())
        },
    )
    .await?;
    Ok(Json(json!({"ok": true})))
}

async fn test_connection(
    State(state): State<AppState>,
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
    via: Option<Extension<SessionVia>>,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    warm_cli(&state).await;
    let directory = state.instance.state_dir.clone();
    let binding = session.as_ref().map(|value| value.0.clone());
    let (row, secret, account) = work(
        &state,
        ctx(caller, session, via),
        "ai.connection.test",
        Gate::Manage,
        move |db, ctx, owner| {
            let account = ctx.caller.account_id;
            let row = visible_row(db, id, account, owner)?;
            if (row.is_organization() && !owner) || reserved(db, &row, account)? {
                return Err(ApiError::forbidden());
            }
            let secret = match &row.secret_enc {
                Some(encrypted) => Some(store::decrypt_secret(db, &directory, encrypted)?),
                None => None,
            };
            Ok((row, secret, account))
        },
    )
    .await?;
    let registry = runs::store_for(&state.instance.state_dir);
    if !registry.test_allowed(id) {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "throttled",
            "Try again in a few seconds",
        ));
    }
    // The test runs in a task that owns its slot. If the request is dropped, the test still
    // finishes and frees the slot, and the slot is never left held.
    let task = tokio::spawn(async move {
        let destination = row.destination();
        let Some((probe_id, cancel)) = registry.start_probe(id, destination) else {
            return Err(ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "throttled",
                "Too many connection tests are running",
            ));
        };
        // The key is used only while the session and the connection still stand.
        let expected = row.clone();
        let still = state
            .db(move |db| {
                let active = binding
                    .as_ref()
                    .is_some_and(|session| session.active(db, account));
                let current = store::connection(db, id)?;
                Ok(active
                    && current.is_some_and(|current| {
                        current.enabled && current.destination() == expected.destination()
                    }))
            })
            .await;
        if !matches!(still, Ok(true)) {
            registry.finish_probe(probe_id);
            return Err(unavailable());
        }
        let directory = state.instance.state_dir.clone();
        let outcome =
            tokio::task::spawn_blocking(move || harness::probe(&directory, &row, secret, &cancel))
                .await;
        registry.finish_probe(probe_id);
        let outcome = outcome.map_err(|_| ApiError::internal())?;
        let result = if outcome.is_ok() { "success" } else { "failed" };
        state
            .db(move |db| {
                access::record_audit(
                    db,
                    Some(account),
                    ActorVia::Ai,
                    "",
                    "ai.connection.test",
                    result,
                )?;
                Ok(())
            })
            .await?;
        Ok(Json(match outcome {
            Ok(()) => json!({"ok": true}),
            Err(code) => json!({"ok": false, "code": code}),
        }))
    });
    task.await.map_err(|_| ApiError::internal())?
}

async fn accept_consent(
    State(state): State<AppState>,
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
    via: Option<Extension<SessionVia>>,
    Path(id): Path<i64>,
    body: Result<Json<Value>, JsonRejection>,
) -> ApiResult<Json<Value>> {
    let context = state.clone();
    work(
        &state,
        ctx(caller, session, via),
        "ai.consent",
        Gate::Chat,
        move |db, ctx, owner| {
            let account = ctx.caller.account_id;
            let body = parse(body)?;
            if body["accept"].as_bool() != Some(true) {
                return Err(ApiError::invalid(
                    "invalid_consent",
                    "Accept the data notice to continue",
                ));
            }
            // `records` is the assistant's notice; without a scope it is the Designer chat's.
            let mode = match body["scope"].as_str() {
                None | Some("design") => Mode::Design,
                Some("records") => Mode::Assistant,
                Some(_) => {
                    return Err(ApiError::invalid("invalid_consent", "Unknown notice"));
                }
            };
            let allowed = match mode {
                Mode::Design => designs(&context, db, account, owner),
                Mode::Assistant => owner || assists(db, account, owner)?,
            };
            if !allowed {
                return Err(ApiError::forbidden());
            }
            let row = visible_row(db, id, account, owner)?;
            if reserved(db, &row, account)? {
                return Err(ApiError::forbidden());
            }
            if !row.enabled {
                return Err(unavailable());
            }
            let shown = body["destinationRevision"].as_str();
            if shown != Some(store::destination_revision(db, id)?.as_str()) {
                return Err(ApiError::conflict(
                    "destination_changed",
                    "The connection's destination changed. Read the data notice again",
                ));
            }
            let operation = match mode {
                Mode::Design => {
                    store::accept(db, account, id)?;
                    "ai.consent"
                }
                Mode::Assistant => {
                    data_store::accept(db, account, id)?;
                    "ai.consent.records"
                }
            };
            access::record_audit(db, Some(account), ActorVia::Ai, "", operation, "success")?;
            Ok(Json(json!({"ok": true})))
        },
    )
    .await
}

/// Whether the assistant can be used in this app, and on which connections.
async fn assistant(
    State(state): State<AppState>,
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
    Query(query): Query<AppQuery>,
) -> ApiResult<Json<Value>> {
    let app = query
        .app
        .ok_or_else(|| ApiError::invalid("invalid_app", "Choose an app"))?;
    let binding = binding_of(session)?;
    ready(&state).await?;
    warm_cli(&state).await;
    let context = state.clone();
    state
        .db(move |db| {
            let account = caller.account_id;
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if !binding.active(&tx, account) || !access::account_enabled(&tx, account) {
                return Err(ApiError::unauthenticated());
            }
            let owner = auth::store::is_owner(&tx, account)?;
            let mut connections = Vec::new();
            let reason = if !tools::app_exists(&context, &tx, &app)
                || !access::app_grant(&tx, account, &app, owner).open
            {
                Some("no_access")
            } else if !data_store::app_enabled(&tx, &app) {
                Some("data_off")
            } else if !policy::assistant_open(&context, &tx, account, owner, &app)? {
                Some("no_access")
            } else {
                for row in store::connections_visible(&tx, account, owner)? {
                    if !policy::connection_open(&tx, Some(row.id), account, owner)? {
                        continue;
                    }
                    let mut value = connection_json(&context, &tx, &row, account, owner)?;
                    if value["usable"] == json!(true) {
                        value["dataConsented"] =
                            json!(data_store::consented(&tx, account, row.id)?);
                        connections.push(value);
                    }
                }
                connections.is_empty().then_some("no_connection")
            };
            Ok(Json(json!({
                "available": reason.is_none(),
                "reason": reason,
                "connections": connections,
            })))
        })
        .await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RetentionInput {
    retention_days: Option<i64>,
}

async fn settings(
    State(state): State<AppState>,
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
    via: Option<Extension<SessionVia>>,
) -> ApiResult<Json<Value>> {
    work(
        &state,
        ctx(caller, session, via),
        "ai.settings.read",
        Gate::Manage,
        |db, _, owner| {
            Ok(Json(
                json!({"retentionDays": store::retention_days(db)?, "canManage": owner}),
            ))
        },
    )
    .await
}

async fn save_settings(
    State(state): State<AppState>,
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
    via: Option<Extension<SessionVia>>,
    body: Result<Json<RetentionInput>, JsonRejection>,
) -> ApiResult<Json<Value>> {
    let input = parse(body)?;
    let days = input
        .retention_days
        .filter(|days| (1..=3650).contains(days))
        .ok_or_else(|| {
            ApiError::invalid(
                "invalid_retention",
                "Keep conversations from 1 to 3650 days",
            )
        })?;
    work(
        &state,
        ctx(caller, session, via),
        "ai.settings",
        Gate::Manage,
        move |db, ctx, owner| {
            if !owner {
                return Err(ApiError::forbidden());
            }
            store::set_retention_days(db, days)?;
            access::record_audit(
                db,
                Some(ctx.caller.account_id),
                ActorVia::Ai,
                "",
                "ai.settings",
                "success",
            )?;
            Ok(Json(json!({"retentionDays": days, "canManage": true})))
        },
    )
    .await
}

#[derive(Deserialize)]
struct CliStatusQuery {
    /// Ask the CLI again instead of using the recent answer about the sign-in.
    #[serde(default)]
    again: bool,
}

async fn cli_status(
    State(state): State<AppState>,
    Query(query): Query<CliStatusQuery>,
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
    via: Option<Extension<SessionVia>>,
) -> ApiResult<Json<Value>> {
    let config = chat::connector::CliConfig {
        home: state.instance.state_dir.join("ai-cli"),
    };
    warm_cli(&state).await;
    // Only the primary owner reaches this route. The CLI runs outside any transaction.
    let account = caller.account_id;
    let primary = state
        .db(move |db| Ok(auth::store::is_primary_owner(db, account)?))
        .await?;
    let signed_in = if primary {
        let home = config.home.clone();
        let config = chat::connector::CliConfig { home };
        tokio::task::spawn_blocking(move || chat::cli::signed_in(&config, query.again))
            .await
            .map_err(|_| ApiError::internal())?
    } else {
        None
    };
    work(
        &state,
        ctx(caller, session, via),
        "ai.cli.status",
        Gate::Manage,
        move |_, _, _| {
            if !primary {
                return Err(ApiError::forbidden());
            }
            let mut report = chat::cli::status(&config);
            report["claude"]["signedIn"] = json!(signed_in);
            Ok(Json(report))
        },
    )
    .await
}

fn conversation_json(db_runs: &runs::Runs, row: &ConversationRow) -> Value {
    json!({
        "id": row.id,
        "app": row.app,
        "mode": match row.mode {
            Mode::Design => "design",
            Mode::Assistant => "assistant",
        },
        "title": row.title,
        "connectionId": row.connection_id,
        "updatedAt": row.updated_at,
        "activeRunId": db_runs.for_conversation(row.id).map(|live| live.id),
    })
}

#[derive(Deserialize)]
struct AppQuery {
    app: Option<String>,
    mode: Option<String>,
}

/// No mode means the Designer chat.
fn mode_of(raw: Option<&str>) -> ApiResult<Mode> {
    match raw {
        None | Some("design") => Ok(Mode::Design),
        Some("assistant") => Ok(Mode::Assistant),
        Some(_) => Err(ApiError::invalid("invalid_mode", "Unknown chat mode")),
    }
}

/// Whether this person may have conversations of this mode in this app.
fn may_chat(
    state: &AppState,
    db: &Connection,
    account: i64,
    owner: bool,
    app: &str,
    mode: Mode,
) -> ApiResult<bool> {
    Ok(match mode {
        Mode::Design => {
            proposals::enabled(state).is_ok()
                && tools::app_exists(state, db, app)
                && access::app_grant(db, account, app, owner).customize
        }
        Mode::Assistant => policy::assistant_open(state, db, account, owner, app)?,
    })
}

async fn list_conversations(
    State(state): State<AppState>,
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
    via: Option<Extension<SessionVia>>,
    Query(query): Query<AppQuery>,
) -> ApiResult<Json<Value>> {
    let registry = runs::store_for(&state.instance.state_dir);
    let context = state.clone();
    work(
        &state,
        ctx(caller, session, via),
        "ai.chat.list",
        Gate::Chat,
        move |db, ctx, owner| {
            let account = ctx.caller.account_id;
            let app = query
                .app
                .ok_or_else(|| ApiError::invalid("invalid_app", "Choose an app"))?;
            let mode = mode_of(query.mode.as_deref())?;
            if !may_chat(&context, db, account, owner, &app, mode)? {
                return Err(ApiError::forbidden());
            }
            let mut data = Vec::new();
            for row in store::conversations(db, account, &app, mode)? {
                if mode == Mode::Design
                    || policy::connection_open(db, row.connection_id, account, owner)?
                {
                    data.push(conversation_json(&registry, &row));
                } else {
                    // Only enough to find and delete it.
                    data.push(
                        json!({"id": row.id, "updatedAt": row.updated_at, "available": false}),
                    );
                }
            }
            Ok(Json(
                json!({"data": data, "retentionDays": store::retention_days(db)?}),
            ))
        },
    )
    .await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NewConversation {
    app: String,
    connection_id: i64,
    mode: Option<String>,
}

async fn create_conversation(
    State(state): State<AppState>,
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
    via: Option<Extension<SessionVia>>,
    body: Result<Json<NewConversation>, JsonRejection>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    // A command-line connection is usable only after a readiness check, also right after a start.
    warm_cli(&state).await;
    let context = state.clone();
    let registry = runs::store_for(&state.instance.state_dir);
    let value = work(
        &state,
        ctx(caller, session, via),
        "ai.chat.create",
        Gate::Chat,
        move |db, ctx, owner| {
            let account = ctx.caller.account_id;
            let input = parse(body)?;
            let mode = mode_of(input.mode.as_deref())?;
            if !may_chat(&context, db, account, owner, &input.app, mode)? {
                return Err(ApiError::forbidden());
            }
            let row = visible_row(db, input.connection_id, account, owner)?;
            if reserved(db, &row, account)? || !usable(&context, db, &row)?.0 {
                return Err(unavailable());
            }
            let id = store::insert_conversation(db, account, &input.app, mode, row.id)?;
            access::record_audit(
                db,
                Some(account),
                ActorVia::Ai,
                &input.app,
                "ai.chat.create",
                "success",
            )?;
            let saved = store::conversation(db, id)?.ok_or_else(ApiError::internal)?;
            Ok(conversation_json(&registry, &saved))
        },
    )
    .await?;
    Ok((StatusCode::CREATED, Json(value)))
}

/// The conversation's own messages. Tool results show their name and outcome only.
fn message_json(row: &MessageRow) -> Value {
    let content = match row.role.as_str() {
        "tool" => {
            let mut content = json!({
                "name": row.content["name"],
                "ok": row.content["ok"],
                "summary": row.content["summary"],
            });
            for key in ["proposalId", "recordProposalId"] {
                if let Some(id) = row.content[key].as_i64() {
                    content[key] = json!(id);
                }
            }
            content
        }
        _ => json!({"text": row.content["text"]}),
    };
    json!({"id": row.id, "role": row.role, "runId": row.run_id, "content": content, "createdAt": row.created_at})
}

async fn get_conversation(
    State(state): State<AppState>,
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
    via: Option<Extension<SessionVia>>,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let registry = runs::store_for(&state.instance.state_dir);
    let context = state.clone();
    work(
        &state,
        ctx(caller, session, via),
        "ai.chat.read",
        Gate::Chat,
        move |db, ctx, _| {
            let binding = ctx.binding.as_ref().ok_or_else(ApiError::unauthenticated)?;
            let row = policy::authorize(&context, db, ctx.caller.account_id, binding, id)?;
            let mut value = conversation_json(&registry, &row);
            let (rows, truncated) = store::recent_messages(db, id, MESSAGE_LIMIT)?;
            value["messages"] = json!(rows.iter().map(message_json).collect::<Vec<_>>());
            value["truncated"] = json!(truncated);
            Ok(Json(value))
        },
    )
    .await
}

/// The session of a chat request. Every chat request that names a conversation or run needs it.
fn binding_of(session: Option<Extension<SessionBinding>>) -> ApiResult<SessionBinding> {
    session
        .map(|value| value.0)
        .ok_or_else(ApiError::unauthenticated)
}

/// The run a request names, after its conversation passes `policy::authorize`. A live run
/// belongs to its account; a stored one is found by its row.
struct Found {
    live: Option<Arc<Live>>,
    row: Option<store::RunRow>,
}

fn run_of(
    state: &AppState,
    db: &Connection,
    binding: &SessionBinding,
    account: i64,
    id: i64,
) -> ApiResult<Found> {
    if let Some(live) = runs::store_for(&state.instance.state_dir).find(id) {
        if live.scope.account != account {
            return Err(ApiError::not_found());
        }
        policy::authorize(state, db, account, binding, live.scope.conversation)?;
        return Ok(Found {
            live: Some(live),
            row: None,
        });
    }
    let row = store::run_row(db, id)?
        .filter(|row| row.account_id == account)
        .ok_or_else(ApiError::not_found)?;
    policy::authorize(state, db, account, binding, row.conversation_id)?;
    Ok(Found {
        live: None,
        row: Some(row),
    })
}

async fn found(
    state: &AppState,
    binding: &SessionBinding,
    account: i64,
    id: i64,
) -> ApiResult<Found> {
    let context = state.clone();
    let binding = binding.clone();
    state
        .db(move |db| run_of(&context, db, &binding, account, id))
        .await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NewMessage {
    text: String,
}

async fn delete_conversation(
    State(state): State<AppState>,
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    ready(&state).await?;
    let account = caller.account_id;
    admit(&state, caller, "ai.chat.delete").await?;
    let binding = binding_of(session)?;
    let registry = runs::store_for(&state.instance.state_dir);
    let mut waited = Duration::ZERO;
    loop {
        // The check and the delete share one transaction, which run admission also waits for.
        let context = state.clone();
        let (shared, bound) = (registry.clone(), binding.clone());
        let active = state
            .db(move |db| {
                let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
                let row = policy::authorize_delete(&context, &tx, account, &bound, id)?;
                if let Some(live) = shared.for_conversation(id) {
                    return Ok(Some(live));
                }
                store::delete_conversation(&tx, id)?;
                access::record_audit(
                    &tx,
                    Some(account),
                    ActorVia::Ai,
                    &row.app,
                    "ai.chat.delete",
                    "success",
                )?;
                tx.commit()?;
                Ok(None)
            })
            .await?;
        let Some(live) = active else {
            return Ok(Json(json!({"ok": true})));
        };
        live.request_end(End::because("stopped_by_user"));
        if waited >= Duration::from_secs(5) {
            return Err(ApiError::conflict(
                "busy",
                "The run is still stopping. Try again in a moment",
            ));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        waited += Duration::from_millis(100);
    }
}

async fn send_message(
    State(state): State<AppState>,
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
    via: Option<Extension<SessionVia>>,
    Path(id): Path<i64>,
    body: Result<Json<NewMessage>, JsonRejection>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let account = caller.account_id;
    let bound = session.clone();
    let input = work(
        &state,
        ctx(caller, session, via),
        "ai.run.start",
        Gate::Chat,
        move |_, _, _| parse(body),
    )
    .await?;
    let binding = binding_of(bound)?;
    warm_cli(&state).await;
    // Admission and the driver run in one task, so a request that goes away cannot leave a run
    // without its driver.
    let admit = state.clone();
    let handle = tokio::spawn(async move {
        let shared = admit.clone();
        let start = admit
            .db(move |db| {
                let result = harness::begin(&shared, db, account, id, &binding, &input.text);
                if let Err(error) = &result
                    && !error.status.is_server_error()
                {
                    access::record_audit(
                        db,
                        Some(account),
                        ActorVia::Ai,
                        "",
                        "ai.run.start",
                        "denied",
                    )?;
                }
                result
            })
            .await?;
        let run_id = start.live.id;
        tokio::spawn(harness::drive(admit, start));
        Ok::<i64, ApiError>(run_id)
    });
    let run_id = handle.await.map_err(|_| ApiError::internal())??;
    Ok((StatusCode::ACCEPTED, Json(json!({"runId": run_id}))))
}

#[derive(Deserialize)]
struct PollQuery {
    after: Option<u64>,
    wait: Option<u64>,
}

async fn poll_run(
    State(state): State<AppState>,
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
    Path(id): Path<i64>,
    Query(query): Query<PollQuery>,
) -> ApiResult<Json<Value>> {
    ready(&state).await?;
    let account = caller.account_id;
    admit(&state, caller, "ai.run.read").await?;
    let binding = binding_of(session)?;
    let after = query.after.unwrap_or(0);
    let wait = Duration::from_secs(query.wait.unwrap_or(0).min(20));
    let first = found(&state, &binding, account, id).await?;
    if let Some(live) = &first.live
        && !live.is_ended()
        && let Some(end) = harness::gate(&state, live).await
    {
        live.request_end(end);
    }
    let deadline = Instant::now() + wait;
    if let Some(live) = &first.live {
        while !live.is_ended() && live.last_seq() <= after && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
    // The rights are read again after the wait, and the snapshot is taken in the same writer
    // operation. A lost right returns nothing.
    let context = state.clone();
    state
        .db(move |db| {
            let current = run_of(&context, db, &binding, account, id)?;
            match current.live {
                Some(live) => {
                    if !live.is_ended()
                        && let Some(end) = harness::check(&context, db, &live)?
                    {
                        live.request_end(end);
                    }
                    let (events, next) = live.snapshot(after, 500);
                    let end = live.end_state();
                    let (input, output) = live.usage();
                    Ok(Json(json!({
                        "id": id,
                        "status": end.map_or("running", |end| end.status),
                        "reason": end.map(|end| end.reason),
                        "events": events,
                        "next": next,
                        "usage": {"inputTokens": input, "outputTokens": output},
                    })))
                }
                None => {
                    let row = current.row.ok_or_else(ApiError::not_found)?;
                    Ok(Json(json!({
                        "id": id, "status": row.status, "reason": row.reason, "events": [], "next": after,
                        "usage": {"inputTokens": row.input_tokens, "outputTokens": row.output_tokens},
                    })))
                }
            }
        })
        .await
}

/// Asks the run to stop and answers at once. The run keeps its slot and shows as running until
/// its driver has ended it.
async fn stop_run(
    State(state): State<AppState>,
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    ready(&state).await?;
    let account = caller.account_id;
    admit(&state, caller, "ai.run.stop").await?;
    let binding = binding_of(session)?;
    let context = state.clone();
    // The rights are checked and the stop is requested in one writer operation.
    state
        .db(move |db| {
            if let Some(live) = run_of(&context, db, &binding, account, id)?.live {
                live.request_end(End::because("stopped_by_user"));
            }
            Ok(())
        })
        .await?;
    Ok(Json(json!({"ok": true})))
}
