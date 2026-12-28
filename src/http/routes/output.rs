//! View, chart, report, view token, validation report and font routes.
use crate::auth::store::SessionVia;
use crate::auth::{self, Caller, SessionBinding, recheck::seam};
use crate::http::error::{ApiError, ApiResult};
use crate::http::state::AppState;
use crate::output::{self, OutputError, Who, fonts, report, token, validation, view};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Extension, Json, Router};
use std::collections::HashMap;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/views/{name}/schema", get(view_schema))
        .route("/api/views/{name}/data", get(view_data))
        .route("/api/views/{name}/export", get(view_export))
        .route("/api/charts/{name}", get(chart))
        .route("/api/report/{name}/pdf", get(report_pdf))
        .route(
            "/api/system/view-tokens",
            get(list_tokens).post(create_token),
        )
        .route("/api/system/view-tokens/{id}/revoke", post(revoke_token))
        .route("/api/system/data-validation-report", get(validation_report))
        .route("/api/fonts", get(font_list))
        .route("/api/fonts/{family}/{variant}", get(font_file))
        .route(
            "/api/system/fonts/settings",
            get(font_settings).put(save_font_settings),
        )
        .route("/api/system/fonts/catalog", get(font_catalog))
        .route("/api/system/fonts/{family}", delete(remove_font))
        .route("/api/system/fonts/{family}/install", post(install_font))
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
type Session = Option<Extension<Caller>>;

/// `/api/views/*` takes a view token or a session. A bearer credential decides
/// on its own: a bad one is not replaced by the session beside it.
fn who(headers: &HeaderMap, session: Session, view: &str) -> ApiResult<Who> {
    let presented = headers
        .get(header::AUTHORIZATION)
        .map(|value| value.to_str().unwrap_or(""));
    if let Some(token) = presented.and_then(|value| token::Presented::from_header(value, view)) {
        return Ok(Who::Token(token));
    }
    match session {
        Some(Extension(caller)) => Ok(Who::Session(caller)),
        None if presented.is_some() => Err(OutputError::BadToken.into()),
        None => Err(ApiError::unauthenticated()),
    }
}

async fn view_schema(
    State(state): State<AppState>,
    headers: HeaderMap,
    session: Session,
    Path(name): Path<String>,
    Query(params): Params,
) -> ApiResult<Response> {
    let params = single(params)?;
    let who = who(&headers, session, &name)?;
    output::read(state, who, move |ctx, audit| {
        view::schema(ctx, audit, &name, &params)
    })
    .await
    .map(|value| Json(value).into_response())
}

async fn view_data(
    State(state): State<AppState>,
    headers: HeaderMap,
    session: Session,
    Path(name): Path<String>,
    Query(params): Params,
) -> ApiResult<Response> {
    let params = single(params)?;
    let who = who(&headers, session, &name)?;
    output::read(state, who, move |ctx, audit| {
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
    headers: HeaderMap,
    session: Session,
    Path(name): Path<String>,
    Query(params): Params,
) -> ApiResult<Response> {
    let params = single(params)?;
    let who = who(&headers, session, &name)?;
    let export = output::read(state, who, move |ctx, audit| {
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

async fn list_tokens(State(state): State<AppState>, caller: Caller) -> ApiResult<Response> {
    let value = state.db(move |db| token::list(db, &caller)).await?;
    Ok(Json(value).into_response())
}

async fn create_token(
    State(state): State<AppState>,
    caller: Caller,
    via: Option<Extension<SessionVia>>,
    session: Option<Extension<SessionBinding>>,
    Json(request): Json<token::NewToken>,
) -> ApiResult<Response> {
    auth::require_owner(&caller)?;
    auth::fresh_sign_in(&caller, auth::request_via(via.as_ref().map(|v| &v.0))?)?;
    let directory = state.instance.state_dir.clone();
    let value = state
        .db(move |db| {
            let registry =
                crate::data::live_registry(&directory, db).map_err(|_| ApiError::internal())?;
            seam::run(&directory, "view_token.create", db);
            token::create(
                db,
                &caller,
                session.as_ref().map(|s| &s.0),
                &registry,
                request,
            )
        })
        .await?;
    Ok((StatusCode::CREATED, Json(value)).into_response())
}

async fn revoke_token(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let value = state.db(move |db| token::revoke(db, &caller, &id)).await?;
    Ok(Json(value).into_response())
}

async fn validation_report(
    State(state): State<AppState>,
    caller: Caller,
    Query(params): Params,
) -> ApiResult<Response> {
    let value = validation::report(state, caller, single(params)?).await?;
    Ok(Json(value).into_response())
}

async fn font_list(State(state): State<AppState>, caller: Caller) -> ApiResult<Response> {
    Ok(Json(fonts::list(state, caller).await?).into_response())
}

async fn font_file(
    State(state): State<AppState>,
    caller: Caller,
    Path((family, variant)): Path<(String, String)>,
) -> ApiResult<Response> {
    let data = fonts::file(state, caller, family, variant).await?;
    Ok((
        [
            (header::CONTENT_TYPE, "font/ttf"),
            (header::CACHE_CONTROL, "private, max-age=86400"),
        ],
        data,
    )
        .into_response())
}

async fn font_settings(State(state): State<AppState>, caller: Caller) -> ApiResult<Response> {
    Ok(Json(fonts::settings(state, caller).await?).into_response())
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FontSettings {
    #[serde(default)]
    api_key: Option<String>,
}

async fn save_font_settings(
    State(state): State<AppState>,
    caller: Caller,
    Json(body): Json<FontSettings>,
) -> ApiResult<Response> {
    let key = body.api_key.unwrap_or_default();
    Ok(Json(fonts::save_settings(state, caller, key).await?).into_response())
}

async fn font_catalog(State(state): State<AppState>, caller: Caller) -> ApiResult<Response> {
    Ok(Json(fonts::catalog(state, caller).await?).into_response())
}

async fn install_font(
    State(state): State<AppState>,
    caller: Caller,
    Path(family): Path<String>,
) -> ApiResult<Response> {
    Ok(Json(fonts::install(state, caller, family).await?).into_response())
}

async fn remove_font(
    State(state): State<AppState>,
    caller: Caller,
    Path(family): Path<String>,
) -> ApiResult<Response> {
    let directory = state.instance.state_dir.clone();
    let registry = state
        .db(move |db| crate::data::live_registry(&directory, db).map_err(|_| ApiError::internal()))
        .await?;
    Ok(Json(fonts::remove(state, caller, registry, family).await?).into_response())
}
