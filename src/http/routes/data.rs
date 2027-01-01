//! Generic record, lookup, draft and saved-filter routes.
use crate::access::{ActorVia, Environment, PolicyGrants};
use crate::auth::Caller;
use crate::data::{DataError, DataOp, DataPolicy, Engine, open_crypto};
use crate::http::error::{ApiError, ApiResult};
use crate::http::state::AppState;
use crate::js::ready::{self, WriteOp};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};
use std::collections::HashMap;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/data/{table}/drafts", post(create_draft))
        .route("/api/data/{table}/drafts/{token}/save", post(save_draft))
        .route(
            "/api/data/{table}/filters",
            get(list_filters).post(save_filter),
        )
        .route("/api/data/{table}", get(list_records).post(create_record))
        .route(
            "/api/data/{table}/{id}",
            get(get_record).patch(update_record).delete(delete_record),
        )
}

pub(crate) fn map_error(error: DataError) -> ApiError {
    match error {
        DataError::Forbidden => ApiError::not_found(),
        DataError::NotFound => ApiError::not_found(),
        DataError::Conflict(message) => ApiError::conflict("conflict", message),
        DataError::Invalid(message) => {
            ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "invalid", message)
        }
        DataError::BadRequest(message) => ApiError::invalid("invalid", message),
        DataError::Internal => ApiError::internal(),
        DataError::License(message) => {
            ApiError::new(StatusCode::FORBIDDEN, "APP_LICENSE_READ_ONLY", message)
        }
        DataError::Key(message) => {
            ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "unavailable", message)
        }
    }
}

pub(crate) fn policy<'a>(
    db: &rusqlite::Connection,
    state: &'a AppState,
    caller: &'a Caller,
    grants: &'a PolicyGrants<'a>,
) -> Result<DataPolicy<'a>, DataError> {
    Ok(DataPolicy {
        environment: state.instance.environment,
        owner: caller.is_owner
            && crate::access::account_enabled(db, caller.account_id)
            && crate::auth::store::is_owner(db, caller.account_id)
                .map_err(|_| DataError::Internal)?,
        account_id: caller.account_id,
        email: &caller.email,
        via: ActorVia::Session,
        grants,
    })
}

async fn list_records(
    State(state): State<AppState>,
    caller: Caller,
    Path(table): Path<String>,
    Query(params): Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let db_state = state.clone();
    state
        .db(move |db| {
            crate::data::tx::in_transaction(db, |conn| {
                let registry = crate::data::live_registry(&db_state.instance.state_dir, conn)
                    .map_err(|_| DataError::Internal)?;
                let crypto = open_crypto(&db_state.instance.state_dir, conn)?;
                let grants = PolicyGrants {
                    registry: registry.as_ref(),
                };
                let policy = policy(conn, &db_state, &caller, &grants)?;
                let engine = Engine::new(conn, &registry, &policy, &crypto);
                engine.list_response(&table, &params).map(Json)
            })
            .map_err(map_error)
        })
        .await
}

async fn get_record(
    State(state): State<AppState>,
    caller: Caller,
    Path((table, id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    with_engine(state, caller, move |engine| {
        let id = engine.route_id(&table, DataOp::Read, &id)?;
        let record = engine.get(&table, id)?;
        Ok(Json(Value::Object(record)))
    })
    .await
}

async fn create_record(
    State(state): State<AppState>,
    caller: Caller,
    Path(table): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let db_state = state.clone();
    let writes = ready::writes(&table, WriteOp::Create, Some(&body));
    ready::write(&state, &caller.clone(), writes, move |db, ready| {
        crate::data::tx::in_transaction(db, |conn| {
            let registry = crate::data::live_registry(&db_state.instance.state_dir, conn)
                .map_err(|_| DataError::Internal)?;
            let crypto = open_crypto(&db_state.instance.state_dir, conn)?;
            let grants = PolicyGrants {
                registry: registry.as_ref(),
            };
            let policy = policy(conn, &db_state, &caller, &grants)?;
            let mut engine = Engine::new(conn, &registry, &policy, &crypto);
            engine.script_hooks.give(ready);
            engine.create(&table, &body)
        })
        .map(|record| (StatusCode::CREATED, Json(Value::Object(record))))
        .map_err(map_error)
    })
    .await
}

async fn update_record(
    State(state): State<AppState>,
    caller: Caller,
    Path((table, id)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let db_state = state.clone();
    let writes = ready::writes(&table, WriteOp::Update, Some(&body));
    ready::write(&state, &caller.clone(), writes, move |db, ready| {
        crate::data::tx::in_transaction(db, |conn| {
            let registry = crate::data::live_registry(&db_state.instance.state_dir, conn)
                .map_err(|_| DataError::Internal)?;
            let crypto = open_crypto(&db_state.instance.state_dir, conn)?;
            let grants = PolicyGrants {
                registry: registry.as_ref(),
            };
            let policy = policy(conn, &db_state, &caller, &grants)?;
            let mut engine = Engine::new(conn, &registry, &policy, &crypto);
            engine.script_hooks.give(ready);
            let id = engine.route_id(&table, DataOp::Update, &id)?;
            engine.update(&table, id, &body)
        })
        .map(|record| Json(Value::Object(record)))
        .map_err(map_error)
    })
    .await
}

async fn delete_record(
    State(state): State<AppState>,
    caller: Caller,
    Path((table, id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let db_state = state.clone();
    let writes = ready::writes(&table, WriteOp::Delete, None);
    ready::write(&state, &caller.clone(), writes, move |db, ready| {
        crate::data::tx::in_transaction(db, |conn| {
            let registry = crate::data::live_registry(&db_state.instance.state_dir, conn)
                .map_err(|_| DataError::Internal)?;
            let crypto = open_crypto(&db_state.instance.state_dir, conn)?;
            let grants = PolicyGrants {
                registry: registry.as_ref(),
            };
            let policy = policy(conn, &db_state, &caller, &grants)?;
            let mut engine = Engine::new(conn, &registry, &policy, &crypto);
            engine.script_hooks.give(ready);
            let id = engine.route_id(&table, DataOp::Delete, &id)?;
            engine.delete(&table, id)
        })
        .map(|_| Json(json!({ "ok": true })))
        .map_err(map_error)
    })
    .await
}

async fn create_draft(
    State(state): State<AppState>,
    caller: Caller,
    Path(table): Path<String>,
    body: Option<Json<Value>>,
) -> ApiResult<Json<Value>> {
    let body = body.map(|Json(value)| value).unwrap_or(json!({}));
    let db_state = state.clone();
    let writes = ready::writes(&table, WriteOp::Draft, None);
    ready::write(&state, &caller.clone(), writes, move |db, ready| {
        crate::data::tx::in_transaction(db, |conn| {
            let registry = crate::data::live_registry(&db_state.instance.state_dir, conn)
                .map_err(|_| DataError::Internal)?;
            let crypto = open_crypto(&db_state.instance.state_dir, conn)?;
            let grants = PolicyGrants {
                registry: registry.as_ref(),
            };
            let policy = policy(conn, &db_state, &caller, &grants)?;
            let mut engine = Engine::new(conn, &registry, &policy, &crypto);
            engine.script_hooks.give(ready);
            engine.create_draft(&table, &body)
        })
        .map(Json)
        .map_err(map_error)
    })
    .await
}

async fn save_draft(
    State(state): State<AppState>,
    caller: Caller,
    Path((table, token)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let db_state = state.clone();
    let writes = ready::writes(&table, WriteOp::Create, Some(&body));
    ready::write(&state, &caller.clone(), writes, move |db, ready| {
        crate::data::tx::in_transaction(db, |conn| {
            let registry = crate::data::live_registry(&db_state.instance.state_dir, conn)
                .map_err(|_| DataError::Internal)?;
            let crypto = open_crypto(&db_state.instance.state_dir, conn)?;
            let grants = PolicyGrants {
                registry: registry.as_ref(),
            };
            let policy = policy(conn, &db_state, &caller, &grants)?;
            let mut engine = Engine::new(conn, &registry, &policy, &crypto);
            engine.script_hooks.give(ready);
            engine.save_draft(&table, &token, &body)
        })
        .map(|record| (StatusCode::CREATED, Json(Value::Object(record))))
        .map_err(map_error)
    })
    .await
}

async fn list_filters(
    State(state): State<AppState>,
    caller: Caller,
    Path(table): Path<String>,
) -> ApiResult<Json<Value>> {
    let db_state = state.clone();
    state
        .db(move |db| {
            crate::data::tx::in_transaction(db, |conn| {
                let registry = crate::data::live_registry(&db_state.instance.state_dir, conn)
                    .map_err(|_| DataError::Internal)?;
                let crypto = open_crypto(&db_state.instance.state_dir, conn)?;
                let grants = PolicyGrants {
                    registry: registry.as_ref(),
                };
                let policy = policy(conn, &db_state, &caller, &grants)?;
                let engine = Engine::new(conn, &registry, &policy, &crypto);
                engine.list_filters(&table)
            })
            .map(|filters| Json(json!({ "filters": filters })))
            .map_err(map_error)
        })
        .await
}

async fn save_filter(
    State(state): State<AppState>,
    caller: Caller,
    Path(table): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let db_state = state.clone();
    state
        .db(move |db| {
            crate::data::tx::in_transaction(db, |conn| {
                let registry = crate::data::live_registry(&db_state.instance.state_dir, conn)
                    .map_err(|_| DataError::Internal)?;
                let crypto = open_crypto(&db_state.instance.state_dir, conn)?;
                let grants = PolicyGrants {
                    registry: registry.as_ref(),
                };
                let policy = policy(conn, &db_state, &caller, &grants)?;
                let name = body.get("name").and_then(Value::as_str).unwrap_or("");
                let query = body.get("query").cloned().unwrap_or(json!({}));
                Engine::new(conn, &registry, &policy, &crypto).save_filter(&table, name, &query)
            })
            .map(|_| Json(json!({ "ok": true })))
            .map_err(map_error)
        })
        .await
}

async fn with_engine<T: Send + 'static>(
    state: AppState,
    caller: Caller,
    work: impl FnOnce(&Engine<'_>) -> Result<T, DataError> + Send + 'static,
) -> ApiResult<T> {
    let db_state = state.clone();
    state
        .db(move |db| {
            crate::data::tx::in_transaction(db, |conn| {
                let registry = crate::data::live_registry(&db_state.instance.state_dir, conn)
                    .map_err(|_| DataError::Internal)?;
                let crypto = open_crypto(&db_state.instance.state_dir, conn)?;
                let grants = PolicyGrants {
                    registry: registry.as_ref(),
                };
                let policy = policy(conn, &db_state, &caller, &grants)?;
                work(&Engine::new(conn, &registry, &policy, &crypto))
            })
            .map_err(map_error)
        })
        .await
}

#[allow(dead_code)]
fn _env(_: Environment) {}
