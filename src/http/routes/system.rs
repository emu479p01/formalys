//! System area routes: navigation, instance information and backup.
use crate::auth::Caller;
use crate::data::navigation::{self, NavError};
use crate::http::error::{ApiError, ApiResult};
use crate::http::state::AppState;
use axum::extract::{Path, State};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use rusqlite::{Connection, TransactionBehavior};
use serde::Deserialize;
use serde_json::{Value, json};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/navigation/preferences", get(preferences))
        .route("/api/navigation/recent", post(record_recent))
        .route(
            "/api/navigation/favorites/{menuName}/{itemId}",
            put(set_favorite),
        )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ItemKey {
    menu_name: String,
    item_id: String,
    #[serde(default)]
    app: Option<String>,
}

#[derive(Deserialize)]
struct FavoriteBody {
    #[serde(default)]
    favorite: bool,
}

/// Owner status is read again here, inside the transaction that uses it.
fn rights(tx: &Connection, caller: &Caller) -> ApiResult<bool> {
    let owner = crate::auth::store::is_owner(tx, caller.account_id)?
        && crate::access::account_enabled(tx, caller.account_id);
    Ok(owner)
}

fn nav_error(error: NavError) -> ApiError {
    match error {
        NavError::Unavailable => ApiError::new(
            axum::http::StatusCode::NOT_FOUND,
            "navigation_unavailable",
            "This item is not available",
        ),
        NavError::Internal => ApiError::internal(),
    }
}

async fn preferences(State(state): State<AppState>, caller: Caller) -> ApiResult<Json<Value>> {
    let dir = state.instance.state_dir.clone();
    state
        .db(move |db| {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let owner = rights(&tx, &caller)?;
            let value = navigation::list(&tx, &dir, caller.account_id, owner).map_err(nav_error)?;
            tx.commit()?;
            Ok(Json(value))
        })
        .await
}

async fn record_recent(
    State(state): State<AppState>,
    caller: Caller,
    Json(body): Json<ItemKey>,
) -> ApiResult<Json<Value>> {
    let dir = state.instance.state_dir.clone();
    state
        .db(move |db| {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let owner = rights(&tx, &caller)?;
            let now = chrono::Utc::now().timestamp_millis();
            navigation::record_recent(
                &tx,
                &dir,
                caller.account_id,
                owner,
                (&body.menu_name, &body.item_id),
                body.app.as_deref(),
                now,
            )
            .map_err(nav_error)?;
            tx.commit()?;
            Ok(Json(json!({ "ok": true })))
        })
        .await
}

async fn set_favorite(
    State(state): State<AppState>,
    caller: Caller,
    Path((menu_name, item_id)): Path<(String, String)>,
    Json(body): Json<FavoriteBody>,
) -> ApiResult<Json<Value>> {
    let dir = state.instance.state_dir.clone();
    state
        .db(move |db| {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let owner = rights(&tx, &caller)?;
            navigation::set_favorite(
                &tx,
                &dir,
                caller.account_id,
                owner,
                (&menu_name, &item_id),
                None,
                body.favorite,
            )
            .map_err(nav_error)?;
            tx.commit()?;
            Ok(Json(json!({ "ok": true, "favorite": body.favorite })))
        })
        .await
}
