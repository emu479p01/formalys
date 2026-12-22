//! AI credential management and metadata tools.
use super::designer;
use crate::{
    access::{self, DesignChange},
    ai::{
        bearer::{self, Bearer},
        tokens::{self, CreateToken},
    },
    auth::{self, Caller, SessionBinding, client_address::ClientAddress},
    http::{
        error::{ApiError, ApiResult},
        state::AppState,
    },
};
use axum::{
    Extension, Json, Router,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use rusqlite::{Connection, TransactionBehavior};
use serde::Deserialize;
use serde_json::{Value, json};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/system/ai-tokens", get(list_tokens).post(create_token))
        .route("/api/system/ai-tokens/{id}/revoke", post(revoke_token))
        .route("/api/v1/ai/capabilities", get(capabilities))
        .route("/api/v1/ai/schemas/artifact", get(artifact_schema))
        .route("/api/v1/ai/schemas/change-set", get(change_set_schema))
        .route("/api/v1/ai/workspace", get(workspace))
}

async fn list_tokens(
    State(state): State<AppState>,
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
) -> ApiResult<Json<Value>> {
    Ok(Json(
        session_work(
            &state,
            caller,
            session,
            "ai.token.list",
            |db, caller, owner| tokens::list(db, caller.account_id, owner),
        )
        .await?,
    ))
}

async fn create_token(
    State(state): State<AppState>,
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
    via: Option<Extension<auth::store::SessionVia>>,
    Json(body): Json<CreateToken>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let context = state.clone();
    let value = session_work(
        &state,
        caller,
        session,
        "ai.token.create",
        move |db, caller, _| {
            auth::fresh_sign_in(caller, auth::request_via(via.as_ref().map(|v| &v.0))?)?;
            let registry = state_registry(&context, db)?;
            tokens::create(db, caller.account_id, body, |app| {
                app != "system"
                    && registry.app(app).is_some()
                    && designer::may_change(
                        &context,
                        db,
                        caller,
                        app,
                        false,
                        DesignChange::ConfirmedPackage,
                    )
            })
        },
    )
    .await?;
    Ok((StatusCode::CREATED, Json(value)))
}

async fn revoke_token(
    State(state): State<AppState>,
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    Ok(Json(
        session_work(
            &state,
            caller,
            session,
            "ai.token.revoke",
            move |db, caller, owner| tokens::revoke(db, caller.account_id, owner, id),
        )
        .await?,
    ))
}

fn state_registry(
    state: &AppState,
    db: &Connection,
) -> ApiResult<std::sync::Arc<crate::meta::Registry>> {
    designer::store(state)
        .ensure_loaded(db)
        .map_err(|_| ApiError::forbidden())
}

async fn session_work<T: Send + 'static>(
    state: &AppState,
    mut caller: Caller,
    session: Option<Extension<SessionBinding>>,
    operation: &'static str,
    work: impl FnOnce(&Connection, &Caller, bool) -> ApiResult<T> + Send + 'static,
) -> ApiResult<T> {
    state
        .db(move |db| {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let result = (|| {
                let owner = tokens::session_owner(&tx, &caller, session.as_ref().map(|s| &s.0))?;
                caller.is_owner = owner;
                if !owner && !access::has_any_customize(&tx, caller.account_id, false) {
                    return Err(ApiError::forbidden());
                }
                work(&tx, &caller, owner)
            })();
            finish(&tx, Some(caller.account_id), operation, &result)?;
            tx.commit()?;
            result
        })
        .await
}

fn finish<T>(
    db: &Connection,
    actor: Option<i64>,
    operation: &str,
    result: &ApiResult<T>,
) -> ApiResult<()> {
    if let Err(err) = result
        && err.status.is_server_error()
    {
        return Err(err.clone());
    }
    tokens::audit(
        db,
        actor,
        operation,
        if result.is_ok() { "success" } else { "denied" },
    )
}

async fn bearer_work<T: Send + 'static>(
    state: &AppState,
    headers: HeaderMap,
    source: ClientAddress,
    scope: Option<&'static str>,
    operation: &'static str,
    work: impl FnOnce(&Connection, &Bearer) -> ApiResult<T> + Send + 'static,
) -> ApiResult<T> {
    let context = state.clone();
    state
        .db(move |db| {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let credential = bearer::lookup(&tx, &headers)?;
            let key = credential.as_ref().map_or_else(
                || format!("ai:source:{}", source.0),
                bearer::Credential::rate_key,
            );
            let actor = credential.as_ref().map(bearer::Credential::actor);
            let mut counted = false;
            let result = (|| {
                if auth::store::source_delay_secs(&tx, &key)? > 0 {
                    return Err(tokens::throttled());
                }
                let token = credential
                    .ok_or_else(ApiError::unauthenticated)?
                    .authorize(&tx, || state_registry(&context, &tx), scope)?;
                if matches!(scope, Some("validate" | "propose")) {
                    auth::store::record_source_failure(&tx, &key)?;
                    counted = true;
                }
                token.mark_used(&tx)?;
                work(&tx, &token)
            })();
            if !counted
                && result
                    .as_ref()
                    .is_err_and(|err| err.status != StatusCode::TOO_MANY_REQUESTS)
            {
                auth::store::record_source_failure(&tx, &key)?;
            }
            finish(&tx, actor, operation, &result)?;
            tx.commit()?;
            result
        })
        .await
}

fn capabilities_for(token: &Bearer) -> Value {
    json!({
        "version": env!("CARGO_PKG_VERSION"),
        "changeSetVersion": 1,
        "scopes": token.scopes,
        "apps": token.apps,
        "apply": false,
        "businessData": false,
        "executableArtifacts": true,
    })
}

async fn capabilities(
    State(state): State<AppState>,
    source: ClientAddress,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    bearer_work(
        &state,
        headers,
        source,
        Some("inspect"),
        "ai.capabilities",
        |_, token| Ok(Json(capabilities_for(token))),
    )
    .await
}

fn schema_for(name: &str) -> Value {
    static SCHEMAS: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| {
        serde_json::from_str(include_str!(
            "../../../tests/parity/reference/inputs/EMU-schema.json"
        ))
        .expect("embedded metadata schemas")
    });
    SCHEMAS[name].clone()
}

async fn artifact_schema(
    State(state): State<AppState>,
    source: ClientAddress,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    bearer_work(
        &state,
        headers,
        source,
        Some("inspect"),
        "ai.artifact_schema",
        |_, _| Ok(Json(schema_for("metadataArtifactSchema"))),
    )
    .await
}

async fn change_set_schema(
    State(state): State<AppState>,
    source: ClientAddress,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    bearer_work(
        &state,
        headers,
        source,
        Some("inspect"),
        "ai.change_set_schema",
        |_, _| Ok(Json(schema_for("metadataChangeSetSchema"))),
    )
    .await
}

#[derive(Default, Deserialize)]
struct WorkspaceQuery {
    app: Option<String>,
    model: Option<String>,
    kind: Option<String>,
    cursor: Option<String>,
    limit: Option<String>,
}

fn workspace_for(
    state: &AppState,
    db: &Connection,
    token: &Bearer,
    query: WorkspaceQuery,
) -> ApiResult<Value> {
    if query
        .app
        .as_ref()
        .is_some_and(|app| !token.apps.contains(app))
    {
        return Err(ApiError::forbidden());
    }
    let stored = designer::store(state).load(db)?;
    let in_scope = |artifact: &Value| token.apps.contains(&designer::artifact_app(artifact));
    let revision = crate::meta::scoped_revision(&stored, &in_scope);
    let artifacts: Vec<_> = stored
        .iter()
        .filter(|artifact| {
            in_scope(artifact)
                && query
                    .app
                    .as_ref()
                    .is_none_or(|app| *app == designer::artifact_app(artifact))
                && query
                    .model
                    .as_deref()
                    .is_none_or(|model| artifact["model"].as_str() == Some(model))
                && query
                    .kind
                    .as_deref()
                    .is_none_or(|kind| artifact["kind"].as_str() == Some(kind))
        })
        .collect();
    let cursor = query
        .cursor
        .as_deref()
        .and_then(|raw| raw.parse::<usize>().ok())
        .unwrap_or(0);
    let limit = query
        .limit
        .as_deref()
        .and_then(|raw| raw.parse::<usize>().ok())
        .unwrap_or(100)
        .clamp(1, 500);
    let total = artifacts.len();
    let next = cursor.saturating_add(limit);
    Ok(json!({
        "revision": revision,
        "artifacts": artifacts.into_iter().skip(cursor).take(limit).map(designer::safe_artifact).collect::<Vec<_>>(),
        "nextCursor": (next < total).then(|| next.to_string()),
        "total": total,
    }))
}

async fn workspace(
    State(state): State<AppState>,
    source: ClientAddress,
    headers: HeaderMap,
    Query(query): Query<WorkspaceQuery>,
) -> ApiResult<Json<Value>> {
    let context = state.clone();
    bearer_work(
        &state,
        headers,
        source,
        Some("inspect"),
        "ai.workspace",
        move |db, token| workspace_for(&context, db, token, query).map(Json),
    )
    .await
}
