//! AI credential management and metadata tools.
use super::designer;
use crate::{
    access::{self, DesignChange},
    ai::tokens::{self, CreateToken},
    auth::{self, Caller, SessionBinding},
    http::{
        error::{ApiError, ApiResult},
        state::AppState,
    },
};
use axum::{
    Extension, Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post},
};
use rusqlite::{Connection, TransactionBehavior};
use serde_json::Value;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/system/ai-tokens", get(list_tokens).post(create_token))
        .route("/api/system/ai-tokens/{id}/revoke", post(revoke_token))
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
