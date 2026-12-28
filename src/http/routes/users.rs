//! Dedicated user and security administration. Owner only.
use crate::access::users::{self, UserError};
use crate::ai::chat::runs;
use crate::auth::store::SessionVia;
use crate::auth::{self, Caller, SessionBinding, recheck::seam};
use crate::http::error::{ApiError, ApiResult};
use crate::http::state::AppState;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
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
    let owner = crate::auth::store::is_owner(db, caller.account_id).unwrap_or(false)
        && crate::access::account_enabled(db, caller.account_id);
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

/// Another Master Admin's account is left to the primary owner.
fn require_may_change(db: &rusqlite::Connection, caller: &Caller, target: i64) -> ApiResult<()> {
    if crate::auth::store::may_change_account(db, caller.account_id, target)? {
        Ok(())
    } else {
        Err(ApiError::conflict(
            "conflict",
            "Only the primary owner can change another Master Admin's account",
        ))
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

/// Serialize the owner check, metadata validation, mutation and audit.
fn owner_request<T>(
    db: &mut rusqlite::Connection,
    caller: &Caller,
    work: impl FnOnce(&rusqlite::Connection) -> ApiResult<T>,
) -> ApiResult<T> {
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|_| ApiError::internal())?;
    if let Err(error) = require_owner(&tx, caller) {
        tx.commit().map_err(|_| ApiError::internal())?;
        return Err(error);
    }
    let result = work(&tx)?;
    tx.commit().map_err(|_| ApiError::internal())?;
    Ok(result)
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
            owner_request(db, &caller, |db| {
                crate::data::ensure_installed(&db_state.instance.state_dir);
                let registry = crate::data::live_registry(&db_state.instance.state_dir, db)
                    .map_err(|_| ApiError::internal())?;
                audit_owner(db, &caller, "security.catalog")?;
                Ok(Json(users::catalog(&registry)))
            })
        })
        .await
}

async fn list_users(State(state): State<AppState>, caller: Caller) -> ApiResult<Json<Value>> {
    state
        .db(move |db| {
            owner_request(db, &caller, |db| {
                let data = users::list_users(db).map_err(|_| ApiError::internal())?;
                audit_owner(db, &caller, "security.users")?;
                Ok(Json(json!({ "data": data })))
            })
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
            owner_request(db, &caller, |db| {
                crate::data::ensure_installed(&db_state.instance.state_dir);
                let registry = crate::data::live_registry(&db_state.instance.state_dir, db)
                    .map_err(|_| ApiError::internal())?;
                let created = users::create_user(db, &registry, &actor, &body).map_err(map_user)?;
                audit_owner(db, &caller, "security.users.create")?;
                Ok((StatusCode::CREATED, Json(created)))
            })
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
    // Disabled accounts and changed grants reach live AI runs at once.
    let runs = runs::store_for(&state.instance.state_dir);
    let done = state
        .db(move |db| {
            owner_request(db, &caller, |db| {
                let id = parse_user_id(&id)?;
                require_may_change(db, &caller, id)?;
                crate::data::ensure_installed(&db_state.instance.state_dir);
                let registry = crate::data::live_registry(&db_state.instance.state_dir, db)
                    .map_err(|_| ApiError::internal())?;
                let updated =
                    users::update_user(db, &registry, &actor, id, &body).map_err(map_user)?;
                audit_owner(db, &caller, "security.users.update")?;
                Ok(Json(updated))
            })
        })
        .await?;
    runs.recheck(None);
    Ok(done)
}

fn parse_user_id(raw: &str) -> ApiResult<i64> {
    raw.parse().map_err(|_| ApiError::not_found())
}

async fn delete_user(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    // Disabled accounts and changed grants reach live AI runs at once.
    let runs = runs::store_for(&state.instance.state_dir);
    let done = state
        .db(move |db| {
            owner_request(db, &caller, |db| {
                let id = parse_user_id(&id)?;
                users::delete_user(db, id).map_err(map_user)?;
                audit_owner(db, &caller, "security.users.delete")?;
                Ok(Json(json!({ "ok": true })))
            })
        })
        .await?;
    runs.recheck(None);
    Ok(done)
}

async fn unlock_user(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    state
        .db(move |db| {
            owner_request(db, &caller, |db| {
                let id = parse_user_id(&id)?;
                require_may_change(db, &caller, id)?;
                users::unlock_user(db, id).map_err(map_user)?;
                audit_owner(db, &caller, "security.users.unlock")?;
                Ok(Json(json!({ "ok": true })))
            })
        })
        .await
}

async fn reset_password(
    State(state): State<AppState>,
    caller: Caller,
    via: Option<Extension<SessionVia>>,
    session: Option<Extension<SessionBinding>>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let state_dir = state.instance.state_dir.clone();
    let password = body
        .get("newPassword")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    state
        .db(move |db| {
            seam::run(&state_dir, "users.reset_password", db);
            owner_request(db, &caller, |db| {
                auth::still_signed_in(db, &caller, session.as_ref().map(|s| &s.0))?;
                auth::fresh_sign_in(&caller, auth::request_via(via.as_ref().map(|v| &v.0))?)?;
                let id = parse_user_id(&id)?;
                users::reset_password(db, id, &password).map_err(map_user)?;
                audit_owner(db, &caller, "security.users.reset-password")?;
                Ok(Json(json!({ "ok": true })))
            })
        })
        .await
}

async fn customize_review(State(state): State<AppState>, caller: Caller) -> ApiResult<Json<Value>> {
    state
        .db(move |db| {
            owner_request(db, &caller, |db| {
                let data = users::customize_review(db).map_err(|_| ApiError::internal())?;
                audit_owner(db, &caller, "security.customize-review")?;
                Ok(Json(json!({ "data": data })))
            })
        })
        .await
}

async fn access_revocations(
    State(state): State<AppState>,
    caller: Caller,
) -> ApiResult<Json<Value>> {
    state
        .db(move |db| {
            owner_request(db, &caller, |db| {
                let data = users::access_revocations(db).map_err(|_| ApiError::internal())?;
                audit_owner(db, &caller, "security.access-revocations")?;
                Ok(Json(json!({ "data": data })))
            })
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
            owner_request(db, &caller, |db| {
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
        })
        .await
}
