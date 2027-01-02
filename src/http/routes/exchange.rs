//! Files, import and export, data entities, app data, archive, jobs and storage.
//! Each handler runs through the data engine with the caller's grants. A refused
//! request and a missing one return the same 404.
use crate::access::ActorVia;
use crate::access::PolicyGrants;
use crate::auth::Caller;
use crate::data::files::{self, UploadError};
use crate::data::{DataError, DataOp, DataPolicy, Engine, open_crypto};
use crate::http::error::{ApiError, ApiResult};
use crate::http::state::AppState;
use crate::js::ready::{self, Ready, WriteOp};
use axum::{
    Json, Router,
    body::Body,
    extract::{DefaultBodyLimit, Multipart, Path, Query, State},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use serde_json::{Value, json};

/// Upload body limit: the file itself is checked again while streaming.
const UPLOAD_BODY_LIMIT: usize = 25 * 1024 * 1024 + 64 * 1024;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/attachments/{table}/{id}", get(list_attachments))
        .route(
            "/api/attachments/{table}/{id}/file",
            post(upload_file).layer(DefaultBodyLimit::max(UPLOAD_BODY_LIMIT)),
        )
        .route("/api/attachments/{table}/{id}/note", post(add_note))
        .route("/api/attachments/{table}/{id}/url", post(add_url))
        .route("/api/attachments/{attachmentId}/download", get(download))
        .route("/api/attachments/{attachmentId}/preview", get(preview))
        .route("/api/attachments/{attachmentId}", delete(delete_attachment))
        .route("/api/data/{table}/export", get(export_table))
        .route("/api/data-entities/{name}/export", get(export_entity))
        .route(
            "/api/data-entities/{name}/import/preview",
            post(entity_preview).layer(DefaultBodyLimit::max(IMPORT_BODY_LIMIT)),
        )
        .route(
            "/api/data-entities/{name}/import/commit",
            post(entity_commit),
        )
        .route("/api/data-entities/jobs/{jobId}/errors", get(entity_errors))
        .route("/api/system/app-data", get(app_data_list))
        .route("/api/system/app-data/{app}/export", get(app_data_export))
        .route(
            "/api/system/app-data/{app}/import/preview",
            post(app_data_preview).layer(DefaultBodyLimit::max(APP_DATA_BODY_LIMIT)),
        )
        .route(
            "/api/system/app-data/{app}/import/replace",
            post(app_data_replace),
        )
        .route("/api/system/app-data/{app}", delete(app_data_delete))
        .route("/api/system/archive/policies", get(archive_policies))
        .route("/api/system/data-jobs", get(data_jobs))
        .route(
            "/api/system/archive/policies/{entity}",
            axum::routing::put(put_policy).delete(delete_policy),
        )
        .route("/api/system/archive/{entity}/preview", get(policy_preview))
        .route("/api/system/archive/{entity}/run", post(run_policy))
        .route("/api/system/archive/documents", get(archive_documents))
        .route(
            "/api/system/archive/documents/{archiveId}",
            get(archive_document),
        )
        .route(
            "/api/system/archive/documents/{archiveId}/files/{attachmentId}",
            get(archive_document_file),
        )
        .route(
            "/api/system/archive/documents/{archiveId}/restore",
            post(restore_document),
        )
        .route("/api/system/storage", get(storage_report))
        .route(
            "/api/data/{table}/import/preview",
            post(import_preview).layer(DefaultBodyLimit::max(IMPORT_BODY_LIMIT)),
        )
        .route(
            "/api/data/{table}/import/commit",
            post(import_commit).layer(DefaultBodyLimit::max(IMPORT_BODY_LIMIT)),
        )
}

const IMPORT_BODY_LIMIT: usize = 25 * 1024 * 1024 + 64 * 1024;

pub(crate) fn map_error(error: DataError) -> ApiError {
    match error {
        DataError::Forbidden | DataError::NotFound => ApiError::not_found(),
        DataError::Conflict(message) => ApiError::conflict("conflict", message),
        DataError::Invalid(message) => {
            ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "invalid", message)
        }
        DataError::BadRequest(message) => ApiError::invalid("invalid", message),
        DataError::Internal => ApiError::internal(),
        DataError::License(message) => {
            ApiError::new(StatusCode::FORBIDDEN, "APP_LICENSE_READ_ONLY", message)
        }
        DataError::Key(message) => {
            ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "unavailable", message)
        }
    }
}

fn upload_error(error: UploadError) -> ApiError {
    match error {
        UploadError::Missing => ApiError::invalid("missing_file", "A file is required"),
        UploadError::TooLarge => ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "too_large",
            "Attachment exceeds the configured size limit",
        ),
        UploadError::Type(message) => {
            ApiError::new(StatusCode::UNSUPPORTED_MEDIA_TYPE, "file_type", message)
        }
        UploadError::Signature => ApiError::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "file_type",
            "Image content does not match its file type",
        ),
        UploadError::Data(error) => map_error(error),
        UploadError::Io => ApiError::internal(),
    }
}

/// Record ids in routes must be positive integers. Anything else is a bad request.
pub(crate) fn positive_id(raw: &str) -> ApiResult<i64> {
    raw.parse::<i64>()
        .ok()
        .filter(|id| *id > 0)
        .ok_or_else(|| ApiError::invalid("invalid_id", "Record id must be a positive integer"))
}

pub(crate) fn now() -> i64 {
    files::now_secs()
}

fn policy<'a>(
    db: &rusqlite::Connection,
    state: &'a AppState,
    caller: &'a Caller,
    grants: &'a PolicyGrants<'a>,
) -> Result<DataPolicy<'a>, DataError> {
    Ok(DataPolicy {
        environment: state.instance.environment,
        owner: caller.is_owner
            && crate::access::account_enabled(db, caller.account_id)
            && crate::auth::store::is_owner(db, caller.account_id)
                .map_err(|_| DataError::Internal)?,
        account_id: caller.account_id,
        email: &caller.email,
        via: ActorVia::Session,
        grants,
    })
}

/// Runs `work` with an engine built from the caller's current grants, in one
/// transaction. Denials keep their audit row, as the data routes do.
pub(crate) async fn with_engine<T: Send + 'static>(
    state: &AppState,
    caller: Caller,
    work: impl FnOnce(&Engine<'_>, &rusqlite::Connection) -> Result<T, DataError> + Send + 'static,
) -> ApiResult<T> {
    let db_state = state.clone();
    state
        .db(move |db| engine_in(db, &db_state, &caller, None, work))
        .await
}

/// [`with_engine`] for work that saves records: their script worker is loaded
/// before the database lock.
async fn with_writer<T: Send + 'static>(
    state: &AppState,
    caller: Caller,
    writes: Vec<(String, WriteOp)>,
    work: impl FnOnce(&Engine<'_>, &rusqlite::Connection) -> Result<T, DataError> + Send + 'static,
) -> ApiResult<T> {
    let db_state = state.clone();
    ready::write(state, &caller.clone(), writes, move |db, ready| {
        engine_in(db, &db_state, &caller, ready, work)
    })
    .await
}

fn engine_in<T>(
    db: &mut rusqlite::Connection,
    state: &AppState,
    caller: &Caller,
    ready: Option<Ready>,
    work: impl FnOnce(&Engine<'_>, &rusqlite::Connection) -> Result<T, DataError>,
) -> ApiResult<T> {
    crate::data::tx::in_transaction(db, |conn| {
        let registry = crate::data::live_registry(&state.instance.state_dir, conn)
            .map_err(|_| DataError::Internal)?;
        let crypto = open_crypto(&state.instance.state_dir, conn)?;
        let grants = PolicyGrants {
            registry: registry.as_ref(),
        };
        let policy = policy(conn, state, caller, &grants)?;
        let mut engine = Engine::new(conn, &registry, &policy, &crypto);
        engine.script_hooks.give(ready);
        work(&engine, conn)
    })
    .map_err(map_error)
}

fn parent_of(table: String, id: String) -> ApiResult<(String, i64)> {
    Ok((table, positive_id(&id)?))
}

async fn list_attachments(
    State(state): State<AppState>,
    caller: Caller,
    Path((table, id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let (table, id) = parent_of(table, id)?;
    let items = with_engine(&state, caller, move |engine, conn| {
        files::ensure_parent(engine, &table, id, false)?;
        files::list(conn, &table, id)
    })
    .await?;
    Ok(Json(json!({ "items": items })))
}

async fn upload_file(
    State(state): State<AppState>,
    caller: Caller,
    Path((table, id)): Path<(String, String)>,
    multipart: Result<Multipart, axum::extract::multipart::MultipartRejection>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let (table, id) = parent_of(table, id)?;
    let actor = caller.email.clone();
    let check_table = table.clone();
    with_engine(&state, caller.clone(), move |engine, _| {
        files::ensure_parent(engine, &check_table, id, true)
    })
    .await?;
    let root = files::root(&state.instance.state_dir);
    let tmp_dir = files::tmp_dir(&root);
    std::fs::create_dir_all(&tmp_dir).map_err(|_| ApiError::internal())?;
    let mut multipart =
        multipart.map_err(|_| ApiError::invalid("multipart", "The upload could not be read"))?;
    let staged = stage_upload(&mut multipart, &tmp_dir)
        .await
        .map_err(upload_error)?;
    let result = finish_upload(&state, caller, table, id, actor, root, staged.clone()).await;
    if result.is_err() {
        let _ = std::fs::remove_file(&staged.path);
    }
    result
}

#[derive(Clone)]
struct Staged {
    path: std::path::PathBuf,
    name: String,
    mime: String,
    sha: String,
    bytes: i64,
}

/// Streams the first file part to a temporary file while hashing it. The size
/// limit is checked on every chunk, before the bytes reach the disk.
async fn stage_upload(
    multipart: &mut Multipart,
    tmp_dir: &std::path::Path,
) -> Result<Staged, UploadError> {
    use sha2::{Digest, Sha256};
    use tokio::io::AsyncWriteExt;
    let mut field = loop {
        match multipart.next_field().await {
            Ok(Some(field)) if field.file_name().is_some() => break field,
            Ok(Some(_)) => continue,
            Ok(None) => return Err(UploadError::Missing),
            Err(error) => {
                return Err(if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
                    UploadError::TooLarge
                } else {
                    UploadError::Missing
                });
            }
        }
    };
    let filename = field.file_name().unwrap_or("").to_string();
    let declared = field
        .content_type()
        .unwrap_or("application/octet-stream")
        .to_string();
    let (name, mime) = files::check_upload(&filename, &declared)?;
    let path = tmp_dir.join(format!("{}.upload", files::new_id()));
    let mut file = tokio::fs::File::create(&path)
        .await
        .map_err(|_| UploadError::Io)?;
    let mut hasher = Sha256::new();
    let mut bytes: u64 = 0;
    let mut head: Vec<u8> = Vec::new();
    let outcome: Result<(), UploadError> = async {
        while let Some(chunk) = field.chunk().await.map_err(|error| {
            if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
                UploadError::TooLarge
            } else {
                UploadError::Io
            }
        })? {
            bytes += chunk.len() as u64;
            if bytes > files::MAX_FILE_BYTES {
                return Err(UploadError::TooLarge);
            }
            if head.len() < 16 {
                head.extend_from_slice(&chunk[..chunk.len().min(16 - head.len())]);
            }
            hasher.update(&chunk);
            file.write_all(&chunk).await.map_err(|_| UploadError::Io)?;
        }
        file.flush().await.map_err(|_| UploadError::Io)?;
        Ok(())
    }
    .await;
    drop(file);
    if let Err(error) = outcome {
        let _ = std::fs::remove_file(&path);
        return Err(error);
    }
    if (mime.starts_with("image/")) && !files::image_matches(&mime, &head) {
        let _ = std::fs::remove_file(&path);
        return Err(UploadError::Signature);
    }
    if bytes == 0 {
        let _ = std::fs::remove_file(&path);
        return Err(UploadError::Missing);
    }
    Ok(Staged {
        path,
        name,
        mime,
        sha: files::hex(&hasher.finalize()),
        bytes: bytes as i64,
    })
}

async fn finish_upload(
    state: &AppState,
    caller: Caller,
    table: String,
    id: i64,
    actor: String,
    root: std::path::PathBuf,
    staged: Staged,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let attachment_id = files::new_id();
    let response_id = attachment_id.clone();
    let name = staged.name.clone();
    let mime = staged.mime.clone();
    let bytes = staged.bytes;
    let original = staged.name.clone();
    with_engine(state, caller, move |engine, conn| {
        files::ensure_parent(engine, &table, id, true)?;
        files::adopt_file(conn, &root, &staged.path, &staged.sha, staged.bytes)?;
        files::insert_file(
            conn,
            &attachment_id,
            &table,
            id,
            &name,
            &original,
            &mime,
            &staged.sha,
            staged.bytes,
            &actor,
        )?;
        Ok(())
    })
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "id": response_id,
            "kind": "file",
            "name": staged.name,
            "mimeType": staged.mime,
            "bytes": bytes,
        })),
    ))
}

async fn add_note(
    State(state): State<AppState>,
    caller: Caller,
    Path((table, id)): Path<(String, String)>,
    body: Option<Json<Value>>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let (table, id) = parent_of(table, id)?;
    let check_table = table.clone();
    with_engine(&state, caller.clone(), move |engine, _| {
        files::ensure_parent(engine, &check_table, id, true)
    })
    .await?;
    let body = body.map(|Json(value)| value).unwrap_or(json!({}));
    let text = body
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if text.is_empty() {
        return Err(ApiError::invalid("invalid", "Note text is required"));
    }
    let name = clamp_name(
        body.get("name").and_then(Value::as_str).unwrap_or("Note"),
        "Note",
    );
    let attachment_id = files::new_id();
    let response_id = attachment_id.clone();
    let actor = caller.email.clone();
    let stored_name = name.clone();
    let stored_text = text.clone();
    with_engine(&state, caller, move |engine, conn| {
        files::ensure_parent(engine, &table, id, true)?;
        files::insert_note(
            conn,
            &attachment_id,
            &table,
            id,
            &stored_name,
            &stored_text,
            &actor,
        )
    })
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({"id": response_id, "kind": "note", "name": name, "text": text})),
    ))
}

async fn add_url(
    State(state): State<AppState>,
    caller: Caller,
    Path((table, id)): Path<(String, String)>,
    body: Option<Json<Value>>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let (table, id) = parent_of(table, id)?;
    let check_table = table.clone();
    with_engine(&state, caller.clone(), move |engine, _| {
        files::ensure_parent(engine, &check_table, id, true)
    })
    .await?;
    let body = body.map(|Json(value)| value).unwrap_or(json!({}));
    let raw = body.get("url").and_then(Value::as_str).unwrap_or("");
    let parsed = url::Url::parse(raw)
        .map_err(|_| ApiError::invalid("invalid", "A valid URL is required"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(ApiError::invalid(
            "invalid",
            "Only HTTP and HTTPS URLs are allowed",
        ));
    }
    let host = parsed.host_str().unwrap_or("").to_string();
    let name = clamp_name(
        body.get("name").and_then(Value::as_str).unwrap_or(&host),
        &host,
    );
    let url = parsed.to_string();
    let attachment_id = files::new_id();
    let response_id = attachment_id.clone();
    let actor = caller.email.clone();
    let stored_name = name.clone();
    let stored_url = url.clone();
    with_engine(&state, caller, move |engine, conn| {
        files::ensure_parent(engine, &table, id, true)?;
        files::insert_url(
            conn,
            &attachment_id,
            &table,
            id,
            &stored_name,
            &stored_url,
            &actor,
        )
    })
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({"id": response_id, "kind": "url", "name": name, "url": url})),
    ))
}

/// Trims, caps at 255 characters and falls back when empty.
fn clamp_name(raw: &str, fallback: &str) -> String {
    let trimmed: String = raw.trim().chars().take(255).collect();
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed
    }
}

/// Looks up a file attachment and checks the caller can read its parent.
async fn file_for_reading(
    state: &AppState,
    caller: Caller,
    attachment_id: String,
) -> ApiResult<files::AttachmentRow> {
    if !files::valid_id(&attachment_id) {
        return Err(ApiError::not_found());
    }
    with_engine(state, caller, move |engine, conn| {
        let row = files::attachment(conn, &attachment_id)?.ok_or(DataError::NotFound)?;
        files::ensure_parent(engine, &row.parent_table, row.parent_id, false)?;
        if row.kind != "file" {
            return Err(DataError::Conflict("This attachment is not a file".into()));
        }
        Ok(row)
    })
    .await
}

async fn read_stored(state: &AppState, sha: String) -> ApiResult<Vec<u8>> {
    let root = files::root(&state.instance.state_dir);
    tokio::task::spawn_blocking(move || files::read_file(&root, &sha))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| {
            ApiError::new(
                StatusCode::GONE,
                "content_missing",
                "Attachment content is missing; contact an administrator",
            )
        })
}

async fn download(
    State(state): State<AppState>,
    caller: Caller,
    Path(attachment_id): Path<String>,
) -> ApiResult<Response> {
    let row = file_for_reading(&state, caller, attachment_id).await?;
    let sha = row.sha.clone().ok_or_else(ApiError::not_found)?;
    let bytes = read_stored(&state, sha).await?;
    let mime = row
        .mime
        .clone()
        .unwrap_or_else(|| "application/octet-stream".into());
    let name = row.original_name.clone().unwrap_or(row.name.clone());
    Ok(file_response(
        bytes,
        &mime,
        &format!(
            "attachment; filename*=UTF-8''{}",
            files::encode_filename(&name)
        ),
    ))
}

async fn preview(
    State(state): State<AppState>,
    caller: Caller,
    Path(attachment_id): Path<String>,
) -> ApiResult<Response> {
    let row = file_for_reading(&state, caller, attachment_id).await?;
    let mime = row.mime.clone().unwrap_or_default();
    if !matches!(mime.as_str(), "image/png" | "image/jpeg" | "image/webp") {
        return Err(ApiError::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "file_type",
            "Only PNG, JPEG and WebP images can be previewed",
        ));
    }
    let sha = row.sha.clone().ok_or_else(ApiError::not_found)?;
    let bytes = read_stored(&state, sha).await?;
    let Some(verified) = files::sniff_image(&bytes).filter(|kind| *kind == mime) else {
        return Err(ApiError::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "file_type",
            "Attachment content does not match a PNG, JPEG or WebP image",
        ));
    };
    Ok(file_response(bytes, verified, "inline"))
}

fn file_response(bytes: Vec<u8>, mime: &str, disposition: &str) -> Response {
    let length = bytes.len();
    let mut response = Response::new(Body::from(bytes));
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(mime).unwrap_or(HeaderValue::from_static("application/octet-stream")),
    );
    headers.insert(header::CONTENT_LENGTH, HeaderValue::from(length));
    if let Ok(value) = HeaderValue::from_str(disposition) {
        headers.insert(header::CONTENT_DISPOSITION, value);
    }
    response
}

async fn delete_attachment(
    State(state): State<AppState>,
    caller: Caller,
    Path(attachment_id): Path<String>,
) -> ApiResult<Json<Value>> {
    if !files::valid_id(&attachment_id) {
        return Err(ApiError::not_found());
    }
    with_engine(&state, caller, move |engine, conn| {
        let row = files::attachment(conn, &attachment_id)?.ok_or(DataError::NotFound)?;
        files::ensure_parent(engine, &row.parent_table, row.parent_id, true)?;
        files::remove_row(conn, &attachment_id, now())
    })
    .await?;
    Ok(Json(json!({"ok": true})))
}

// ----- Generic table export and import ---------------------------------------

use crate::data::exchange::{self as xch, Cell, FileError, Parsed};
use crate::data::query::ListQuery;
use std::collections::HashMap;

fn file_error(error: FileError) -> ApiError {
    match error {
        FileError::Format(message) => ApiError::invalid("format", message),
        FileError::Invalid(message) => {
            ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "invalid", message)
        }
        FileError::TooLarge(message) => {
            ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, "too_large", message)
        }
    }
}

/// The attachment-style file part, read with the import size limit, plus text parts.
struct Upload {
    filename: String,
    bytes: Vec<u8>,
    fields: HashMap<String, String>,
}

async fn read_upload(multipart: &mut Multipart) -> ApiResult<Upload> {
    read_upload_limited(
        multipart,
        xch::IMPORT_FILE_LIMIT,
        "Import file exceeds the 25 MB limit",
    )
    .await
}

/// Reads the file part with a byte limit and a message for when it is exceeded.
async fn read_upload_limited(
    multipart: &mut Multipart,
    limit: u64,
    message: &'static str,
) -> ApiResult<Upload> {
    let mut upload = Upload {
        filename: String::new(),
        bytes: Vec::new(),
        fields: HashMap::new(),
    };
    let mut have_file = false;
    while let Some(mut field) = multipart.next_field().await.map_err(|error| {
        if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
            ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, "too_large", message)
        } else {
            ApiError::invalid("multipart", "The upload could not be read")
        }
    })? {
        if let Some(name) = field.file_name().map(str::to_string) {
            if have_file {
                continue;
            }
            have_file = true;
            upload.filename = name;
            while let Some(chunk) = field
                .chunk()
                .await
                .map_err(|_| ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, "too_large", message))?
            {
                if upload.bytes.len() as u64 + chunk.len() as u64 > limit {
                    return Err(ApiError::new(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        "too_large",
                        message,
                    ));
                }
                upload.bytes.extend_from_slice(&chunk);
            }
        } else if let Some(name) = field.name().map(str::to_string) {
            let text = field
                .text()
                .await
                .map_err(|_| ApiError::invalid("multipart", "The upload could not be read"))?;
            upload.fields.insert(name, text);
        }
    }
    Ok(upload)
}

fn is_xlsx(filename: &str) -> bool {
    filename
        .rsplit_once('.')
        .is_some_and(|(_, ext)| matches!(ext.to_ascii_lowercase().as_str(), "xlsx" | "xls"))
}

/// Parses the uploaded table in a blocking thread, since parsing is CPU work.
async fn parse_upload(upload: Upload) -> ApiResult<Parsed> {
    let xlsx = is_xlsx(&upload.filename);
    tokio::task::spawn_blocking(move || {
        if xlsx {
            xch::parse_xlsx(upload.bytes)
        } else {
            xch::parse_csv(&upload.bytes)
        }
    })
    .await
    .map_err(|_| ApiError::internal())?
    .map_err(file_error)
}

async fn export_table(
    State(state): State<AppState>,
    caller: Caller,
    Path(table): Path<String>,
    Query(params): Query<HashMap<String, String>>,
) -> ApiResult<Response> {
    let base = crate::data::parse_list_query(&params).map_err(map_error)?;
    if params.get("preflight").is_some_and(|value| value == "1") {
        let probe = table.clone();
        let truncated = with_engine(&state, caller, move |engine, _| {
            engine.exists_beyond(&probe, &base, xch::EXPORT_CAP as f64)
        })
        .await?;
        return Ok(Json(json!({ "truncated": truncated, "cap": xch::EXPORT_CAP })).into_response());
    }
    let mut columns = Vec::new();
    let mut rows: Vec<Vec<Cell>> = Vec::new();
    let mut offset = 0;
    let mut truncated = false;
    loop {
        let page_table = table.clone();
        let query = xch::page_query(&base, offset);
        let (cols, records) = with_engine(&state, caller.clone(), move |engine, _| {
            let (records, _) = engine.list(&page_table, &query)?;
            let meta = engine
                .registry
                .table(&page_table)
                .ok_or(DataError::NotFound)?;
            Ok((xch::export_columns(meta, engine.registry), records))
        })
        .await?;
        if columns.is_empty() {
            columns = cols;
        }
        let fetched = records.len() as i64;
        for record in &records {
            rows.push(
                columns
                    .iter()
                    .map(|column| xch::export_cell(column, record.get(&column.name)))
                    .collect(),
            );
        }
        if rows.len() > xch::EXPORT_CAP {
            rows.truncate(xch::EXPORT_CAP);
            truncated = true;
            break;
        }
        offset += fetched;
        if fetched < xch::PAGE_ROWS {
            break;
        }
    }
    let headers: Vec<String> = columns.iter().map(|column| column.label.clone()).collect();
    let xlsx = params.get("format").is_some_and(|value| value == "xlsx");
    let name = table.clone();
    let (body, mime, extension) = tokio::task::spawn_blocking(move || {
        if xlsx {
            xch::write_xlsx(&[(name, headers, rows)]).map(|bytes| {
                (
                    bytes,
                    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
                    "xlsx",
                )
            })
        } else {
            xch::write_csv(&headers, &rows).map(|bytes| (bytes, "text/csv; charset=utf-8", "csv"))
        }
    })
    .await
    .map_err(|_| ApiError::internal())?
    .map_err(file_error)?;
    let mut response = attachment(body, mime, &format!("{table}.{extension}"));
    if truncated {
        response
            .headers_mut()
            .insert("x-emu-export-truncated", HeaderValue::from_static("50000"));
    }
    Ok(response)
}

fn attachment(body: Vec<u8>, mime: &str, filename: &str) -> Response {
    let length = body.len();
    let mut response = Response::new(Body::from(body));
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(mime).unwrap_or(HeaderValue::from_static("application/octet-stream")),
    );
    headers.insert(header::CONTENT_LENGTH, HeaderValue::from(length));
    if let Ok(value) = HeaderValue::from_str(&format!("attachment; filename=\"{filename}\"")) {
        headers.insert(header::CONTENT_DISPOSITION, value);
    }
    response
}

/// Import needs create or update on the table, checked before the body is read.
async fn check_import_access(state: &AppState, caller: Caller, table: String) -> ApiResult<()> {
    with_engine(state, caller, move |engine, _| {
        if xch::may_write(engine, &table) {
            Ok(())
        } else {
            engine.enter(&table, DataOp::Create)?;
            Err(DataError::Forbidden)
        }
    })
    .await
}

async fn import_preview(
    State(state): State<AppState>,
    caller: Caller,
    Path(table): Path<String>,
    multipart: Result<Multipart, axum::extract::multipart::MultipartRejection>,
) -> ApiResult<Json<Value>> {
    check_import_access(&state, caller.clone(), table.clone()).await?;
    let mut multipart =
        multipart.map_err(|_| ApiError::invalid("multipart", "The upload could not be read"))?;
    let upload = read_upload(&mut multipart).await?;
    if upload.bytes.is_empty() {
        return Err(ApiError::invalid("missing_file", "No file uploaded"));
    }
    let parsed = parse_upload(upload).await?;
    let sample: Vec<Value> = parsed
        .rows
        .iter()
        .take(20)
        .map(|row| {
            Value::Object(
                parsed
                    .columns
                    .iter()
                    .zip(row.iter())
                    .map(|(column, cell)| (column.clone(), json!(cell.text())))
                    .collect(),
            )
        })
        .collect();
    let row_count = parsed.rows.len();
    let columns = parsed.columns.clone();
    let mapping = with_engine(&state, caller, move |engine, _| {
        let meta = engine.registry.table(&table).ok_or(DataError::NotFound)?;
        Ok(columns
            .iter()
            .map(|column| json!({"column": column, "field": xch::suggest_field(column, &meta.fields)}))
            .collect::<Vec<_>>())
    })
    .await?;
    Ok(Json(json!({
        "columns": parsed.columns,
        "suggestedMapping": mapping,
        "rowCount": row_count,
        "sampleRows": sample,
    })))
}

async fn import_commit(
    State(state): State<AppState>,
    caller: Caller,
    Path(table): Path<String>,
    multipart: Result<Multipart, axum::extract::multipart::MultipartRejection>,
) -> ApiResult<Json<Value>> {
    check_import_access(&state, caller.clone(), table.clone()).await?;
    let mut multipart =
        multipart.map_err(|_| ApiError::invalid("multipart", "The upload could not be read"))?;
    let mut upload = read_upload(&mut multipart).await?;
    let mapping: HashMap<String, String> = match upload.fields.get("mapping") {
        Some(text) if !text.is_empty() => serde_json::from_str::<Value>(text)
            .ok()
            .and_then(|value| value.as_object().cloned())
            .map(|object| {
                object
                    .into_iter()
                    .filter_map(|(column, field)| field.as_str().map(|f| (column, f.to_string())))
                    .collect()
            })
            .ok_or_else(|| ApiError::invalid("invalid", "mapping must be valid JSON"))?,
        _ => HashMap::new(),
    };
    let upsert = upload
        .fields
        .get("mode")
        .is_some_and(|mode| mode == "upsert");
    let key_field = upload
        .fields
        .get("keyField")
        .cloned()
        .filter(|key| !key.is_empty());
    if upload.bytes.is_empty() {
        return Err(ApiError::invalid("missing_file", "No file uploaded"));
    }
    if upsert && key_field.is_none() {
        return Err(ApiError::invalid(
            "invalid",
            "keyField is required for upsert mode",
        ));
    }
    let needs_update = upsert;
    let check_table = table.clone();
    let key_check = key_field.clone();
    let actor = caller.email.clone();
    let (field_types, job) = with_engine(&state, caller.clone(), move |engine, conn| {
        let meta = engine
            .registry
            .table(&check_table)
            .ok_or(DataError::NotFound)?;
        if let Some(key) = &key_check
            && meta
                .fields
                .iter()
                .any(|field| &field.name == key && field.is_encrypted())
        {
            return Err(DataError::Invalid(
                "Encrypted fields cannot be used as an import key".into(),
            ));
        }
        let app = meta.app.clone().unwrap_or_default();
        let can = |op: DataOp| {
            engine.policy.decide(engine.db, &app, &check_table, op) != crate::access::Decision::Deny
        };
        if !can(DataOp::Create) || (needs_update && !can(DataOp::Update)) {
            engine.enter(
                &check_table,
                if needs_update {
                    DataOp::Update
                } else {
                    DataOp::Create
                },
            )?;
            return Err(DataError::Forbidden);
        }
        // The job starts with the mapping's table, so a change that removes the table
        // ends it like any import, also while the file is still read.
        let job = xch::start_job(conn, "table-import", &check_table, &actor)?;
        Ok((meta.fields.clone(), job))
    })
    .await?;
    let mut guard = JobGuard::new(&state, job.clone());
    guard.unwritten = true;
    let parsed = parse_upload(std::mem::replace(
        &mut upload,
        Upload {
            filename: String::new(),
            bytes: Vec::new(),
            fields: HashMap::new(),
        },
    ))
    .await?;
    let columns = parsed.columns.clone();
    let prepared: Vec<(usize, Result<Value, String>)> = parsed
        .rows
        .iter()
        .enumerate()
        .map(|(index, row)| {
            let mut body = serde_json::Map::new();
            for (column, field_name) in &mapping {
                let Some(field) = field_types.iter().find(|field| &field.name == field_name) else {
                    body.insert(field_name.clone(), Value::Null);
                    continue;
                };
                let cell = columns
                    .iter()
                    .position(|name| name == column)
                    .and_then(|position| row.get(position))
                    .cloned()
                    .unwrap_or(Cell::Empty);
                match xch::coerce(field, &cell) {
                    Ok(value) => {
                        body.insert(field_name.clone(), value);
                    }
                    Err(message) => return (index + 2, Err(message)),
                }
            }
            (index + 2, Ok(Value::Object(body)))
        })
        .collect();
    if prepared.len() > xch::IMPORT_ROW_LIMIT {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid",
            "Import exceeds the row limit",
        ));
    }
    let state_dir = state.instance.state_dir.clone();
    state
        .db(move |db| {
            crate::auth::recheck::seam::run(&state_dir, "table_import", db);
            Ok(())
        })
        .await?;
    if let Some(ended) = ended_job(&state, &job).await? {
        return Err(ended);
    }
    guard.unwritten = false;
    let mut progress = xch::Progress::start("rows");
    let mut failed: Vec<Value> = Vec::new();
    for chunk in prepared.chunks(xch::IMPORT_CHUNK_ROWS) {
        let work: Vec<(usize, Result<Value, String>)> = chunk.to_vec();
        let next_row = chunk
            .last()
            .map_or(progress.next_row, |(row, _)| *row as i64 + 1);
        let before = progress.clone();
        let table = table.clone();
        let key = key_field.clone();
        let job_id = job.clone();
        let mut writes = ready::writes(&table, WriteOp::Create, None);
        if upsert {
            writes.extend(ready::writes(&table, WriteOp::Update, None));
        }
        let written = with_writer(&state, caller.clone(), writes, move |engine, conn| {
            let mut outcomes = Vec::new();
            for (row, body) in work {
                let body = match body {
                    Ok(body) => body,
                    Err(message) => {
                        outcomes.push(Err((row, message)));
                        continue;
                    }
                };
                let result = crate::data::tx::nested(conn, |_| {
                    let existing = match (&key, body.get(key.as_deref().unwrap_or(""))) {
                        (Some(key), Some(value)) if upsert && !value.is_null() => {
                            let text = value
                                .as_str()
                                .map(str::to_string)
                                .unwrap_or_else(|| value.to_string());
                            let query = ListQuery {
                                limit: 1,
                                offset: 0,
                                sort: None,
                                search: None,
                                lookup: false,
                                ids: None,
                                filters: vec![(key.clone(), "eq".into(), text)],
                            };
                            engine.list(&table, &query)?.0.into_iter().next()
                        }
                        _ => None,
                    };
                    match existing {
                        Some(record) => {
                            let id = record.get("id").and_then(Value::as_i64).unwrap_or(0);
                            let mut body = body.as_object().cloned().unwrap_or_default();
                            body.insert(
                                "sys_version".into(),
                                record.get("sys_version").cloned().unwrap_or(json!(1)),
                            );
                            engine.update(&table, id, &Value::Object(body))?;
                            Ok(true)
                        }
                        None => {
                            engine.create(&table, &body)?;
                            Ok(false)
                        }
                    }
                });
                match result {
                    Ok(was_update) => outcomes.push(Ok(was_update)),
                    Err(error) => outcomes.push(Err((row, error.message().to_string()))),
                }
            }
            // The progress of this chunk is saved in the same transaction as its rows.
            let mut after = before;
            for outcome in &outcomes {
                match outcome {
                    Ok(true) => after.updated += 1,
                    Ok(false) => after.inserted += 1,
                    Err(_) => after.skipped += 1,
                }
            }
            after.next_row = next_row;
            xch::save_progress(conn, &job_id, &after).map_err(|_| DataError::Internal)?;
            Ok((outcomes, after))
        })
        .await;
        let (outcomes, after) = match written {
            Ok(written) => written,
            Err(error) => return Err(ended_job(&state, &job).await?.unwrap_or(error)),
        };
        for outcome in outcomes {
            if let Err((row, message)) = outcome {
                failed.push(json!({"row": row, "error": message}));
            }
        }
        progress = after;
    }
    let summary = json!({
        "inserted": progress.inserted,
        "updated": progress.updated,
        "skipped": progress.skipped,
    });
    let finish_summary = summary.clone();
    let finish_id = job.clone();
    let state_dir = state.instance.state_dir.clone();
    let closed = state
        .db(move |db| {
            crate::auth::recheck::seam::run(&state_dir, "import_close", db);
            xch::finish_job(db, &finish_id, "completed", Some(&finish_summary), None)
                .map_err(map_error)
        })
        .await?;
    // The final state is recorded.
    guard.disarm();
    if !closed {
        return Err(ended_job(&state, &job)
            .await?
            .unwrap_or_else(ApiError::internal));
    }
    Ok(Json(json!({
        "jobId": job,
        "inserted": progress.inserted,
        "updated": progress.updated,
        "skipped": failed.len(),
        "failed": failed,
    })))
}

/// Ends its job when the request that runs it ends first, for example when the client
/// goes away or a step fails: as failed, or without a trace when nothing was written
/// yet. Disarm it once the final state is stored.
struct JobGuard {
    state: AppState,
    job: String,
    armed: bool,
    unwritten: bool,
}

impl JobGuard {
    fn new(state: &AppState, job: String) -> Self {
        Self {
            state: state.clone(),
            job,
            armed: true,
            unwritten: false,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for JobGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let state = self.state.clone();
        let job = std::mem::take(&mut self.job);
        let end = if self.unwritten {
            xch::discard_job
        } else {
            xch::interrupt_job
        };
        tokio::spawn(async move {
            let _ = state.db(move |db| end(db, &job).map_err(map_error)).await;
        });
    }
}

// ----- Data entities ---------------------------------------------------------

use crate::data::exchange::{EntityDef, Source};

fn jobs_dir(state: &AppState) -> std::path::PathBuf {
    state.instance.state_dir.join("jobs")
}

/// Staged previews last 24 hours; error files 7 days. Interrupted entity jobs fail.
fn cleanup_entity_jobs(db: &rusqlite::Connection, jobs: &std::path::Path) -> Result<(), DataError> {
    let now = files::now_secs();
    let mut stmt = db
        .prepare(
            "SELECT jobId, inputPath, resultPath, status, createdAt, modifiedAt FROM FW_DataJob
             WHERE type = 'entity-import' AND (inputPath IS NOT NULL OR resultPath IS NOT NULL)",
        )
        .map_err(|_| DataError::Internal)?;
    type JobRow = (String, Option<String>, Option<String>, String, i64, i64);
    let rows: Vec<JobRow> = stmt
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
            ))
        })
        .map_err(|_| DataError::Internal)?
        .collect::<rusqlite::Result<_>>()
        .map_err(|_| DataError::Internal)?;
    for (id, input, result, status, created, modified) in rows {
        if input.is_some() && status == "staged" && created < now - 86_400 {
            db.execute(
                "UPDATE FW_DataJob SET status = 'expired', modifiedAt = ?2 WHERE jobId = ?1",
                rusqlite::params![id, now],
            )
            .map_err(|_| DataError::Internal)?;
            let _ = std::fs::remove_file(jobs.join(format!("{id}.json")));
            db.execute(
                "UPDATE FW_DataJob SET inputPath = NULL WHERE jobId = ?1",
                [&id],
            )
            .map_err(|_| DataError::Internal)?;
        } else if input.is_some() && status != "staged" && status != "running" {
            let _ = std::fs::remove_file(jobs.join(format!("{id}.json")));
            db.execute(
                "UPDATE FW_DataJob SET inputPath = NULL WHERE jobId = ?1",
                [&id],
            )
            .map_err(|_| DataError::Internal)?;
        }
        if result.is_some() && modified < now - 7 * 86_400 {
            let _ = std::fs::remove_file(jobs.join(format!("{id}-errors.csv")));
            db.execute(
                "UPDATE FW_DataJob SET resultPath = NULL WHERE jobId = ?1",
                [&id],
            )
            .map_err(|_| DataError::Internal)?;
        }
    }
    Ok(())
}

/// The entity's definition, or the same 404 as an unknown name.
fn entity_of(engine: &Engine<'_>, name: &str) -> Result<EntityDef, DataError> {
    xch::entity_def(engine.registry, name).ok_or(DataError::NotFound)
}

/// Read access to every table of the entity, checked before any row is read.
fn entity_access(engine: &Engine<'_>, def: &EntityDef, op: DataOp) -> Result<(), DataError> {
    engine.enter(&def.root, op)?;
    for line in &def.lines {
        engine.enter(&line.table, op)?;
    }
    Ok(())
}

async fn export_entity(
    State(state): State<AppState>,
    caller: Caller,
    Path(name): Path<String>,
    Query(params): Query<HashMap<String, String>>,
) -> ApiResult<Response> {
    if params.get("preflight").is_some_and(|value| value == "1") {
        let probe = name.clone();
        let truncated = with_engine(&state, caller, move |engine, _| {
            let def = entity_of(engine, &probe)?;
            entity_access(engine, &def, DataOp::Read)?;
            let probe_query = ListQuery {
                limit: 1,
                offset: 0,
                sort: None,
                search: None,
                lookup: false,
                ids: None,
                filters: Vec::new(),
            };
            engine.exists_beyond(&def.root, &probe_query, xch::EXPORT_CAP as f64)
        })
        .await?;
        return Ok(Json(json!({ "truncated": truncated, "cap": xch::EXPORT_CAP })).into_response());
    }
    let mut sources: Vec<xch::EntitySource> = Vec::new();
    let mut header_count = 0;
    let mut truncated = false;
    let mut offset = 0;
    loop {
        let page_name = name.clone();
        let (page, header_names, line_names) =
            with_engine(&state, caller.clone(), move |engine, _| {
                let def = entity_of(engine, &page_name)?;
                entity_access(engine, &def, DataOp::Read)?;
                let root_meta = engine
                    .registry
                    .table(&def.root)
                    .ok_or(DataError::NotFound)?;
                let headers = xch::root_columns(&def, root_meta);
                let mut line_columns = Vec::new();
                for line in &def.lines {
                    let table = engine
                        .registry
                        .table(&line.table)
                        .ok_or(DataError::NotFound)?;
                    line_columns.push(xch::line_columns(&def, line, root_meta, table));
                }
                let page = xch::export_page(engine, &def, offset, &headers, &line_columns)?;
                let header_names: Vec<String> =
                    headers.iter().map(|field| field.name.clone()).collect();
                let line_names: Vec<(String, Vec<String>)> = def
                    .lines
                    .iter()
                    .zip(line_columns.iter())
                    .map(|(line, columns)| {
                        (
                            line.name.clone(),
                            columns.iter().map(|field| field.name.clone()).collect(),
                        )
                    })
                    .collect();
                Ok((page, header_names, line_names))
            })
            .await?;
        let fetched = page.fetched as i64;
        if sources.is_empty() {
            sources.push(("Header".into(), header_names, Vec::new()));
            for (line_name, columns) in &line_names {
                sources.push((line_name.clone(), columns.clone(), Vec::new()));
            }
        }
        let room = xch::EXPORT_CAP.saturating_sub(header_count);
        let keep = page.headers.len().min(room);
        if page.headers.len() > room {
            truncated = true;
        }
        sources[0].2.extend(page.headers.into_iter().take(keep));
        for (index, rows) in page.lines.into_iter().enumerate() {
            sources[index + 1].2.extend(
                rows.into_iter()
                    .filter(|(header, _)| *header < keep)
                    .map(|(_, cells)| cells),
            );
        }
        header_count += keep;
        if truncated || fetched < xch::PAGE_ROWS {
            break;
        }
        offset += fetched;
    }
    let xlsx = params.get("format").is_none_or(|value| value != "csv");
    let stamp = format_stamp(files::now_secs());
    let entity = name.clone();
    let (body, mime, extension) = tokio::task::spawn_blocking(move || {
        if xlsx {
            let sheets: Vec<xch::Sheet> = sources
                .iter()
                .map(|(sheet, columns, rows)| {
                    (xch::sheet_name_for(sheet), columns.clone(), rows.clone())
                })
                .collect();
            xch::write_entity_xlsx(&sheets).map(|bytes| {
                (
                    bytes,
                    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
                    "xlsx",
                )
            })
        } else {
            xch::write_entity_zip(&entity, &stamp, &sources)
                .map(|bytes| (bytes, "application/zip", "zip"))
        }
    })
    .await
    .map_err(|_| ApiError::internal())?
    .map_err(file_error)?;
    let mut response = attachment(body, mime, &format!("{name}.{extension}"));
    if truncated {
        response
            .headers_mut()
            .insert("x-emu-export-truncated", HeaderValue::from_static("50000"));
    }
    Ok(response)
}

/// An ISO 8601 UTC stamp for export manifests.
fn format_stamp(secs: i64) -> String {
    let (year, month, day) = xch::civil_from_days(secs.div_euclid(86_400));
    let rem = secs.rem_euclid(86_400);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.000Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// The sheets or package sources an upload carries, for this entity.
async fn parse_entity_upload(def: EntityDef, upload: Upload) -> ApiResult<Vec<Source>> {
    let lower = upload.filename.to_ascii_lowercase();
    let wanted: Vec<String> = std::iter::once("Header".to_string())
        .chain(def.lines.iter().map(|line| xch::sheet_name_for(&line.name)))
        .collect();
    tokio::task::spawn_blocking(move || {
        if lower.ends_with(".xls") {
            Err(FileError::Format(
                "Legacy .xls files are not supported; use .xlsx".into(),
            ))
        } else if lower.ends_with(".xlsx") {
            let sources = xch::read_xlsx_sheets(upload.bytes, &wanted)?;
            if sources.iter().any(|source| source.name == "Header") {
                Ok(sources)
            } else {
                Err(FileError::Invalid(
                    "Workbook is missing the Header sheet".into(),
                ))
            }
        } else if lower.ends_with(".zip") {
            xch::read_entity_package(&upload.bytes, &def.name)
        } else {
            Err(FileError::Format(
                "Upload an .xlsx workbook or a CSV ZIP package".into(),
            ))
        }
    })
    .await
    .map_err(|_| ApiError::internal())?
    .map_err(file_error)
}

/// Permission for an import: create and update on every table of the entity, checked up front.
fn entity_write_access(engine: &Engine<'_>, def: &EntityDef) -> Result<(), DataError> {
    let tables =
        std::iter::once(def.root.as_str()).chain(def.lines.iter().map(|line| line.table.as_str()));
    for table in tables {
        if !xch::may_write(engine, table) {
            engine.enter(table, DataOp::Create)?;
            return Err(DataError::Forbidden);
        }
    }
    Ok(())
}

async fn entity_preview(
    State(state): State<AppState>,
    caller: Caller,
    Path(name): Path<String>,
    multipart: Result<Multipart, axum::extract::multipart::MultipartRejection>,
) -> ApiResult<Json<Value>> {
    let check = name.clone();
    // The workspace the definition comes from: only into it is the file staged.
    let (def, stamp) = with_engine(&state, caller.clone(), move |engine, conn| {
        let def = entity_of(engine, &check)?;
        entity_write_access(engine, &def)?;
        let stamp = crate::meta::workspace_stamp(conn).map_err(|_| DataError::Internal)?;
        Ok((def, stamp))
    })
    .await?;
    let mut multipart =
        multipart.map_err(|_| ApiError::invalid("multipart", "The upload could not be read"))?;
    let upload = read_upload(&mut multipart).await?;
    if upload.bytes.is_empty() {
        return Err(ApiError::invalid("missing_file", "No file uploaded"));
    }
    let sources = parse_entity_upload(def.clone(), upload).await?;
    let documents = sources
        .iter()
        .find(|source| source.name == "Header")
        .map(|source| source.rows.len())
        .unwrap_or(0);
    let sample: Vec<Value> = sources
        .iter()
        .find(|source| source.name == "Header")
        .map(|header| {
            header
                .rows
                .iter()
                .take(10)
                .map(|row| {
                    Value::Object(
                        header
                            .columns
                            .iter()
                            .zip(row.iter())
                            .map(|(column, cell)| (column.clone(), json!(cell.text())))
                            .collect(),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    let summary: Vec<Value> = sources
        .iter()
        .map(|source| json!({"name": source.name, "rows": source.rows.len()}))
        .collect();
    let jobs = jobs_dir(&state);
    let staged_value = xch::staged_json(&def.name, &sources);
    let id = files::new_id();
    let path = jobs.join(format!("{id}.json"));
    let write_path = path.clone();
    let bytes = serde_json::to_vec(&staged_value).map_err(|_| ApiError::internal())?;
    tokio::task::spawn_blocking(move || -> std::io::Result<()> {
        std::fs::create_dir_all(write_path.parent().unwrap_or(&jobs))?;
        std::fs::write(&write_path, bytes)
    })
    .await
    .map_err(|_| ApiError::internal())?
    .map_err(|_| ApiError::internal())?;
    let actor = caller.email.clone();
    let entity = def.name.clone();
    let stored_id = id.clone();
    let stored_path = path.to_string_lossy().into_owned();
    let state_dir = state.instance.state_dir.clone();
    state
        .db(move |db| {
            crate::auth::recheck::seam::run(&state_dir, "entity_stage", db);
            if crate::meta::workspace_stamp(db)? != stamp {
                let _ = std::fs::remove_file(&stored_path);
                return Err(ApiError::conflict(
                    "stale_revision",
                    "Workspace changed; upload the file again",
                ));
            }
            cleanup_entity_jobs(db, &jobs_dir_for(&stored_path)).map_err(map_error)?;
            db.execute(
                "INSERT INTO FW_DataJob(jobId, type, entityName, status, requestedBy, inputPath, createdAt, modifiedAt)
                 VALUES(?1, 'entity-import', ?2, 'staged', ?3, ?4, ?5, ?5)",
                rusqlite::params![stored_id, entity, actor, stored_path, files::now_secs()],
            )
            .map(|_| ())
            .map_err(|_| ApiError::internal())
        })
        .await?;
    Ok(Json(json!({
        "previewId": id,
        "entity": def.name,
        "documents": documents,
        "sources": summary,
        "sample": sample,
    })))
}

/// The jobs directory that holds a staged file.
fn jobs_dir_for(path: &str) -> std::path::PathBuf {
    std::path::Path::new(path)
        .parent()
        .map(std::path::Path::to_path_buf)
        .unwrap_or_default()
}

/// Imports one staged entity preview. Each document is one transaction; a
/// failed document is recorded in the error file and rolled back on its own.
async fn entity_commit(
    State(state): State<AppState>,
    caller: Caller,
    Path(name): Path<String>,
    body: Option<Json<Value>>,
) -> ApiResult<Json<Value>> {
    let gone = || ApiError::new(StatusCode::GONE, "gone", "Import preview is unavailable");
    let preview_id = body
        .as_ref()
        .and_then(|Json(value)| value.get("previewId"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let check = name.clone();
    let def = with_engine(&state, caller.clone(), move |engine, _| {
        let def = entity_of(engine, &check)?;
        entity_write_access(engine, &def)?;
        Ok(def)
    })
    .await?;
    if !files::valid_id(&preview_id) {
        return Err(gone());
    }
    let actor = caller.email.clone();
    let claim_id = preview_id.clone();
    let claim_name = name.clone();
    let input = state
        .db(move |db| {
            let row: Option<(String, Option<String>)> = db
                .query_row(
                    "SELECT status, inputPath FROM FW_DataJob
                     WHERE jobId = ?1 AND type = 'entity-import' AND entityName = ?2 AND requestedBy = ?3",
                    rusqlite::params![claim_id, claim_name, actor],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .ok();
            let Some((status, Some(input))) = row else {
                return Err(gone());
            };
            if status != "staged" {
                return Err(gone());
            }
            let claimed = db
                .execute(
                    "UPDATE FW_DataJob SET status = 'running', modifiedAt = ?2 WHERE jobId = ?1 AND status = 'staged'",
                    rusqlite::params![claim_id, files::now_secs()],
                )
                .map_err(|_| ApiError::internal())?;
            if claimed != 1 {
                return Err(gone());
            }
            xch::mark_running(&claim_id);
            Ok(input)
        })
        .await?;
    let job = preview_id.clone();
    let mut guard = JobGuard::new(&state, job.clone());
    let jobs = jobs_dir_for(&input);
    let input_path = std::path::PathBuf::from(&input);
    let staged_text = tokio::task::spawn_blocking(move || std::fs::read(&input_path))
        .await
        .map_err(|_| ApiError::internal())?;
    let staged = staged_text
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|value| xch::read_staged(&value));
    let Some(sources) = staged else {
        finish_entity_job(
            &state,
            &job,
            "failed",
            None,
            Some("The staged file could not be read"),
            None,
        )
        .await?;
        return Err(ended_job(&state, &job)
            .await?
            .unwrap_or_else(ApiError::internal));
    };
    let header = sources
        .iter()
        .find(|source| source.name == "Header")
        .cloned()
        .unwrap_or(Source {
            name: "Header".into(),
            columns: Vec::new(),
            rows: Vec::new(),
        });
    let root_meta_fields = def.clone();
    let prepared = with_engine(&state, caller.clone(), move |engine, _| {
        let root = engine
            .registry
            .table(&root_meta_fields.root)
            .ok_or(DataError::NotFound)?;
        let allowed: Vec<String> = xch::root_columns(&root_meta_fields, root)
            .into_iter()
            .map(|field| field.name)
            .collect();
        let mut documents = Vec::new();
        for (index, cells) in header.rows.iter().enumerate() {
            let key_text: Vec<String> = root_meta_fields
                .business_key
                .iter()
                .map(|key| {
                    header
                        .columns
                        .iter()
                        .position(|column| column == key)
                        .and_then(|position| cells.get(position))
                        .map(Cell::text)
                        .unwrap_or_default()
                })
                .collect();
            let key = root_meta_fields
                .business_key
                .iter()
                .zip(key_text.iter())
                .map(|(field, value)| format!("{field}={value}"))
                .collect::<Vec<_>>()
                .join(",");
            let header_values = xch::row_values(root, &header.columns, cells, &allowed);
            let mut line_values = Vec::new();
            let mut error = None;
            match header_values {
                Err(message) => error = Some(message),
                Ok(values) => {
                    for line in &root_meta_fields.lines {
                        let Some(source) = sources
                            .iter()
                            .find(|source| source.name == xch::sheet_name_for(&line.name))
                        else {
                            continue;
                        };
                        let line_table = engine
                            .registry
                            .table(&line.table)
                            .ok_or(DataError::NotFound)?;
                        let line_allowed: Vec<String> = line
                            .fields
                            .iter()
                            .filter(|field| {
                                line_table
                                    .fields
                                    .iter()
                                    .any(|item| &item.name == *field && !item.is_encrypted())
                            })
                            .cloned()
                            .collect();
                        let mut rows = Vec::new();
                        for row in &source.rows {
                            let matches = root_meta_fields
                                .business_key
                                .iter()
                                .zip(key_text.iter())
                                .all(|(field, wanted)| {
                                    source
                                        .columns
                                        .iter()
                                        .position(|column| column == field)
                                        .and_then(|position| row.get(position))
                                        .map(Cell::text)
                                        .unwrap_or_default()
                                        == *wanted
                                });
                            if matches {
                                match xch::row_values(
                                    line_table,
                                    &source.columns,
                                    row,
                                    &line_allowed,
                                ) {
                                    Ok(value) => rows.push(value),
                                    Err(message) => {
                                        error = Some(message);
                                    }
                                }
                            }
                        }
                        line_values.push((line.clone(), rows));
                    }
                    if error.is_none() {
                        documents.push((index, key.clone(), Ok((values, line_values))));
                        continue;
                    }
                }
            }
            documents.push((index, key, Err(error.unwrap_or_default())));
        }
        Ok(documents)
    })
    .await?;
    let mut totals = xch::DocumentOutcome::default();
    let mut failures: Vec<(usize, String, String)> = Vec::new();
    let mut documents_ok = 0_usize;
    let mut progress = xch::Progress::start("documents");
    for chunk in prepared.chunks(20) {
        let batch: Vec<_> = chunk.to_vec();
        let next_document = chunk
            .last()
            .map_or(progress.next_row, |(index, _, _)| *index as i64 + 2);
        let before = progress.clone();
        let job_id = job.clone();
        let root_def = def.clone();
        let writes = std::iter::once(&def.root)
            .chain(def.lines.iter().map(|line| &line.table))
            .map(|table| (table.clone(), WriteOp::Save))
            .collect();
        let written = with_writer(&state, caller.clone(), writes, move |engine, conn| {
            // The job ends when its app is replaced: nothing goes into the new one.
            let running = xch::job_status(conn, &job_id)?.is_some_and(|(_, s)| s == "running");
            if !running {
                return Err(DataError::Internal);
            }
            let mut out = Vec::new();
            for (index, key, document) in batch {
                match document {
                    Err(message) => out.push((index, key, Err(message))),
                    Ok((values, lines)) => {
                        let result = crate::data::tx::nested(conn, |_| {
                            xch::import_document(engine, &root_def, &values, &lines)
                        });
                        out.push(match result {
                            Ok(outcome) => (index, key, Ok(outcome)),
                            Err(error) => (index, key, Err(error.message().to_string())),
                        });
                    }
                }
            }
            // The progress of this chunk is saved in the same transaction as its documents.
            let mut after = before;
            for (_, _, result) in &out {
                match result {
                    Ok(outcome) => {
                        after.inserted += outcome.inserted;
                        after.updated += outcome.updated;
                    }
                    Err(_) => after.skipped += 1,
                }
            }
            after.next_row = next_document;
            xch::save_progress(conn, &job_id, &after).map_err(|_| DataError::Internal)?;
            Ok((out, after))
        })
        .await;
        let (results, after) = match written {
            Ok(written) => written,
            Err(error) => return Err(ended_job(&state, &job).await?.unwrap_or(error)),
        };
        for (index, key, result) in results {
            match result {
                Ok(outcome) => {
                    documents_ok += 1;
                    totals.inserted += outcome.inserted;
                    totals.updated += outcome.updated;
                    totals.line_inserted += outcome.line_inserted;
                    totals.line_updated += outcome.line_updated;
                }
                Err(message) => failures.push((index, key, message)),
            }
        }
        progress = after;
    }
    let _ = documents_ok;
    let error_file = if failures.is_empty() {
        None
    } else {
        let mut writer = csv::Writer::from_writer(Vec::new());
        writer
            .write_record(["document", "key", "error"])
            .map_err(|_| ApiError::internal())?;
        for (index, key, message) in &failures {
            writer
                .write_record([
                    (index + 1).to_string(),
                    xch::safe_text(key),
                    xch::safe_text(message),
                ])
                .map_err(|_| ApiError::internal())?;
        }
        let bytes = writer.into_inner().map_err(|_| ApiError::internal())?;
        let path = jobs.join(format!("{job}-errors.csv"));
        let target = path.clone();
        tokio::task::spawn_blocking(move || std::fs::write(&target, bytes))
            .await
            .map_err(|_| ApiError::internal())?
            .map_err(|_| ApiError::internal())?;
        Some(path.to_string_lossy().into_owned())
    };
    let summary = json!({
        "inserted": totals.inserted,
        "updated": totals.updated,
        "linesInserted": totals.line_inserted,
        "linesUpdated": totals.line_updated,
        "failed": failures.len(),
    });
    let closed = finish_entity_job(
        &state,
        &job,
        "completed",
        Some(&summary),
        None,
        error_file.as_deref(),
    )
    .await?;
    guard.disarm();
    if !closed {
        return Err(ended_job(&state, &job)
            .await?
            .unwrap_or_else(ApiError::internal));
    }
    let error_link =
        (!failures.is_empty()).then(|| format!("/api/data-entities/jobs/{job}/errors"));
    Ok(Json(json!({
        "jobId": job,
        "inserted": totals.inserted,
        "updated": totals.updated,
        "linesInserted": totals.line_inserted,
        "linesUpdated": totals.line_updated,
        "failed": failures.len(),
        "errorFile": error_link,
    })))
}

/// The answer for a job that something else ended while it was being written.
async fn ended_job(state: &AppState, job: &str) -> ApiResult<Option<ApiError>> {
    let id = job.to_string();
    state
        .db(move |db| {
            let (status, error): (String, Option<String>) = db.query_row(
                "SELECT status, error FROM FW_DataJob WHERE jobId = ?1",
                [&id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            Ok((status != "running").then(|| {
                ApiError::conflict(
                    "stale_revision",
                    format!(
                        "Workspace changed; the import stopped. {}",
                        error.unwrap_or_default()
                    ),
                )
            }))
        })
        .await
}

/// Ends an entity job, removes its staged input, and records the error file path.
/// False when something else ended the job first; only its files are removed then.
async fn finish_entity_job(
    state: &AppState,
    job: &str,
    status: &str,
    summary: Option<&Value>,
    error: Option<&str>,
    result: Option<&str>,
) -> ApiResult<bool> {
    let id = job.to_string();
    let status = status.to_string();
    let summary = summary.cloned();
    let error = error.map(str::to_string);
    let result = result.map(str::to_string);
    let jobs = jobs_dir(state);
    let state_dir = state.instance.state_dir.clone();
    state
        .db(move |db| {
            crate::auth::recheck::seam::run(&state_dir, "import_close", db);
            let closed = xch::finish_job(db, &id, &status, summary.as_ref(), error.as_deref())
                .map_err(map_error)?;
            if !closed && let Some(unused) = &result {
                let _ = std::fs::remove_file(unused);
            }
            let result = result.filter(|_| closed);
            db.execute(
                "UPDATE FW_DataJob SET resultPath = ?2, inputPath = NULL WHERE jobId = ?1",
                rusqlite::params![id, result],
            )
            .map_err(|_| ApiError::internal())?;
            let _ = std::fs::remove_file(jobs.join(format!("{id}.json")));
            Ok(closed)
        })
        .await
}

async fn entity_errors(
    State(state): State<AppState>,
    caller: Caller,
    Path(job_id): Path<String>,
) -> ApiResult<Response> {
    let missing = || {
        ApiError::new(
            StatusCode::NOT_FOUND,
            "not_found",
            "Error file was not found",
        )
    };
    if !files::valid_id(&job_id) {
        return Err(missing());
    }
    let actor = caller.email.clone();
    let id = job_id.clone();
    let jobs = jobs_dir(&state);
    let has_file = state
        .db(move |db| {
            cleanup_entity_jobs(db, &jobs).map_err(map_error)?;
            let result: Option<String> = db
                .query_row(
                    "SELECT resultPath FROM FW_DataJob WHERE jobId = ?1 AND requestedBy = ?2 AND type = 'entity-import'",
                    rusqlite::params![id, actor],
                    |row| row.get(0),
                )
                .ok()
                .flatten();
            Ok(result.is_some())
        })
        .await?;
    if !has_file {
        return Err(missing());
    }
    let path = jobs_dir(&state).join(format!("{job_id}-errors.csv"));
    let bytes = tokio::task::spawn_blocking(move || std::fs::read(path))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::internal())?;
    let mut response = Response::new(Body::from(bytes.clone()));
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/csv; charset=utf-8"),
    );
    headers.insert(header::CONTENT_LENGTH, HeaderValue::from(bytes.len()));
    if let Ok(value) =
        HeaderValue::from_str(&format!("attachment; filename=\"{job_id}-errors.csv\""))
    {
        headers.insert(header::CONTENT_DISPOSITION, value);
    }
    Ok(response)
}

// ---- App data (P7 part 4). Every route is Master Admin only (route class Owner). ----

/// Upload limit for an app data package: 512 MB, plus room for the multipart framing.
const APP_DATA_BODY_LIMIT: usize = 512 * 1024 * 1024 + 64 * 1024;

fn app_data_registry(
    state: &AppState,
    db: &rusqlite::Connection,
) -> ApiResult<std::sync::Arc<crate::meta::Registry>> {
    crate::data::live_registry(&state.instance.state_dir, db).map_err(|_| ApiError::internal())
}

fn unknown_app(app: &str) -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "not_found",
        format!("Unknown app '{app}'"),
    )
}

async fn app_data_list(State(state): State<AppState>, _caller: Caller) -> ApiResult<Json<Value>> {
    let db_state = state.clone();
    state
        .db(move |db| {
            let registry = app_data_registry(&db_state, db)?;
            let mut apps = Vec::new();
            for app in registry.loaded_apps() {
                if app.name == "system" {
                    continue;
                }
                let mut tables = Vec::new();
                let mut total = 0_i64;
                for name in crate::data::appdata::owned_tables(&registry, &app.name) {
                    let rows = crate::data::appdata::row_count(db, &name).map_err(map_error)?;
                    total += rows;
                    let label = registry
                        .table(&name)
                        .and_then(|table| table.label.clone())
                        .unwrap_or_else(|| name.clone());
                    tables.push(json!({"name": name, "label": label, "rows": rows}));
                }
                let last = crate::data::appdata::recent_operation(db, &app.name).map_err(map_error)?;
                apps.push(json!({
                    "name": app.name,
                    "label": app.label.clone().unwrap_or_else(|| app.name.clone()),
                    "tables": tables,
                    "totalRows": total,
                    "lastOperation": last.map(|(at, action)| json!({"createdAt": at, "action": action})),
                }));
            }
            Ok(Json(json!({"apps": apps})))
        })
        .await
}

async fn app_data_export(
    State(state): State<AppState>,
    caller: Caller,
    Path(app): Path<String>,
) -> ApiResult<Response> {
    let now = files::now_secs();
    let actor = caller.email.clone();
    let db_state = state.clone();
    let name = app.clone();
    let bytes = state
        .db(move |db| {
            let registry = app_data_registry(&db_state, db)?;
            if !crate::data::appdata::app_known(&registry, &name) {
                return Err(unknown_app(&name));
            }
            let crypto = open_crypto(&db_state.instance.state_dir, db).map_err(map_error)?;
            let bytes = crate::data::appdata::export(db, &registry, &name, crypto.key_id(), now)
                .map_err(map_error)?;
            let tables = crate::data::appdata::owned_tables(&registry, &name);
            crate::data::appdata::audit(
                db,
                &name,
                "export",
                &json!({"tables": tables}),
                &actor,
                now,
            )
            .map_err(map_error)?;
            Ok(bytes)
        })
        .await?;
    let stamp = format_stamp(now).replace([':', '.'], "-");
    let mut response = Response::new(Body::from(bytes.clone()));
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/zip"),
    );
    headers.insert(header::CONTENT_LENGTH, HeaderValue::from(bytes.len()));
    if let Ok(value) = HeaderValue::from_str(&format!(
        "attachment; filename=\"{app}-{stamp}.emuappdata\""
    )) {
        headers.insert(header::CONTENT_DISPOSITION, value);
    }
    Ok(response)
}

async fn app_data_preview(
    State(state): State<AppState>,
    caller: Caller,
    Path(app): Path<String>,
    multipart: Result<Multipart, axum::extract::multipart::MultipartRejection>,
) -> ApiResult<Json<Value>> {
    let mut multipart =
        multipart.map_err(|_| ApiError::invalid("multipart", "The upload could not be read"))?;
    let upload = read_upload_limited(
        &mut multipart,
        crate::data::appdata::MAX_PACKAGE_BYTES,
        "request file too large",
    )
    .await?;
    if upload.bytes.is_empty() {
        return Err(ApiError::invalid(
            "missing_file",
            "No app data package uploaded",
        ));
    }
    let now = files::now_secs();
    let account = caller.account_id;
    let db_state = state.clone();
    state
        .db(move |db| {
            let registry = app_data_registry(&db_state, db)?;
            if !crate::data::appdata::app_known(&registry, &app) {
                return Err(unknown_app(&app));
            }
            let crypto = open_crypto(&db_state.instance.state_dir, db).map_err(map_error)?;
            let package =
                crate::data::appdata::parse(db, &registry, &app, crypto.key_id(), &upload.bytes)
                    .map_err(file_error)?;
            let tables = crate::data::appdata::preview_summary(db, &package).map_err(map_error)?;
            let (id, expires) =
                crate::data::appdata::store_preview(db, account, &app, &upload.bytes, now)
                    .map_err(map_error)?;
            Ok(Json(json!({
                "previewId": id,
                "expiresAt": crate::data::record::format_utc_public(expires, 0),
                "app": app,
                "frameworkVersion": package.frame_version,
                "exportedAt": package.exported_at,
                "tables": tables,
                "encryptionKeyMatches": package.encryption_key_matches,
                "unreadableFields": package.unreadable_fields,
                "warnings": [crate::data::appdata::warning()],
            })))
        })
        .await
}

async fn app_data_replace(
    State(state): State<AppState>,
    caller: Caller,
    Path(app): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let confirmation = body
        .get("confirmation")
        .and_then(Value::as_str)
        .unwrap_or("");
    if confirmation != app {
        return Err(ApiError::invalid(
            "confirmation",
            format!("Type '{app}' to confirm replacement"),
        ));
    }
    let preview_id = body
        .get("previewId")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let clear_unreadable = body
        .get("clearUnreadableFields")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let now = files::now_secs();
    let account = caller.account_id;
    let actor = caller.email.clone();
    let db_state = state.clone();
    state
        .db(move |db| {
            let registry = app_data_registry(&db_state, db)?;
            if !crate::data::appdata::app_known(&registry, &app) {
                return Err(unknown_app(&app));
            }
            let gone = || ApiError::new(StatusCode::GONE, "gone", "Preview expired; upload the package again");
            if !files::valid_id(&preview_id) {
                return Err(gone());
            }
            let payload = crate::data::appdata::take_preview(db, &preview_id, account, &app, now)
                .map_err(map_error)?
                .ok_or_else(gone)?;
            let crypto = open_crypto(&db_state.instance.state_dir, db).map_err(map_error)?;
            let package = crate::data::appdata::parse(db, &registry, &app, crypto.key_id(), &payload)
                .map_err(file_error)?;
            // A package whose encrypted values this instance cannot read is stored with those
            // fields empty, and only after the caller has said so. The preview is kept on refusal.
            if !package.unreadable_fields.is_empty() && !clear_unreadable {
                return Err(ApiError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "unreadable_fields",
                    format!(
                        "{} encrypted field(s) cannot be read from this package and will be stored empty: {}. Confirm with clearUnreadableFields",
                        package.unreadable_fields.len(),
                        package.unreadable_fields.join(", ")
                    ),
                ));
            }
            let report = crate::data::in_transaction(db, |conn| {
                crate::data::appdata::replace(conn, &registry, &app, &package, "replace", &actor, now)
            })
            .map_err(map_error)?;
            crate::data::appdata::drop_preview(db, &preview_id).map_err(map_error)?;
            Ok(Json(json!({
                "ok": true,
                "app": app,
                "tables": report
                    .iter()
                    .map(|(name, deleted, inserted)| json!({"name": name, "deleted": deleted, "inserted": inserted}))
                    .collect::<Vec<_>>(),
            })))
        })
        .await
}

async fn app_data_delete(
    State(state): State<AppState>,
    caller: Caller,
    Path(app): Path<String>,
    body: Option<Json<Value>>,
) -> ApiResult<Json<Value>> {
    let confirmation = body
        .as_ref()
        .and_then(|Json(value)| value.get("confirmation"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let now = files::now_secs();
    let actor = caller.email.clone();
    let db_state = state.clone();
    state
        .db(move |db| {
            let registry = app_data_registry(&db_state, db)?;
            if !crate::data::appdata::app_known(&registry, &app) {
                return Err(unknown_app(&app));
            }
            if confirmation != app {
                return Err(ApiError::invalid(
                    "confirmation",
                    format!("Type '{app}' to confirm permanent deletion"),
                ));
            }
            let blockers = crate::data::appdata::delete_blockers(db, &registry, &app).map_err(map_error)?;
            if !blockers.is_empty() {
                return Err(map_error(DataError::Conflict(format!(
                    "Other apps still reference this data: {}",
                    blockers.join(", ")
                ))));
            }
            let empty = crate::data::appdata::Package {
                frame_version: String::new(),
                exported_at: String::new(),
                tables: Vec::new(),
                encryption_key_matches: true,
                unreadable_fields: Vec::new(),
            };
            let report = crate::data::in_transaction(db, |conn| {
                crate::data::appdata::replace(conn, &registry, &app, &empty, "delete", &actor, now)
            })
            .map_err(map_error)?;
            Ok(Json(json!({
                "ok": true,
                "app": app,
                "tables": report
                    .iter()
                    .map(|(name, deleted, _)| json!({"name": name, "deleted": deleted, "inserted": 0}))
                    .collect::<Vec<_>>(),
            })))
        })
        .await
}

// ---- Archive, data jobs and storage (P7 part 5). Master Admin only (route class Owner). ----

/// Entities with a run in progress in this process.
static ARCHIVE_RUNNING: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
/// Starts the background work of this process: jobs left running by an earlier
/// process become failed, then the hourly archive schedule runs, and unused files are
/// deleted once a day. `instance serve`
/// calls this once, before it serves requests. No request starts it, and no
/// second scheduler process is used. A failure is logged and does not stop the server.
pub fn start_background(state: &AppState) {
    super::sweep::start(state);
    let scheduled = state.clone();
    tokio::spawn(async move {
        match scheduled
            .db(|db| xch::recover_jobs(db).map_err(map_error))
            .await
        {
            Ok(count) => {
                if count > 0 {
                    eprintln!("Formalys: {count} interrupted job(s) marked failed");
                }
            }
            Err(_) => eprintln!("Formalys: could not recover interrupted jobs"),
        }
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(60 * 60)).await;
            scheduled_pass(&scheduled).await;
        }
    });
}

pub async fn scheduled_pass(state: &AppState) {
    let db_state = state.clone();
    let now = files::now_secs();
    let due = state
        .db(move |db| {
            let registry = app_data_registry(&db_state, db)?;
            let names: Vec<String> = crate::data::archive::list_policies(db)
                .map_err(map_error)?
                .iter()
                .filter_map(|row| {
                    row.get("entityName")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
                .collect();
            let mut out = Vec::new();
            for name in names {
                let loaded = crate::data::archive::load_policy(db, &name).map_err(map_error)?;
                if let Some((policy, last)) =
                    loaded.filter(|_| registry.data_entity(&name).is_some())
                    && crate::data::archive::run_due(&policy, last, now)
                {
                    // The schedule runs for the current Master Admin, so an owner
                    // transfer does not stop it.
                    let grantor: String = db
                        .query_row(
                            "SELECT a.email FROM FW_InstanceOwner o \
                             JOIN FW_Account a ON a.id = o.account_id WHERE o.id = 1",
                            [],
                            |row| row.get(0),
                        )
                        .map_err(|_| ApiError::internal())?;
                    out.push((name, grantor));
                }
            }
            Ok(out)
        })
        .await
        .unwrap_or_default();
    for (entity, grantor) in due {
        let _ = run_entity(state, &entity, "archive-scheduler", &grantor).await;
    }
}

/// One scheduled run of an entity, for the account `grantor`. The
/// grantor's rights are read again inside each archiving transaction.
pub async fn run_scheduled_entity(
    state: &AppState,
    entity: &str,
    grantor: &str,
) -> ApiResult<Value> {
    run_entity(state, entity, "archive-scheduler", grantor).await
}

fn archive_entity_check(registry: &crate::meta::Registry, name: &str) -> ApiResult<()> {
    let meta = registry.data_entity(name).ok_or_else(|| {
        ApiError::new(
            StatusCode::NOT_FOUND,
            "not_found",
            format!("Unknown data entity '{name}'"),
        )
    })?;
    if meta.archive_eligible != Some(true) {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid",
            format!("Data Entity '{name}' is not eligible for archive"),
        ));
    }
    Ok(())
}

async fn archive_policies(State(state): State<AppState>, caller: Caller) -> ApiResult<Json<Value>> {
    let db_state = state.clone();
    let account = caller.account_id;
    state
        .db(move |db| {
            let registry = app_data_registry(&db_state, db)?;
            // Labels follow the caller's locale, as Emu's localizeArchiveEntities does, with the
            // same fallback chain as every other resource. The stored label, then the name, is last.
            let locale: String = db
                .query_row(
                    "SELECT locale FROM FW_Account WHERE id = ?1",
                    [account],
                    |row| row.get(0),
                )
                .unwrap_or_else(|_| "en".into());
            let resolver = crate::meta::LocaleResolver::new(&registry);
            let eligible: Vec<Value> = registry
                .all_data_entities()
                .into_iter()
                .filter(|entity| entity.archive_eligible == Some(true))
                .map(|entity| {
                    let key = format!("dataEntity.{}.label", entity.name);
                    let translated = resolver.resolve(&key, entity.app.as_deref(), &locale);
                    json!({
                        "name": entity.name,
                        "label": translated
                            .or_else(|| entity.label.clone())
                            .unwrap_or_else(|| entity.name.clone()),
                        "businessDateField": entity.business_date_field,
                    })
                })
                .collect();
            let policies = crate::data::archive::list_policies(db).map_err(map_error)?;
            Ok(Json(
                json!({"eligibleEntities": eligible, "policies": policies}),
            ))
        })
        .await
}

async fn data_jobs(
    State(state): State<AppState>,
    _caller: Caller,
    Query(params): Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let kind = params.get("type").cloned();
    let limit = params
        .get("limit")
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite())
        .map(|value| value.trunc() as i64)
        .unwrap_or(100)
        .clamp(1, 500);
    state
        .db(move |db| {
            let mut stmt = db
                .prepare(
                    "SELECT jobId, type, entityName, status, requestedBy, summaryJson, error, createdAt, modifiedAt
                     FROM FW_DataJob WHERE (?1 IS NULL OR type = ?1) ORDER BY createdAt DESC, jobId LIMIT ?2",
                )
                .map_err(|_| ApiError::internal())?;
            let items = stmt
                .query_map(rusqlite::params![kind, limit], |row| {
                    let summary: Option<String> = row.get(5)?;
                    Ok(json!({
                        "jobId": row.get::<_, String>(0)?,
                        "type": row.get::<_, String>(1)?,
                        "entityName": row.get::<_, String>(2)?,
                        "status": row.get::<_, String>(3)?,
                        "requestedBy": row.get::<_, String>(4)?,
                        "summaryJson": summary,
                        "error": row.get::<_, Option<String>>(6)?,
                        "createdAt": row.get::<_, i64>(7)?,
                        "modifiedAt": row.get::<_, i64>(8)?,
                    }))
                })
                .map_err(|_| ApiError::internal())?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(|_| ApiError::internal())?;
            Ok(Json(json!({"items": items})))
        })
        .await
}

async fn put_policy(
    State(state): State<AppState>,
    caller: Caller,
    Path(entity): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let actor = caller.email.clone();
    let now = files::now_secs();
    let db_state = state.clone();
    state
        .db(move |db| {
            let registry = app_data_registry(&db_state, db)?;
            archive_entity_check(&registry, &entity)?;
            let policy = crate::data::archive::validate_policy(&registry, &entity, &body)
                .map_err(map_error)?;
            crate::data::archive::save_policy(db, &policy, &actor, now).map_err(map_error)?;
            Ok(Json(json!({
                "ok": true,
                "entity": policy.entity,
                "enabled": policy.enabled,
                "businessDateField": policy.business_date_field,
                "ageDays": policy.age_days,
                "batchSize": policy.batch_size,
                "includeAttachments": policy.include_attachments,
                "schedule": policy.schedule,
                "weekday": policy.weekday,
                "timezone": policy.timezone,
            })))
        })
        .await
}

async fn delete_policy(
    State(state): State<AppState>,
    _caller: Caller,
    Path(entity): Path<String>,
) -> ApiResult<Json<Value>> {
    state
        .db(move |db| {
            db.execute(
                "DELETE FROM FW_ArchivePolicy WHERE entityName = ?1",
                [&entity],
            )
            .map_err(|_| ApiError::internal())?;
            Ok(Json(json!({"ok": true})))
        })
        .await
}

async fn policy_preview(
    State(state): State<AppState>,
    _caller: Caller,
    Path(entity): Path<String>,
) -> ApiResult<Json<Value>> {
    let db_state = state.clone();
    let now = files::now_secs();
    state
        .db(move |db| {
            let registry = app_data_registry(&db_state, db)?;
            archive_entity_check(&registry, &entity)?;
            let (policy, _) = crate::data::archive::load_policy(db, &entity)
                .map_err(map_error)?
                .ok_or_else(|| {
                    ApiError::conflict("conflict", "No archive policy exists for this entity")
                })?;
            let value = crate::data::archive::preview(db, &registry, &entity, &policy, now)
                .map_err(map_error)?;
            Ok(Json(value))
        })
        .await
}

async fn run_policy(
    State(state): State<AppState>,
    caller: Caller,
    Path(entity): Path<String>,
) -> ApiResult<Json<Value>> {
    let actor = caller.email.clone();
    run_entity(&state, &entity, &actor, &actor).await.map(Json)
}

/// Releases the entity's run slot on drop, whatever the outcome.
struct RunSlot(String);

impl Drop for RunSlot {
    fn drop(&mut self) {
        if let Ok(mut running) = ARCHIVE_RUNNING.lock() {
            running.retain(|name| name != &self.0);
        }
    }
}

/// One archive run for an entity: a single batch of the oldest eligible documents.
/// Each document is archived in its own short transaction. Failures are collected.
async fn run_entity(
    state: &AppState,
    entity: &str,
    actor: &str,
    grantor: &str,
) -> ApiResult<Value> {
    let claim = entity.to_string();
    let who = actor.to_string();
    let db_state = state.clone();
    let now = files::now_secs();
    // One run at a time per entity and per instance directory.
    let slot_key = format!("{}::{entity}", state.instance.state_dir.display());
    let (policy, job, ids) = state
        .db(move |db| {
            let registry = app_data_registry(&db_state, db)?;
            archive_entity_check(&registry, &claim)?;
            let policy = match crate::data::archive::load_policy(db, &claim).map_err(map_error)? {
                Some((policy, _)) if policy.enabled => policy,
                _ => {
                    return Err(ApiError::conflict(
                        "conflict",
                        "An enabled archive policy is required",
                    ));
                }
            };
            {
                let mut running = ARCHIVE_RUNNING.lock().map_err(|_| ApiError::internal())?;
                if running.iter().any(|name| name == &slot_key) {
                    return Err(ApiError::conflict(
                        "conflict",
                        "Archive already running for this entity",
                    ));
                }
                running.push(slot_key.clone());
            }
            let slot = RunSlot(slot_key.clone());
            let job = xch::start_job(db, "archive", &claim, &who).map_err(map_error)?;
            let ids =
                crate::data::archive::candidates(db, &registry, &policy, now).map_err(map_error)?;
            std::mem::forget(slot);
            Ok((policy, job, ids))
        })
        .await?;
    // The slot is released when the run ends; the closure above forgot its guard on success.
    let _release = RunSlot(format!("{}::{entity}", state.instance.state_dir.display()));
    let (mut archived, mut skipped, mut failed) = (0_i64, 0_i64, 0_i64);
    let mut errors: Vec<Value> = Vec::new();
    for id in &ids {
        let policy_copy = policy.clone();
        let who = actor.to_string();
        let grantor_copy = grantor.to_string();
        let state_dir = state.instance.state_dir.clone();
        let id = *id;
        let outcome = state
            .db(move |db| {
                Ok(crate::data::archive::archive_one(
                    db,
                    &state_dir,
                    &policy_copy,
                    id,
                    &who,
                    &grantor_copy,
                    files::now_secs(),
                ))
            })
            .await;
        match outcome {
            Ok(Ok(crate::data::archive::Outcome::Archived)) => archived += 1,
            Ok(Ok(crate::data::archive::Outcome::Skipped)) => skipped += 1,
            Ok(Ok(crate::data::archive::Outcome::Failed(key, error))) => {
                failed += 1;
                errors.push(json!({"key": key, "error": error}));
            }
            Ok(Err(DataError::Forbidden)) => {
                // The grantor lost the rights: nothing else in this run may archive.
                failed += 1;
                errors.push(
                    json!({"error": "The schedule's account no longer has the rights to archive"}),
                );
                break;
            }
            Ok(Err(error)) => {
                failed += 1;
                let error = map_error(error);
                errors.push(json!({"key": id.to_string(), "error": error.message}));
            }
            Err(error) => {
                failed += 1;
                errors.push(json!({"key": id.to_string(), "error": error.message.clone()}));
            }
        }
    }
    let summary = json!({
        "considered": ids.len(),
        "archived": archived,
        "skipped": skipped,
        "failed": failed,
        "errors": errors,
    });
    let finish_job = job.clone();
    let finish_entity = entity.to_string();
    let finish_summary = summary.clone();
    state
        .db(move |db| {
            xch::finish_job(db, &finish_job, "completed", Some(&finish_summary), None)
                .map_err(map_error)?;
            db.execute(
                "UPDATE FW_ArchivePolicy SET lastRunAt = ?2 WHERE entityName = ?1",
                rusqlite::params![
                    finish_entity,
                    crate::data::archive::run_time_text(files::now_secs())
                ],
            )
            .map_err(|_| ApiError::internal())?;
            Ok(())
        })
        .await?;
    Ok(json!({
        "jobId": job,
        "considered": ids.len(),
        "archived": archived,
        "skipped": skipped,
        "failed": failed,
        "errors": errors,
    }))
}

async fn archive_documents(
    State(state): State<AppState>,
    _caller: Caller,
    Query(params): Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let limit = params
        .get("limit")
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite())
        .map(|value| value.trunc() as i64)
        .unwrap_or(100)
        .clamp(1, 500);
    state
        .db(move |db| {
            let items = crate::data::archive::list_documents(db, limit).map_err(map_error)?;
            Ok(Json(json!({"items": items})))
        })
        .await
}

async fn archive_document(
    State(state): State<AppState>,
    _caller: Caller,
    Path(archive_id): Path<String>,
) -> ApiResult<Json<Value>> {
    let state_dir = state.instance.state_dir.clone();
    state
        .db(move |db| {
            if !files::valid_id(&archive_id) {
                return Err(ApiError::new(
                    StatusCode::NOT_FOUND,
                    "not_found",
                    "Archived document was not found",
                ));
            }
            let stored = crate::data::archive::read_document(db, &state_dir, &archive_id)
                .map_err(map_error)?
                .ok_or_else(|| {
                    ApiError::new(
                        StatusCode::NOT_FOUND,
                        "not_found",
                        "Archived document was not found",
                    )
                })?;
            Ok(Json(stored.payload))
        })
        .await
}

async fn archive_document_file(
    State(state): State<AppState>,
    _caller: Caller,
    Path((archive_id, attachment_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    let state_dir = state.instance.state_dir.clone();
    let missing = || {
        ApiError::new(
            StatusCode::NOT_FOUND,
            "not_found",
            "Archived file was not found",
        )
    };
    let (rel, mime, name) = state
        .db(move |db| {
            if !files::valid_id(&archive_id) {
                return Err(ApiError::new(
                    StatusCode::NOT_FOUND,
                    "not_found",
                    "Archived document was not found",
                ));
            }
            let stored = crate::data::archive::read_document(db, &state_dir, &archive_id)
                .map_err(map_error)?
                .ok_or_else(|| {
                    ApiError::new(
                        StatusCode::NOT_FOUND,
                        "not_found",
                        "Archived document was not found",
                    )
                })?;
            let item = stored
                .payload
                .get("attachments")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .find(|item| {
                    item.get("archivedId").and_then(Value::as_str) == Some(attachment_id.as_str())
                })
                .cloned()
                .ok_or_else(missing)?;
            let rel = item
                .get("archivedBlob")
                .and_then(Value::as_str)
                .map(str::to_string)
                .ok_or_else(missing)?;
            let mime = item
                .get("mimeType")
                .and_then(Value::as_str)
                .unwrap_or("application/octet-stream")
                .to_string();
            let name = item
                .get("originalName")
                .or_else(|| item.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("file")
                .to_string();
            Ok((rel, mime, name))
        })
        .await?;
    let state_dir = state.instance.state_dir.clone();
    let bytes = tokio::task::spawn_blocking(move || {
        let path = crate::data::archive::root(&state_dir)
            .join(crate::data::archive::safe_relative(&rel).map_err(map_error)?);
        std::fs::read(path).map_err(|_| ApiError::internal())
    })
    .await
    .map_err(|_| ApiError::internal())??;
    let mut response = Response::new(Body::from(bytes.clone()));
    let headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(&mime) {
        headers.insert(header::CONTENT_TYPE, value);
    }
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(header::CONTENT_LENGTH, HeaderValue::from(bytes.len()));
    if let Ok(value) = HeaderValue::from_str(&format!(
        "attachment; filename*=UTF-8''{}",
        files::encode_filename(&name)
    )) {
        headers.insert(header::CONTENT_DISPOSITION, value);
    }
    Ok(response)
}

async fn restore_document(
    State(state): State<AppState>,
    caller: Caller,
    Path(archive_id): Path<String>,
) -> ApiResult<Response> {
    let actor = caller.email.clone();
    let state_dir = state.instance.state_dir.clone();
    let now = files::now_secs();
    let result = state
        .db(move |db| {
            if !files::valid_id(&archive_id) {
                return Err(ApiError::new(
                    StatusCode::NOT_FOUND,
                    "not_found",
                    "Archived document was not found",
                ));
            }
            crate::data::archive::restore(db, &state_dir, &archive_id, &actor, now).map_err(
                |error| match error {
                    DataError::NotFound => ApiError::new(
                        StatusCode::NOT_FOUND,
                        "not_found",
                        "Archived document was not found",
                    ),
                    other => map_error(other),
                },
            )
        })
        .await?;
    let status = if result.get("skipped") == Some(&Value::Bool(true)) {
        StatusCode::CONFLICT
    } else {
        StatusCode::OK
    };
    Ok((status, Json(result)).into_response())
}

async fn storage_report(State(state): State<AppState>, _caller: Caller) -> ApiResult<Json<Value>> {
    let db_state = state.clone();
    let usage_by_app = state
        .db(move |db| {
            let registry = app_data_registry(&db_state, db)?;
            usage_by_app(db, &registry).map_err(map_error)
        })
        .await?;
    let state_dir = state.instance.state_dir.clone();
    tokio::task::spawn_blocking(move || {
        let files_path = files::root(&state_dir);
        let archive_path = crate::data::archive::root(&state_dir);
        let database = state_dir.join("web.db");
        let space = |path: &std::path::Path| {
            let probe = if path.exists() {
                path.to_path_buf()
            } else {
                state_dir.clone()
            };
            crate::data::archive::filesystem(&probe)
                .map(|(total, free)| json!({"total": total, "free": free}))
                .unwrap_or(Value::Null)
        };
        Json(json!({
            "filesystem": {
                "data": space(&state_dir),
                "files": space(&files_path),
                "archive": space(&archive_path),
            },
            "usage": {
                "dataDb": crate::data::archive::size_of(&database),
                "dataWal": crate::data::archive::size_of(&state_dir.join("web.db-wal")),
                "backups": crate::data::archive::size_of(&state_dir.join("backups")),
                "liveFiles": crate::data::archive::size_of(&files_path),
                "archive": crate::data::archive::size_of(&archive_path),
            },
            "usageByApp": usage_by_app,
            "paths": {
                "files": files_path.to_string_lossy(),
                "archive": archive_path.to_string_lossy(),
            },
            "warnings": [],
        }))
    })
    .await
    .map_err(|_| ApiError::internal())
}

/// Bytes per app: exact page sizes from `dbstat` when this SQLite build has it, otherwise
/// a logical estimate of 256 bytes per row, as Emu does. The method is reported with the figure.
fn usage_by_app(
    db: &rusqlite::Connection,
    registry: &crate::meta::Registry,
) -> Result<Value, DataError> {
    let exact: Option<std::collections::HashMap<String, i64>> = db
        .prepare("SELECT name, SUM(pgsize) FROM dbstat GROUP BY name")
        .and_then(|mut stmt| {
            stmt.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })?
            .collect::<rusqlite::Result<_>>()
        })
        .ok();
    let method = if exact.is_some() {
        "exact-dbstat"
    } else {
        "logical-estimate"
    };
    let mut totals: std::collections::BTreeMap<String, i64> = std::collections::BTreeMap::new();
    for table in registry.all_tables() {
        let app = table.app.clone().unwrap_or_else(|| "unknown".into());
        let bytes = match &exact {
            Some(sizes) => sizes.get(&table.name).copied().unwrap_or(0),
            None => crate::data::appdata::row_count(db, &table.name)? * 256,
        };
        *totals.entry(app).or_default() += bytes;
    }
    Ok(Value::Array(
        totals
            .into_iter()
            .map(|(app, bytes)| json!({"app": app, "bytes": bytes, "method": method}))
            .collect(),
    ))
}
