use crate::js::{ready, worker::Budget};
use crate::{
    auth::{Caller, SessionBinding},
    data::{
        live_registry,
        secrets::{self, GrantError},
    },
    http::{
        error::{ApiError, ApiResult},
        state::AppState,
    },
    js::action::{Action, Credential, Prepared},
};
use axum::{
    Extension, Json, Router,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};

/// Shown with every grant so the Master Admin knows what the permission reaches.
const SECRET_NOTE: &str = "Function extensions run as part of this function and share its permission. \
Clear values never appear in results, errors or logs, and each use is audited without the value. \
This is a safety net, not a guarantee: a function can still transform a value, send it out or copy it into an open field.";

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/action/{name}", post(invoke).get(describe))
        .route(
            "/api/system/functions/{name}/secret-fields",
            get(list_secret_fields).post(grant_secret_field),
        )
        .route(
            "/api/system/functions/{name}/secret-fields/{table}/{field}",
            delete(revoke_secret_field),
        )
}

#[derive(Deserialize)]
struct GrantBody {
    table: String,
    field: String,
}

async fn list_secret_fields(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> ApiResult<Json<Value>> {
    let state_dir = state.instance.state_dir.clone();
    state
        .db(move |db| {
            let registry = live_registry(&state_dir, db).map_err(|_| ApiError::internal())?;
            if registry.function(&name).is_none() {
                return Err(ApiError::not_found());
            }
            let items = secrets::list_grants(db, &name).map_err(|_| ApiError::internal())?;
            let items: Vec<Value> = items
                .into_iter()
                .map(|(table, field, granted_at)| {
                    json!({"table": table, "field": field, "grantedAt": granted_at})
                })
                .collect();
            Ok(Json(json!({"items": items, "note": SECRET_NOTE})))
        })
        .await
}

async fn grant_secret_field(
    State(state): State<AppState>,
    caller: Caller,
    Path(name): Path<String>,
    Json(body): Json<GrantBody>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let state_dir = state.instance.state_dir.clone();
    state
        .db(move |db| {
            let registry = live_registry(&state_dir, db).map_err(|_| ApiError::internal())?;
            secrets::check_grant(&registry, &name, &body.table, &body.field).map_err(|error| {
                match error {
                    GrantError::UnknownFunction => ApiError::not_found(),
                    GrantError::UnknownField => {
                        ApiError::invalid("invalid_secret_field", "Unknown table or field")
                    }
                    GrantError::NotEncrypted => {
                        ApiError::invalid("invalid_secret_field", "Field is not encrypted")
                    }
                }
            })?;
            let created =
                secrets::store_grant(db, caller.account_id, &name, &body.table, &body.field)
                    .map_err(|_| ApiError::internal())?;
            let app = registry
                .table(&body.table)
                .and_then(|table| table.app.clone())
                .unwrap_or_default();
            secrets::audit_change(
                db,
                caller.account_id,
                &app,
                &format!("function.secret.grant:{name}:{}.{}", body.table, body.field),
            )
            .map_err(|_| ApiError::internal())?;
            let status = if created {
                StatusCode::CREATED
            } else {
                StatusCode::OK
            };
            Ok((
                status,
                Json(json!({
                    "function": name,
                    "table": body.table,
                    "field": body.field,
                    "note": SECRET_NOTE,
                })),
            ))
        })
        .await
}

async fn revoke_secret_field(
    State(state): State<AppState>,
    caller: Caller,
    Path((name, table, field)): Path<(String, String, String)>,
) -> ApiResult<Json<Value>> {
    let state_dir = state.instance.state_dir.clone();
    state
        .db(move |db| {
            let registry = live_registry(&state_dir, db).map_err(|_| ApiError::internal())?;
            let removed = secrets::remove_grant(db, &name, &table, &field)
                .map_err(|_| ApiError::internal())?;
            if !removed {
                return Err(ApiError::not_found());
            }
            let app = registry
                .table(&table)
                .and_then(|meta| meta.app.clone())
                .unwrap_or_default();
            secrets::audit_change(
                db,
                caller.account_id,
                &app,
                &format!("function.secret.revoke:{name}:{table}.{field}"),
            )
            .map_err(|_| ApiError::internal())?;
            Ok(Json(json!({"ok": true})))
        })
        .await
}

async fn describe(
    State(state): State<AppState>,
    caller: Caller,
    Path(name): Path<String>,
    session: Option<Extension<SessionBinding>>,
) -> ApiResult<Json<Value>> {
    let Extension(session) = session.ok_or_else(ApiError::not_found)?;
    let action = Action {
        caller,
        credential: Credential::Session(session),
        name,
        args: Value::Null,
        state_dir: state.instance.state_dir.clone(),
        environment: state.instance.environment,
        repeat: None,
    };
    state.db(move |db| action.describe(db)).await.map(Json)
}

async fn invoke(
    State(state): State<AppState>,
    caller: Caller,
    Path(name): Path<String>,
    session: Option<Extension<SessionBinding>>,
    body: Option<Json<Value>>,
) -> ApiResult<Response> {
    let Extension(session) = session.ok_or_else(ApiError::not_found)?;
    let action = Action {
        caller,
        credential: Credential::Session(session),
        name,
        args: body.map_or_else(|| json!({}), |Json(value)| value),
        state_dir: state.instance.state_dir.clone(),
        environment: state.instance.environment,
        repeat: None,
    };
    execute(&state, action).await
}

/// Runs an authorized or refused call to its end.
pub(crate) async fn execute(state: &AppState, action: Action) -> ApiResult<Response> {
    let needs = action.needs_worker();
    let prepared = ready::db(state, Budget::Transaction, needs, move |db, ready| {
        action.prepare(db, ready)
    })
    .await?;
    match prepared {
        Prepared::Completed(response) => Ok(response),
        Prepared::Async(action) => tokio::task::spawn_blocking(move || action.invoke())
            .await
            .map_err(|_| ApiError::internal())?
            .map(|value| Json(value).into_response()),
    }
}
