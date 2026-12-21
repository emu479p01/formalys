//! Generic record, lookup, draft and saved-filter routes.
use crate::access::Environment;
use crate::auth::Caller;
use crate::data::{
    DataError, DataPolicy, Engine, OwnerOnlyGrants, ensure_installed, open_crypto, parse_list_query,
};
use crate::http::error::{ApiError, ApiResult};
use crate::http::state::AppState;
use crate::meta::store_for;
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

fn map_error(error: DataError) -> ApiError {
    match error {
        DataError::Forbidden => ApiError::forbidden(),
        DataError::NotFound => ApiError::not_found(),
        DataError::Conflict(message) => ApiError::conflict("conflict", message),
        DataError::Invalid(message) => ApiError::invalid("invalid", message),
        DataError::Internal => ApiError::internal(),
    }
}

fn policy<'a>(
    state: &'a AppState,
    caller: &'a Caller,
    grants: &'a OwnerOnlyGrants,
) -> DataPolicy<'a> {
    DataPolicy {
        environment: state.instance.environment,
        owner: caller.is_owner,
        account_id: caller.account_id,
        email: &caller.email,
        grants,
    }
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
            ensure_installed(&db_state.instance.state_dir);
            let registry = store_for(&db_state.instance.state_dir)
                .rebuild(db)
                .map_err(|_| ApiError::internal())?;
            let crypto = open_crypto(&db_state.instance.state_dir).map_err(map_error)?;
            let grants = OwnerOnlyGrants;
            let policy = policy(&db_state, &caller, &grants);
            let engine = Engine::new(db, &registry, &policy, &crypto);
            let query = parse_list_query(&params).map_err(map_error)?;
            if query.lookup {
                let data = engine.lookup(&table, &query).map_err(map_error)?;
                return Ok(Json(json!({ "data": data })));
            }
            let (data, total) = engine.list(&table, &query).map_err(map_error)?;
            Ok(Json(json!({ "data": data, "total": total })))
        })
        .await
}

async fn get_record(
    State(state): State<AppState>,
    caller: Caller,
    Path((table, id)): Path<(String, i64)>,
) -> ApiResult<Json<Value>> {
    with_engine(state, caller, move |engine| {
        let record = engine.get(&table, id).map_err(map_error)?;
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
    state
        .db(move |db| {
            crate::data::tx::in_transaction(db, |conn| {
                ensure_installed(&db_state.instance.state_dir);
                let registry = store_for(&db_state.instance.state_dir)
                    .rebuild(conn)
                    .map_err(|_| DataError::Internal)?;
                let crypto = open_crypto(&db_state.instance.state_dir)?;
                let grants = OwnerOnlyGrants;
                let policy = DataPolicy {
                    environment: db_state.instance.environment,
                    owner: caller.is_owner,
                    account_id: caller.account_id,
                    email: &caller.email,
                    grants: &grants,
                };
                let engine = Engine::new(conn, &registry, &policy, &crypto);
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
    Path((table, id)): Path<(String, i64)>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let db_state = state.clone();
    state
        .db(move |db| {
            crate::data::tx::in_transaction(db, |conn| {
                ensure_installed(&db_state.instance.state_dir);
                let registry = store_for(&db_state.instance.state_dir)
                    .rebuild(conn)
                    .map_err(|_| DataError::Internal)?;
                let crypto = open_crypto(&db_state.instance.state_dir)?;
                let grants = OwnerOnlyGrants;
                let policy = DataPolicy {
                    environment: db_state.instance.environment,
                    owner: caller.is_owner,
                    account_id: caller.account_id,
                    email: &caller.email,
                    grants: &grants,
                };
                Engine::new(conn, &registry, &policy, &crypto).update(&table, id, &body)
            })
            .map(|record| Json(Value::Object(record)))
            .map_err(map_error)
        })
        .await
}

async fn delete_record(
    State(state): State<AppState>,
    caller: Caller,
    Path((table, id)): Path<(String, i64)>,
) -> ApiResult<Json<Value>> {
    let db_state = state.clone();
    state
        .db(move |db| {
            crate::data::tx::in_transaction(db, |conn| {
                ensure_installed(&db_state.instance.state_dir);
                let registry = store_for(&db_state.instance.state_dir)
                    .rebuild(conn)
                    .map_err(|_| DataError::Internal)?;
                let crypto = open_crypto(&db_state.instance.state_dir)?;
                let grants = OwnerOnlyGrants;
                let policy = DataPolicy {
                    environment: db_state.instance.environment,
                    owner: caller.is_owner,
                    account_id: caller.account_id,
                    email: &caller.email,
                    grants: &grants,
                };
                Engine::new(conn, &registry, &policy, &crypto).delete(&table, id)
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
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    with_engine(state, caller, move |engine| {
        engine
            .create_draft(&table, &body)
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
    state
        .db(move |db| {
            crate::data::tx::in_transaction(db, |conn| {
                ensure_installed(&db_state.instance.state_dir);
                let registry = store_for(&db_state.instance.state_dir)
                    .rebuild(conn)
                    .map_err(|_| DataError::Internal)?;
                let crypto = open_crypto(&db_state.instance.state_dir)?;
                let grants = OwnerOnlyGrants;
                let policy = DataPolicy {
                    environment: db_state.instance.environment,
                    owner: caller.is_owner,
                    account_id: caller.account_id,
                    email: &caller.email,
                    grants: &grants,
                };
                Engine::new(conn, &registry, &policy, &crypto).save_draft(&table, &token, &body)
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
            if !caller.is_owner {
                return Err(ApiError::forbidden());
            }
            let mut stmt = db
                .prepare("SELECT id, name, query FROM FW_SavedFilter WHERE account_id=?1 AND tableName=?2 ORDER BY name")
                .map_err(|_| ApiError::internal())?;
            let rows = stmt
                .query_map(rusqlite::params![caller.account_id, table], |row| {
                    Ok(json!({
                        "id": row.get::<_, i64>(0)?,
                        "name": row.get::<_, String>(1)?,
                        "query": row.get::<_, String>(2)?,
                    }))
                })
                .map_err(|_| ApiError::internal())?;
            let filters: Vec<Value> = rows.filter_map(Result::ok).collect();
            let _ = db_state;
            Ok(Json(json!({ "filters": filters })))
        })
        .await
}

async fn save_filter(
    State(state): State<AppState>,
    caller: Caller,
    Path(table): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    state
        .db(move |db| {
            if !caller.is_owner {
                return Err(ApiError::forbidden());
            }
            let name = body.get("name").and_then(Value::as_str).unwrap_or("");
            let query = body.get("query").cloned().unwrap_or(json!({}));
            if name.is_empty() {
                return Err(ApiError::invalid("name", "Filter name is required"));
            }
            db.execute(
                "INSERT INTO FW_SavedFilter(account_id, tableName, name, query) VALUES(?1, ?2, ?3, ?4)
                 ON CONFLICT(account_id, tableName, name) DO UPDATE SET query=excluded.query",
                rusqlite::params![caller.account_id, table, name, query.to_string()],
            )
            .map_err(|_| ApiError::internal())?;
            Ok(Json(json!({ "ok": true })))
        })
        .await
}

async fn with_engine<T: Send + 'static>(
    state: AppState,
    caller: Caller,
    work: impl FnOnce(&Engine<'_>) -> ApiResult<T> + Send + 'static,
) -> ApiResult<T> {
    let db_state = state.clone();
    state
        .db(move |db| {
            ensure_installed(&db_state.instance.state_dir);
            let registry = store_for(&db_state.instance.state_dir)
                .rebuild(db)
                .map_err(|_| ApiError::internal())?;
            let crypto = open_crypto(&db_state.instance.state_dir).map_err(map_error)?;
            let grants = OwnerOnlyGrants;
            let policy = policy(&db_state, &caller, &grants);
            let engine = Engine::new(db, &registry, &policy, &crypto);
            work(&engine)
        })
        .await
}

#[allow(dead_code)]
fn _env(_: Environment) {}
