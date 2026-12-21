//! Dedicated user and security administration. Owner only.
use crate::access::users::{self, UserError};
use crate::auth::Caller;
use crate::http::error::{ApiError, ApiResult};
use crate::http::state::AppState;
use crate::meta::store_for;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};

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
}

fn require_owner(db: &rusqlite::Connection, caller: &Caller) -> ApiResult<()> {
    let owner = crate::auth::store::is_owner(db, caller.account_id).unwrap_or(false);
    crate::access::record_audit(
        db,
        Some(caller.account_id),
        crate::access::ActorVia::Session,
        "system",
        "security.owner",
        if owner { "success" } else { "denied" },
    )
    .map_err(|_| ApiError::internal())?;
    if owner {
        Ok(())
    } else {
        Err(ApiError::forbidden())
    }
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
            let registry = store_for(&db_state.instance.state_dir)
                .rebuild(db)
                .map_err(|_| ApiError::internal())?;
            Ok(Json(users::catalog(&registry)))
        })
        .await
}

async fn list_users(State(state): State<AppState>, caller: Caller) -> ApiResult<Json<Value>> {
    state
        .db(move |db| {
            require_owner(db, &caller)?;
            let data = users::list_users(db).map_err(|_| ApiError::internal())?;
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
            let registry = store_for(&db_state.instance.state_dir)
                .rebuild(db)
                .map_err(|_| ApiError::internal())?;
            let created = users::create_user(db, &registry, &actor, &body).map_err(map_user)?;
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
            let registry = store_for(&db_state.instance.state_dir)
                .rebuild(db)
                .map_err(|_| ApiError::internal())?;
            users::update_user(db, &registry, &actor, id, &body)
                .map(Json)
                .map_err(map_user)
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
            Ok(Json(json!({ "ok": true })))
        })
        .await
}

async fn customize_review(State(state): State<AppState>, caller: Caller) -> ApiResult<Json<Value>> {
    state
        .db(move |db| {
            require_owner(db, &caller)?;
            let data = users::customize_review(db).map_err(|_| ApiError::internal())?;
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
            Ok(Json(json!({ "data": data })))
        })
        .await
}
