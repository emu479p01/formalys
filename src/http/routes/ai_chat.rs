//! Chat routes: connections, settings, conversations and runs. Handlers stay thin; the rules
//! live in `ai::chat`. Every write runs in one transaction that re-reads the caller's rights.
use crate::{
    access::{self, ActorVia},
    ai::{
        chat::{
            self, harness, runs,
            store::{self, ConnectionRow, ConversationRow, MessageRow},
        },
        tokens,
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
use std::time::{Duration, Instant};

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

/// Runs `body` in an immediate transaction. Refusals are audited; server errors roll back.
async fn work<T: Send + 'static>(
    state: &AppState,
    ctx: Ctx,
    operation: &'static str,
    body: impl FnOnce(&Connection, &Ctx, bool) -> ApiResult<T> + Send + 'static,
) -> ApiResult<T> {
    state
        .db(move |db| {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let result = (|| {
                let owner = tokens::session_owner(&tx, &ctx.caller, ctx.binding.as_ref())?;
                if !owner && !access::has_any_customize(&tx, ctx.caller.account_id, false) {
                    return Err(ApiError::forbidden());
                }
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
            result
        })
        .await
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

/// Organization connections, and personal ones of the caller. CLI ones are the owner's.
fn visible(row: &ConnectionRow, account: i64, owner: bool) -> bool {
    match row.account_id {
        None => (owner || row.enabled) && (owner || !row.is_cli()),
        Some(author) => author == account,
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
    let (usable, reason) = usable(state, db, row)?;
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
    let context = state.clone();
    work(
        &state,
        ctx(caller, session, via),
        "ai.connection.list",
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
) -> ApiResult<bool> {
    let previous_provider = row.provider.clone();
    let previous_base = row.base_url.clone();
    if let Some(provider) = &input.provider {
        row.provider = provider_of(provider)?.to_string();
    }
    let cli = row.is_cli();
    let needs_owner = cli || row.provider == "openai_compatible" || row.is_organization();
    if needs_owner && !owner {
        return Err(ApiError::forbidden());
    }
    if !row.is_organization() && !matches!(row.provider.as_str(), "anthropic" | "openai") {
        return Err(invalid_connection());
    }
    if let Some(name) = &input.name {
        row.name = short_text(name, 80)?;
    }
    if let Some(model) = &input.model {
        row.model = short_text(model, 120)?;
    }
    row.daily_tokens_person = limit(
        input.daily_tokens_person,
        row.daily_tokens_person,
        100_000_000,
    )?;
    row.daily_tokens_total = limit(
        input.daily_tokens_total,
        row.daily_tokens_total,
        100_000_000,
    )?;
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
    let changed = row.provider != previous_provider || row.base_url != previous_base;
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
    Ok(changed)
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

async fn create_connection(
    State(state): State<AppState>,
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
    via: Option<Extension<SessionVia>>,
    body: Result<Json<ConnectionInput>, JsonRejection>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let input = parse(body)?;
    let context = state.clone();
    let value = work(
        &state,
        ctx(caller, session, via),
        "ai.connection.create",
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
    let context = state.clone();
    let (value, stopped) = work(
        &state,
        ctx(caller, session, via),
        "ai.connection.update",
        move |db, ctx, owner| {
            let account = ctx.caller.account_id;
            let mut row = store::connection(db, id)?
                .filter(|row| visible(row, account, owner))
                .ok_or_else(ApiError::not_found)?;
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
            let previous_base = row.base_url.clone();
            let base_changes = input.base_url.as_deref().is_some_and(|raw| {
                let next = if raw.trim().is_empty() {
                    None
                } else {
                    Some(raw.trim_end_matches('/'))
                };
                next != previous_base.as_deref()
            });
            if base_changes && row.secret_enc.is_some() && input.secret.is_none() {
                return Err(ApiError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "secret_required",
                    "Enter the API key with the new address",
                ));
            }
            let changed = apply(&context, db, ctx, owner, &mut row, &input)?;
            if changed {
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
            let stopped = !saved.enabled;
            Ok((
                connection_json(&context, db, &saved, account, owner)?,
                stopped,
            ))
        },
    )
    .await?;
    if stopped {
        stop_runs(&state, id, "connection_disabled").await;
    }
    Ok(Json(value))
}

async fn stop_runs(state: &AppState, connection: i64, reason: &'static str) {
    let registry = runs::store_for(&state.instance.state_dir);
    for live in registry.for_connection(connection) {
        harness::finish(state, &live, runs::End::because(reason)).await;
    }
}

async fn delete_connection(
    State(state): State<AppState>,
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
    via: Option<Extension<SessionVia>>,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    work(
        &state,
        ctx(caller, session, via),
        "ai.connection.delete",
        move |db, ctx, owner| {
            let account = ctx.caller.account_id;
            let row = store::connection(db, id)?
                .filter(|row| visible(row, account, owner))
                .ok_or_else(ApiError::not_found)?;
            fresh_for(Some(&row), ctx)?;
            if row.is_organization() && !owner {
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
            Ok(())
        },
    )
    .await?;
    stop_runs(&state, id, "connection_disabled").await;
    Ok(Json(json!({"ok": true})))
}

async fn test_connection(
    State(state): State<AppState>,
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
    via: Option<Extension<SessionVia>>,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let directory = state.instance.state_dir.clone();
    let (row, secret, account) = work(
        &state,
        ctx(caller, session, via),
        "ai.connection.test",
        move |db, ctx, owner| {
            let account = ctx.caller.account_id;
            let row = store::connection(db, id)?
                .filter(|row| visible(row, account, owner))
                .ok_or_else(ApiError::not_found)?;
            if row.is_organization() && !owner {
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
    if !runs::store_for(&state.instance.state_dir).test_allowed(id) {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "throttled",
            "Try again in a few seconds",
        ));
    }
    let directory = state.instance.state_dir.clone();
    let outcome = tokio::task::spawn_blocking(move || harness::probe(&directory, &row, secret))
        .await
        .map_err(|_| ApiError::internal())?;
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
}

async fn accept_consent(
    State(state): State<AppState>,
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
    via: Option<Extension<SessionVia>>,
    Path(id): Path<i64>,
    body: Result<Json<Value>, JsonRejection>,
) -> ApiResult<Json<Value>> {
    let accept = parse(body)?["accept"].as_bool() == Some(true);
    if !accept {
        return Err(ApiError::invalid(
            "invalid_consent",
            "Accept the data notice to continue",
        ));
    }
    work(
        &state,
        ctx(caller, session, via),
        "ai.consent",
        move |db, ctx, owner| {
            let account = ctx.caller.account_id;
            let row = store::connection(db, id)?
                .filter(|row| visible(row, account, owner))
                .ok_or_else(ApiError::not_found)?;
            if !row.enabled {
                return Err(unavailable());
            }
            store::accept(db, account, id)?;
            access::record_audit(db, Some(account), ActorVia::Ai, "", "ai.consent", "success")?;
            Ok(Json(json!({"ok": true})))
        },
    )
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

async fn cli_status(
    State(state): State<AppState>,
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
    via: Option<Extension<SessionVia>>,
) -> ApiResult<Json<Value>> {
    let directory = state.instance.state_dir.clone();
    work(
        &state,
        ctx(caller, session, via),
        "ai.cli.status",
        move |_, _, owner| {
            if !owner {
                return Err(ApiError::forbidden());
            }
            Ok(Json(chat::cli::status(&chat::connector::CliConfig {
                home: directory.join("ai-cli"),
            })))
        },
    )
    .await
}

fn conversation_json(db_runs: &runs::Runs, row: &ConversationRow) -> Value {
    json!({
        "id": row.id,
        "app": row.app,
        "title": row.title,
        "connectionId": row.connection_id,
        "updatedAt": row.updated_at,
        "activeRunId": db_runs.for_conversation(row.id).map(|live| live.id),
    })
}

#[derive(Deserialize)]
struct AppQuery {
    app: Option<String>,
}

async fn list_conversations(
    State(state): State<AppState>,
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
    via: Option<Extension<SessionVia>>,
    Query(query): Query<AppQuery>,
) -> ApiResult<Json<Value>> {
    let app = query
        .app
        .ok_or_else(|| ApiError::invalid("invalid_app", "Choose an app"))?;
    let registry = runs::store_for(&state.instance.state_dir);
    work(
        &state,
        ctx(caller, session, via),
        "ai.chat.list",
        move |db, ctx, owner| {
            let account = ctx.caller.account_id;
            if !access::app_grant(db, account, &app, owner).customize {
                return Err(ApiError::forbidden());
            }
            let data: Vec<Value> = store::conversations(db, account, &app)?
                .iter()
                .map(|row| conversation_json(&registry, row))
                .collect();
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
}

async fn create_conversation(
    State(state): State<AppState>,
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
    via: Option<Extension<SessionVia>>,
    body: Result<Json<NewConversation>, JsonRejection>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let input = parse(body)?;
    let context = state.clone();
    let registry = runs::store_for(&state.instance.state_dir);
    let value = work(
        &state,
        ctx(caller, session, via),
        "ai.chat.create",
        move |db, ctx, owner| {
            let account = ctx.caller.account_id;
            crate::ai::proposals::enabled(&context).map_err(|_| ApiError::forbidden())?;
            if !tools::app_exists(&context, db, &input.app)
                || !access::app_grant(db, account, &input.app, owner).customize
            {
                return Err(ApiError::forbidden());
            }
            let row = store::connection(db, input.connection_id)?
                .filter(|row| visible(row, account, owner))
                .ok_or_else(ApiError::not_found)?;
            if !usable(&context, db, &row)?.0 {
                return Err(unavailable());
            }
            if registry.purge_due() {
                store::purge(db, now())?;
            }
            let id = store::insert_conversation(db, account, &input.app, row.id)?;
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
            if let Some(id) = row.content["proposalId"].as_i64() {
                content["proposalId"] = json!(id);
            }
            content
        }
        _ => json!({"text": row.content["text"]}),
    };
    json!({"id": row.id, "role": row.role, "runId": row.run_id, "content": content, "createdAt": row.created_at})
}

/// The conversation, only for its author and while the caller can still customize its app.
fn own_conversation(
    db: &Connection,
    account: i64,
    owner: bool,
    id: i64,
) -> ApiResult<ConversationRow> {
    store::conversation(db, id)?
        .filter(|row| {
            row.account_id == account && access::app_grant(db, account, &row.app, owner).customize
        })
        .ok_or_else(ApiError::not_found)
}

async fn get_conversation(
    State(state): State<AppState>,
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
    via: Option<Extension<SessionVia>>,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let registry = runs::store_for(&state.instance.state_dir);
    work(
        &state,
        ctx(caller, session, via),
        "ai.chat.read",
        move |db, ctx, owner| {
            let row = own_conversation(db, ctx.caller.account_id, owner, id)?;
            let mut value = conversation_json(&registry, &row);
            let messages: Vec<Value> = store::messages(db, id)?.iter().map(message_json).collect();
            value["messages"] = json!(messages);
            Ok(Json(value))
        },
    )
    .await
}

async fn delete_conversation(
    State(state): State<AppState>,
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
    via: Option<Extension<SessionVia>>,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let account = caller.account_id;
    let author_check = work(
        &state,
        ctx(caller, session, via),
        "ai.chat.delete",
        move |db, _, _| {
            store::conversation(db, id)?
                .filter(|row| row.account_id == account)
                .ok_or_else(ApiError::not_found)?;
            Ok(())
        },
    )
    .await;
    author_check?;
    let registry = runs::store_for(&state.instance.state_dir);
    if let Some(live) = registry.for_conversation(id) {
        harness::finish(&state, &live, runs::End::because("stopped_by_user")).await;
    }
    state
        .db(move |db| {
            let app = store::conversation(db, id)?.map(|row| row.app);
            store::delete_conversation(db, id)?;
            access::record_audit(
                db,
                Some(account),
                ActorVia::Ai,
                app.as_deref().unwrap_or(""),
                "ai.chat.delete",
                "success",
            )?;
            Ok(Json(json!({"ok": true})))
        })
        .await
}

#[derive(Deserialize)]
struct NewMessage {
    text: String,
}

async fn send_message(
    State(state): State<AppState>,
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
    Path(id): Path<i64>,
    body: Result<Json<NewMessage>, JsonRejection>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let input = parse(body)?;
    let account = caller.account_id;
    let binding = session
        .map(|value| value.0)
        .ok_or_else(ApiError::unauthenticated)?;
    let context = state.clone();
    let start = state
        .db(move |db| {
            let result = harness::begin(&context, db, account, id, &binding, &input.text);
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
    tokio::spawn(harness::drive(state.clone(), start));
    Ok((StatusCode::ACCEPTED, Json(json!({"runId": run_id}))))
}

#[derive(Deserialize)]
struct PollQuery {
    after: Option<u64>,
    wait: Option<u64>,
}

/// The run belongs to the caller, or it is not there.
async fn owned_run(
    state: &AppState,
    account: i64,
    id: i64,
) -> ApiResult<Option<std::sync::Arc<runs::Live>>> {
    if let Some(live) = runs::store_for(&state.instance.state_dir).find(id) {
        return if live.scope.account == account {
            Ok(Some(live))
        } else {
            Err(ApiError::not_found())
        };
    }
    let row = state.db(move |db| store::run_row(db, id)).await?;
    match row {
        Some(row) if row.account_id == account => Ok(None),
        _ => Err(ApiError::not_found()),
    }
}

async fn poll_run(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<i64>,
    Query(query): Query<PollQuery>,
) -> ApiResult<Json<Value>> {
    let after = query.after.unwrap_or(0);
    let wait = Duration::from_secs(query.wait.unwrap_or(0).min(20));
    let Some(live) = owned_run(&state, caller.account_id, id).await? else {
        let row = state
            .db(move |db| store::run_row(db, id))
            .await?
            .ok_or_else(ApiError::not_found)?;
        return Ok(Json(json!({
            "id": id, "status": row.status, "reason": row.reason, "events": [], "next": after,
            "usage": {"inputTokens": row.input_tokens, "outputTokens": row.output_tokens},
        })));
    };
    if !live.is_ended()
        && let Some(end) = harness::gate(&state, &live).await
    {
        harness::finish(&state, &live, end).await;
    }
    let deadline = Instant::now() + wait;
    while !live.is_ended() && live.last_seq() <= after && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    if !live.is_ended()
        && let Some(end) = harness::gate(&state, &live).await
    {
        harness::finish(&state, &live, end).await;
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

async fn stop_run(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    if let Some(live) = owned_run(&state, caller.account_id, id).await? {
        harness::finish(&state, &live, runs::End::because("stopped_by_user")).await;
    }
    Ok(Json(json!({"ok": true})))
}
