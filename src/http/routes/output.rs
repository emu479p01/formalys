//! View, chart, report, view token, validation report and font routes.
use crate::auth::Caller;
use crate::http::error::{ApiError, ApiResult};
use crate::http::state::AppState;
use crate::output::{self, Who, report, view};
use axum::extract::{Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use std::collections::HashMap;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/views/{name}/schema", get(view_schema))
        .route("/api/views/{name}/data", get(view_data))
        .route("/api/views/{name}/export", get(view_export))
        .route("/api/charts/{name}", get(chart))
        .route("/api/report/{name}/pdf", get(report_pdf))
}

/// Each query parameter may be supplied once.
fn single(pairs: Vec<(String, String)>) -> ApiResult<HashMap<String, String>> {
    let mut out = HashMap::with_capacity(pairs.len());
    for (key, value) in pairs {
        if out.insert(key.clone(), value).is_some() {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid",
                format!("Query parameter '{key}' must be supplied once"),
            ));
        }
    }
    Ok(out)
}

type Params = Query<Vec<(String, String)>>;

async fn view_schema(
    State(state): State<AppState>,
    caller: Caller,
    Path(name): Path<String>,
    Query(params): Params,
) -> ApiResult<Response> {
    let params = single(params)?;
    output::read(state, Who::Session(caller), move |ctx, audit| {
        view::schema(ctx, audit, &name, &params)
    })
    .await
    .map(|value| Json(value).into_response())
}

async fn view_data(
    State(state): State<AppState>,
    caller: Caller,
    Path(name): Path<String>,
    Query(params): Params,
) -> ApiResult<Response> {
    let params = single(params)?;
    output::read(state, Who::Session(caller), move |ctx, audit| {
        view::data(ctx, audit, &name, &params)
    })
    .await
    .map(|page| Json(page).into_response())
}

/// A file download, with the cap in a header when the content was cut.
fn download(
    content_type: &'static str,
    disposition: String,
    truncated: Option<i64>,
    bytes: Vec<u8>,
) -> Response {
    let mut response = (
        [
            (header::CONTENT_TYPE, content_type.to_string()),
            (header::CONTENT_DISPOSITION, disposition),
        ],
        bytes,
    )
        .into_response();
    if let Some(cap) = truncated {
        response
            .headers_mut()
            .insert("x-emu-export-truncated", cap.into());
    }
    response
}

async fn view_export(
    State(state): State<AppState>,
    caller: Caller,
    Path(name): Path<String>,
    Query(params): Params,
) -> ApiResult<Response> {
    let params = single(params)?;
    let export = output::read(state, Who::Session(caller), move |ctx, audit| {
        view::export(ctx, audit, &name, &params, view::CSV_CAP)
    })
    .await?;
    Ok(match export {
        view::Export::Preflight { truncated, cap } => {
            Json(serde_json::json!({ "truncated": truncated, "cap": cap })).into_response()
        }
        view::Export::Csv {
            bytes,
            truncated,
            name,
        } => download(
            "text/csv; charset=utf-8",
            format!(
                "attachment; filename*=UTF-8''{}.csv",
                crate::data::files::encode_filename(&name)
            ),
            truncated,
            bytes,
        ),
    })
}

async fn chart(
    State(state): State<AppState>,
    caller: Caller,
    Path(name): Path<String>,
) -> ApiResult<Response> {
    output::read(state, Who::Session(caller), move |ctx, audit| {
        view::chart(ctx, audit, &name)
    })
    .await
    .map(|chart| Json(chart).into_response())
}

/// PDFs laid out at the same time. Layout runs after the database is closed.
static RENDERERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

async fn report_pdf(
    State(state): State<AppState>,
    caller: Caller,
    Path(name): Path<String>,
    Query(params): Params,
) -> ApiResult<Response> {
    let params = single(params)?;
    let _slot = RENDERERS
        .acquire()
        .await
        .map_err(|_| ApiError::internal())?;
    let prepared = output::read(state, Who::Session(caller), move |ctx, audit| {
        report::prepare(ctx, audit, &name, &params)
    })
    .await?;
    let document = match prepared {
        report::Prepared::Preflight { truncated } => {
            return Ok(
                Json(serde_json::json!({ "truncated": truncated, "cap": report::ROW_CAP }))
                    .into_response(),
            );
        }
        report::Prepared::Document(document) => document,
    };
    let (bytes, document) = tokio::task::spawn_blocking(move || (document.render(), document))
        .await
        .map_err(|_| ApiError::internal())?;
    let bytes = bytes.map_err(|error| ApiError::from(output::OutputError::from(error)))?;
    let mut response = download(
        "application/pdf",
        format!(
            "inline; filename*=UTF-8''{}.pdf",
            crate::data::files::encode_filename(&document.name)
        ),
        document.truncated.then_some(report::ROW_CAP),
        bytes,
    );
    if document.warnings > 0 {
        response
            .headers_mut()
            .insert("x-emu-report-warnings", document.warnings.into());
    }
    Ok(response)
}
