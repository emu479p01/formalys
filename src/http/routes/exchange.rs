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
        .db(move |db| {
            crate::data::tx::in_transaction(db, |conn| {
                let registry = crate::data::live_registry(&db_state.instance.state_dir, conn)
                    .map_err(|_| DataError::Internal)?;
                let crypto = open_crypto(&db_state.instance.state_dir, conn)?;
                let grants = PolicyGrants {
                    registry: registry.as_ref(),
                };
                let policy = policy(conn, &db_state, &caller, &grants)?;
                let engine = Engine::new(conn, &registry, &policy, &crypto);
                work(&engine, conn)
            })
            .map_err(map_error)
        })
        .await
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
    mut multipart: Multipart,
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
    let mut upload = Upload {
        filename: String::new(),
        bytes: Vec::new(),
        fields: HashMap::new(),
    };
    let mut have_file = false;
    while let Some(mut field) = multipart.next_field().await.map_err(|error| {
        if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
            ApiError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "too_large",
                "Import file exceeds the 25 MB limit",
            )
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
            while let Some(chunk) = field.chunk().await.map_err(|_| {
                ApiError::new(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "too_large",
                    "Import file exceeds the 25 MB limit",
                )
            })? {
                if upload.bytes.len() as u64 + chunk.len() as u64 > xch::IMPORT_FILE_LIMIT {
                    return Err(ApiError::new(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        "too_large",
                        "Import file exceeds the 25 MB limit",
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
    mut multipart: Multipart,
) -> ApiResult<Json<Value>> {
    check_import_access(&state, caller.clone(), table.clone()).await?;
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
    mut multipart: Multipart,
) -> ApiResult<Json<Value>> {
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
    let field_types = with_engine(&state, caller.clone(), move |engine, _| {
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
        Ok(meta.fields.clone())
    })
    .await?;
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
    let actor = caller.email.clone();
    let job_table = table.clone();
    let job = state
        .db(move |db| {
            xch::recover_jobs(db).map_err(map_error)?;
            xch::start_job(db, "table-import", &job_table, &actor).map_err(map_error)
        })
        .await?;
    let mut inserted = 0_i64;
    let mut updated = 0_i64;
    let mut failed: Vec<Value> = Vec::new();
    for chunk in prepared.chunks(xch::IMPORT_CHUNK_ROWS) {
        let work: Vec<(usize, Result<Value, String>)> = chunk.to_vec();
        let table = table.clone();
        let key = key_field.clone();
        let outcomes = with_engine(&state, caller.clone(), move |engine, conn| {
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
            Ok(outcomes)
        })
        .await?;
        for outcome in outcomes {
            match outcome {
                Ok(true) => updated += 1,
                Ok(false) => inserted += 1,
                Err((row, message)) => failed.push(json!({"row": row, "error": message})),
            }
        }
    }
    let summary = json!({
        "inserted": inserted,
        "updated": updated,
        "skipped": failed.len(),
    });
    let finish_summary = summary.clone();
    let finish_id = job.clone();
    state
        .db(move |db| {
            xch::finish_job(db, &finish_id, "completed", Some(&finish_summary), None)
                .map_err(map_error)
        })
        .await?;
    Ok(Json(json!({
        "jobId": job,
        "inserted": inserted,
        "updated": updated,
        "skipped": failed.len(),
        "failed": failed,
    })))
}
