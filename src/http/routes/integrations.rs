use crate::{
    access::ActorVia,
    auth::Caller,
    http::{error::ApiResult, state::AppState},
    js::mail,
};
use axum::{
    Json, Router,
    extract::State,
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::Value;
use std::time::Duration;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/system/integrations/smtp", get(settings).put(save))
        .route("/api/system/integrations/smtp/verify", post(verify))
        .route("/api/system/integrations/smtp/test", post(test_mail))
}

async fn settings(State(state): State<AppState>, caller: Caller) -> ApiResult<Json<Value>> {
    state
        .db(move |db| mail::read_settings(db, &caller))
        .await
        .map(Json)
}

async fn save(
    State(state): State<AppState>,
    caller: Caller,
    Json(input): Json<mail::SettingsInput>,
) -> ApiResult<Json<Value>> {
    let directory = state.instance.state_dir.clone();
    state
        .db(move |db| mail::save_settings(db, &directory, &caller, input))
        .await
        .map(Json)
}

async fn verify(State(state): State<AppState>, caller: Caller) -> ApiResult<Json<Value>> {
    let id = caller.account_id;
    let directory = state.instance.state_dir.clone();
    let connection = state
        .db(move |db| mail::prepare_verify(db, &directory, &caller))
        .await?;
    let result = connection.verify().await;
    state
        .db(move |db| {
            mail::audit_result(db, id, ActorVia::Session, "smtp.verify", &result)?;
            result
        })
        .await
        .map(Json)
}

#[derive(Deserialize)]
struct TestInput {
    to: String,
}

async fn test_mail(
    State(state): State<AppState>,
    caller: Caller,
    Json(input): Json<TestInput>,
) -> ApiResult<Json<Value>> {
    let id = caller.account_id;
    let directory = state.instance.state_dir.clone();
    let message = state
        .db(move |db| {
            mail::owner(db, &caller)?;
            mail::prepare_send(
                db,
                &directory,
                id,
                ActorVia::Session,
                mail::MailInput::test(input.to),
            )
        })
        .await?;
    let result = message.send(Duration::from_secs(15)).await;
    state
        .db(move |db| {
            mail::audit_result(db, id, ActorVia::Session, "smtp.send", &result)?;
            result
        })
        .await
        .map(Json)
}
