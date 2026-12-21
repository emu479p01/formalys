//! One file per area. Each area registers only its own routes.
use crate::http::state::AppState;
use axum::Router;

mod actions;
mod ai;
mod auth;
mod data;
mod designer;
mod exchange;
mod integrations;
mod output;
mod packages;
mod ui;
mod updates;
mod users;

pub fn all() -> Router<AppState> {
    Router::new()
        .merge(actions::router())
        .merge(ai::router())
        .merge(auth::router())
        .merge(data::router())
        .merge(designer::router())
        .merge(exchange::router())
        .merge(integrations::router())
        .merge(output::router())
        .merge(packages::router())
        .merge(ui::router())
        .merge(updates::router())
        .merge(users::router())
}
