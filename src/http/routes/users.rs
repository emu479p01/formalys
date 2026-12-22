//! Dedicated user and security administration. Owner only.
use crate::access::users::{self, UserError};
use crate::auth::Caller;
use crate::http::error::{ApiError, ApiResult};
use crate::http::state::AppState;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};
use std::collections::HashMap;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/system/security/catalog", get(catalog))
        .route(
            "/api/system/security/users",
            get(list_users).post(create_user),
        )
        .route(
            "/api/system/security/access-revocations",
            get(access_revocations),
        )
        .route(
            "/api/system/security/customize-review",
            get(customize_review),
        )
        .route("/api/system/security/users/{id}/unlock", post(unlock_user))
        .route(
            "/api/system/security/users/{id}",
            axum::routing::patch(update_user).delete(delete_user),
        )
        .route(
            "/api/system/security/users/{id}/reset-password",
            post(reset_password),
        )
        .route("/api/system/security/explain", get(explain))
}

fn require_owner(db: &rusqlite::Connection, caller: &Caller) -> ApiResult<()> {
    let owner = crate::auth::store::is_owner(db, caller.account_id).unwrap_or(false);
    if owner {
        Ok(())
    } else {
        crate::access::record_audit(
            db,
            Some(caller.account_id),
            crate::access::ActorVia::Session,
            "system",
            "security.owner",
            "denied",
        )
        .map_err(|_| ApiError::internal())?;
        Err(ApiError::forbidden())
    }
}

fn audit_owner(db: &rusqlite::Connection, caller: &Caller, operation: &str) -> ApiResult<()> {
    crate::access::record_audit(
        db,
        Some(caller.account_id),
        crate::access::ActorVia::Session,
        "system",
        operation,
        "success",
    )
    .map_err(|_| ApiError::internal())
}

fn map_user(error: UserError) -> ApiError {
    ApiError::new(
        StatusCode::from_u16(error.status).unwrap_or(StatusCode::BAD_REQUEST),
        error.code,
        error.message,
    )
}

async fn catalog(State(state): State<AppState>, caller: Caller) -> ApiResult<Json<Value>> {
    let db_state = state.clone();
    state
        .db(move |db| {
            require_owner(db, &caller)?;
            crate::data::ensure_installed(&db_state.instance.state_dir);
            let registry = crate::data::live_registry(&db_state.instance.state_dir, db)
                .map_err(|_| ApiError::internal())?;
            audit_owner(db, &caller, "security.catalog")?;
            Ok(Json(users::catalog(&registry)))
        })
        .await
}

async fn list_users(State(state): State<AppState>, caller: Caller) -> ApiResult<Json<Value>> {
    state
        .db(move |db| {
            require_owner(db, &caller)?;
            let data = users::list_users(db).map_err(|_| ApiError::internal())?;
            audit_owner(db, &caller, "security.users")?;
            Ok(Json(json!({ "data": data })))
        })
        .await
}

async fn create_user(
    State(state): State<AppState>,
    caller: Caller,
    Json(body): Json<Value>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let db_state = state.clone();
    let actor = caller.email.clone();
    state
        .db(move |db| {
            require_owner(db, &caller)?;
            crate::data::ensure_installed(&db_state.instance.state_dir);
            let registry = crate::data::live_registry(&db_state.instance.state_dir, db)
                .map_err(|_| ApiError::internal())?;
            let created = users::create_user(db, &registry, &actor, &body).map_err(map_user)?;
            audit_owner(db, &caller, "security.users.create")?;
            Ok((StatusCode::CREATED, Json(created)))
        })
        .await
}

async fn update_user(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let db_state = state.clone();
    let actor = caller.email.clone();
    state
        .db(move |db| {
            require_owner(db, &caller)?;
            let id = parse_user_id(&id)?;
            crate::data::ensure_installed(&db_state.instance.state_dir);
            let registry = crate::data::live_registry(&db_state.instance.state_dir, db)
                .map_err(|_| ApiError::internal())?;
            let updated = users::update_user(db, &registry, &actor, id, &body).map_err(map_user)?;
            audit_owner(db, &caller, "security.users.update")?;
            Ok(Json(updated))
        })
        .await
}

fn parse_user_id(raw: &str) -> ApiResult<i64> {
    raw.parse().map_err(|_| ApiError::not_found())
}

async fn delete_user(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    state
        .db(move |db| {
            require_owner(db, &caller)?;
            let id = parse_user_id(&id)?;
            users::delete_user(db, id).map_err(map_user)?;
            audit_owner(db, &caller, "security.users.delete")?;
            Ok(Json(json!({ "ok": true })))
        })
        .await
}

async fn unlock_user(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    state
        .db(move |db| {
            require_owner(db, &caller)?;
            let id = parse_user_id(&id)?;
            users::unlock_user(db, id).map_err(map_user)?;
            audit_owner(db, &caller, "security.users.unlock")?;
            Ok(Json(json!({ "ok": true })))
        })
        .await
}

async fn reset_password(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let password = body
        .get("newPassword")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    state
        .db(move |db| {
            require_owner(db, &caller)?;
            let id = parse_user_id(&id)?;
            users::reset_password(db, id, &password).map_err(map_user)?;
            audit_owner(db, &caller, "security.users.reset-password")?;
            Ok(Json(json!({ "ok": true })))
        })
        .await
}

async fn customize_review(State(state): State<AppState>, caller: Caller) -> ApiResult<Json<Value>> {
    state
        .db(move |db| {
            require_owner(db, &caller)?;
            let data = users::customize_review(db).map_err(|_| ApiError::internal())?;
            audit_owner(db, &caller, "security.customize-review")?;
            Ok(Json(json!({ "data": data })))
        })
        .await
}

async fn access_revocations(
    State(state): State<AppState>,
    caller: Caller,
) -> ApiResult<Json<Value>> {
    state
        .db(move |db| {
            require_owner(db, &caller)?;
            let data = users::access_revocations(db).map_err(|_| ApiError::internal())?;
            audit_owner(db, &caller, "security.access-revocations")?;
            Ok(Json(json!({ "data": data })))
        })
        .await
}

async fn explain(
    State(state): State<AppState>,
    caller: Caller,
    Query(params): Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let db_state = state.clone();
    state
        .db(move |db| {
            require_owner(db, &caller)?;
            let account = params
                .get("account")
                .and_then(|value| value.parse::<i64>().ok())
                .ok_or_else(|| ApiError::invalid("invalid", "account is required"))?;
            let app = params.get("app").cloned().unwrap_or_default();
            crate::data::ensure_installed(&db_state.instance.state_dir);
            let registry = crate::data::live_registry(&db_state.instance.state_dir, db)
                .map_err(|_| ApiError::internal())?;
            let body = crate::access::explain_access(db, registry.as_ref(), account, &app)
                .map_err(|message| ApiError::invalid("invalid", message))?;
            audit_owner(db, &caller, "security.explain")?;
            Ok(Json(body))
        })
        .await
}
