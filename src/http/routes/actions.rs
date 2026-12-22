use crate::{
    auth::{Caller, SessionBinding},
    http::{
        error::{ApiError, ApiResult},
        state::AppState,
    },
    js::action::{Action, Prepared},
};
use axum::{
    Extension, Json, Router,
    extract::{Path, State},
    routing::post,
};
use serde_json::{Value, json};

pub fn router() -> Router<AppState> {
    Router::new().route("/api/action/{name}", post(invoke))
}

async fn invoke(
    State(state): State<AppState>,
    caller: Caller,
    Path(name): Path<String>,
    session: Option<Extension<SessionBinding>>,
    body: Option<Json<Value>>,
) -> ApiResult<Json<Value>> {
    let Extension(session) = session.ok_or_else(ApiError::not_found)?;
    let action = Action {
        caller,
        session,
        name,
        args: body.map_or_else(|| json!({}), |Json(value)| value),
        state_dir: state.instance.state_dir.clone(),
        environment: state.instance.environment,
    };
    let prepared = state.db(move |db| action.prepare(db)).await?;
    match prepared {
        Prepared::Completed(value) => Ok(Json(value)),
        Prepared::Async(action) => tokio::task::spawn_blocking(move || action.invoke())
            .await
            .map_err(|_| ApiError::internal())?
            .map(Json),
    }
}
