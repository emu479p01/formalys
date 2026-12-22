//! Files, import and export, data entities, app data, archive, jobs and storage.
//! Each handler runs through the data engine with the caller's grants. A refused
//! request and a missing one return the same 404.
use crate::access::ActorVia;
use crate::access::PolicyGrants;
use crate::auth::Caller;
use crate::data::files::{self, UploadError};
use crate::data::{DataError, DataPolicy, Engine, open_crypto};
use crate::http::error::{ApiError, ApiResult};
use crate::http::state::AppState;
use axum::{
    Json, Router,
    body::Body,
    extract::{DefaultBodyLimit, Multipart, Path, State},
    http::{HeaderValue, StatusCode, header},
    response::Response,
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
}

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
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|value| value.as_secs() as i64)
        .unwrap_or_default()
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
