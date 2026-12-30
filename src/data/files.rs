//! Attachments on records: content-addressed files, notes and links.
//!
//! A file is stored once under `files/<sha[0..2]>/<sha256>`. The database row is
//! the truth. When the last attachment that uses a file is removed, the file is
//! retired and kept for [`RETENTION_SECS`], so a database snapshot taken before
//! the removal still restores. Parent access is the same as record access: a
//! refused or missing parent looks the same to the caller.
use super::grants::DataOp;
use super::hooks::{FileRef, FileRefs};
use super::record::{DataError, Engine};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

/// Largest accepted upload, in bytes (Emu's default attachment limit).
pub const MAX_FILE_BYTES: u64 = 25 * 1024 * 1024;
/// Unused files stay this long after their last reference is removed.
pub const RETENTION_SECS: i64 = 30 * 86_400;

/// Why an upload was refused before or after its bytes were read.
#[derive(Debug)]
pub enum UploadError {
    Missing,
    TooLarge,
    Type(String),
    Signature,
    Data(DataError),
    Io,
}

impl From<DataError> for UploadError {
    fn from(error: DataError) -> Self {
        Self::Data(error)
    }
}

impl From<rusqlite::Error> for UploadError {
    fn from(_: rusqlite::Error) -> Self {
        Self::Data(DataError::Internal)
    }
}

pub fn root(state_dir: &Path) -> PathBuf {
    state_dir.join("files")
}

pub fn tmp_dir(root: &Path) -> PathBuf {
    root.join("tmp")
}

pub fn blob_path(root: &Path, sha: &str) -> PathBuf {
    root.join(&sha[0..2]).join(sha)
}

pub fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// A 128-bit random identifier as 32 lowercase hex characters.
pub fn new_id() -> String {
    format!(
        "{:016x}{:016x}",
        getrandom::u64().unwrap_or_default(),
        getrandom::u64().unwrap_or_default()
    )
}

/// Unix time in whole seconds. Clock errors read as the epoch.
pub fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|value| value.as_secs() as i64)
        .unwrap_or_default()
}

pub fn valid_id(value: &str) -> bool {
    value.len() == 32 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Extension and MIME type pairs Emu accepts for attachments.
const ALLOWED: &[(&str, &[&str])] = &[
    ("pdf", &["application/pdf"]),
    (
        "docx",
        &["application/vnd.openxmlformats-officedocument.wordprocessingml.document"],
    ),
    (
        "xlsx",
        &["application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"],
    ),
    (
        "pptx",
        &["application/vnd.openxmlformats-officedocument.presentationml.presentation"],
    ),
    ("csv", &["text/csv", "text/plain", "application/csv"]),
    ("txt", &["text/plain"]),
    ("png", &["image/png"]),
    ("jpg", &["image/jpeg"]),
    ("jpeg", &["image/jpeg"]),
    ("webp", &["image/webp"]),
];

/// The base name only: any directory part, on either separator, is dropped.
pub fn base_name(raw: &str) -> String {
    let name = raw.rsplit(['/', '\\']).next().unwrap_or("").trim();
    if name.is_empty() || name == "." || name == ".." {
        "attachment".into()
    } else {
        name.chars().take(255).collect()
    }
}

/// Returns the normalised MIME type when the extension and MIME type agree.
pub fn check_upload(filename: &str, mime: &str) -> Result<(String, String), UploadError> {
    let base = base_name(filename);
    let ext = base
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default();
    let normalized = mime
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let allowed = ALLOWED
        .iter()
        .find(|(known, _)| *known == ext)
        .is_some_and(|(_, mimes)| mimes.contains(&normalized.as_str()));
    if !allowed {
        let shown = if ext.is_empty() { normalized } else { ext };
        return Err(UploadError::Type(format!(
            "Attachment type '{shown}' is not allowed"
        )));
    }
    Ok((base, normalized))
}

/// The image type named by the leading bytes, if any.
pub fn sniff_image(head: &[u8]) -> Option<&'static str> {
    if head.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) {
        Some("image/png")
    } else if head.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if head.len() >= 12 && &head[0..4] == b"RIFF" && &head[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

/// Pass Emu's `policy.can` semantics through the engine: the parent must be
/// writable (for writes) and readable, inside the caller's row scope.
pub fn ensure_parent(
    engine: &Engine<'_>,
    table: &str,
    id: i64,
    write: bool,
) -> Result<(), DataError> {
    if write {
        engine.enter(table, DataOp::Update)?;
    }
    engine.get(table, id)?;
    Ok(())
}

pub struct AttachmentRow {
    pub id: String,
    pub parent_table: String,
    pub parent_id: i64,
    pub kind: String,
    pub name: String,
    pub sha: Option<String>,
    pub mime: Option<String>,
    pub bytes: Option<i64>,
    pub original_name: Option<String>,
}

pub fn attachment(db: &Connection, id: &str) -> Result<Option<AttachmentRow>, DataError> {
    db.query_row(
        "SELECT attachmentId, parentTable, parentId, kind, name, sha256, mimeType, bytes, originalName
         FROM FW_Attachment WHERE attachmentId = ?1",
        [id],
        |row| {
            Ok(AttachmentRow {
                id: row.get(0)?,
                parent_table: row.get(1)?,
                parent_id: row.get(2)?,
                kind: row.get(3)?,
                name: row.get(4)?,
                sha: row.get(5)?,
                mime: row.get(6)?,
                bytes: row.get(7)?,
                original_name: row.get(8)?,
            })
        },
    )
    .optional()
    .map_err(|_| DataError::Internal)
}

const PUBLIC_COLUMNS: &str =
    "attachmentId, name, createdAt, createdBy, mimeType, bytes, sha256, text, url, kind,
     (SELECT display_name FROM FW_Account WHERE email = FW_Attachment.createdBy)";

pub fn list(db: &Connection, table: &str, id: i64) -> Result<Vec<Value>, DataError> {
    let sql = format!(
        "SELECT {PUBLIC_COLUMNS} FROM FW_Attachment WHERE parentTable = ?1 AND parentId = ?2
         ORDER BY createdAt DESC, rowid DESC"
    );
    let mut stmt = db.prepare(&sql).map_err(|_| DataError::Internal)?;
    let rows = stmt
        .query_map(params![table, id], public_row_ordered)
        .map_err(|_| DataError::Internal)?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|_| DataError::Internal)
}

/// Column order: id, name, createdAt, createdBy, mimeType, bytes, sha256, text, url, kind,
/// author's display name.
fn public_row_ordered(row: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    let kind: String = row.get(9)?;
    let mut object = serde_json::Map::new();
    object.insert("id".into(), json!(row.get::<_, String>(0)?));
    object.insert("kind".into(), json!(kind));
    object.insert("name".into(), json!(row.get::<_, String>(1)?));
    object.insert("createdAt".into(), json!(row.get::<_, i64>(2)?));
    object.insert("createdBy".into(), json!(row.get::<_, String>(3)?));
    object.insert(
        "createdByName".into(),
        json!(row.get::<_, Option<String>>(10)?),
    );
    match kind.as_str() {
        "file" => {
            object.insert("mimeType".into(), json!(row.get::<_, String>(4)?));
            object.insert("bytes".into(), json!(row.get::<_, i64>(5)?));
            object.insert("sha256".into(), json!(row.get::<_, String>(6)?));
        }
        "note" => {
            object.insert("text".into(), json!(row.get::<_, Option<String>>(7)?));
        }
        _ => {
            object.insert("url".into(), json!(row.get::<_, Option<String>>(8)?));
        }
    }
    Ok(Value::Object(object))
}

/// Writes one file's bytes from `tmp` into the store, bytes already verified.
/// Runs inside the caller's transaction and must be followed by the row insert.
pub fn adopt_file(
    db: &Connection,
    root: &Path,
    tmp: &Path,
    sha: &str,
    bytes: i64,
) -> Result<(), DataError> {
    let target = blob_path(root, sha);
    if !target.exists() {
        if let Some(dir) = target.parent() {
            fs::create_dir_all(dir).map_err(|_| DataError::Internal)?;
        }
        fs::rename(tmp, &target).map_err(|_| DataError::Internal)?;
    } else {
        let _ = fs::remove_file(tmp);
    }
    db.execute(
        "INSERT OR IGNORE INTO FW_Blob(sha256, bytes) VALUES(?1, ?2)",
        params![sha, bytes],
    )
    .map_err(|_| DataError::Internal)?;
    db.execute("DELETE FROM FW_BlobRetired WHERE sha256 = ?1", [sha])
        .map_err(|_| DataError::Internal)?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub fn insert_file(
    db: &Connection,
    attachment_id: &str,
    table: &str,
    parent_id: i64,
    name: &str,
    original: &str,
    mime: &str,
    sha: &str,
    bytes: i64,
    actor: &str,
) -> Result<(), DataError> {
    db.execute(
        "INSERT INTO FW_Attachment(attachmentId, parentTable, parentId, kind, name, sha256, originalName, mimeType, bytes, createdBy)
         VALUES(?1, ?2, ?3, 'file', ?4, ?5, ?6, ?7, ?8, ?9)",
        params![attachment_id, table, parent_id, name, sha, original, mime, bytes, actor],
    )
    .map_err(|_| DataError::Internal)?;
    Ok(())
}

pub fn insert_note(
    db: &Connection,
    attachment_id: &str,
    table: &str,
    parent_id: i64,
    name: &str,
    text: &str,
    actor: &str,
) -> Result<(), DataError> {
    db.execute(
        "INSERT INTO FW_Attachment(attachmentId, parentTable, parentId, kind, name, text, createdBy)
         VALUES(?1, ?2, ?3, 'note', ?4, ?5, ?6)",
        params![attachment_id, table, parent_id, name, text, actor],
    )
    .map_err(|_| DataError::Internal)?;
    Ok(())
}

pub fn insert_url(
    db: &Connection,
    attachment_id: &str,
    table: &str,
    parent_id: i64,
    name: &str,
    url: &str,
    actor: &str,
) -> Result<(), DataError> {
    db.execute(
        "INSERT INTO FW_Attachment(attachmentId, parentTable, parentId, kind, name, url, createdBy)
         VALUES(?1, ?2, ?3, 'url', ?4, ?5, ?6)",
        params![attachment_id, table, parent_id, name, url, actor],
    )
    .map_err(|_| DataError::Internal)?;
    Ok(())
}

/// True while any live attachment or archived attachment uses the file, and when
/// that cannot be read.
pub fn blob_referenced(db: &Connection, sha: &str) -> bool {
    blob_used(db, sha).unwrap_or(true)
}

fn blob_used(db: &Connection, sha: &str) -> rusqlite::Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM FW_Attachment WHERE sha256 = ?1)
             OR EXISTS(SELECT 1 FROM FW_ArchiveBlobRef WHERE sha256 = ?1)",
        [sha],
        |row| row.get(0),
    )
}

/// Removes one attachment row and retires its file when nothing else uses it.
/// The caller decides who may do this, through [`ensure_parent`].
pub fn remove_row(db: &Connection, attachment_id: &str, now: i64) -> Result<(), DataError> {
    let sha: Option<String> = db
        .query_row(
            "SELECT sha256 FROM FW_Attachment WHERE attachmentId = ?1",
            [attachment_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|_| DataError::Internal)?
        .flatten();
    db.execute(
        "DELETE FROM FW_Attachment WHERE attachmentId = ?1",
        [attachment_id],
    )
    .map_err(|_| DataError::Internal)?;
    if let Some(sha) = sha
        && !blob_referenced(db, &sha)
    {
        db.execute(
            "INSERT OR REPLACE INTO FW_BlobRetired(sha256, retiredAt) VALUES(?1, ?2)",
            params![sha, now],
        )
        .map_err(|_| DataError::Internal)?;
    }
    Ok(())
}

/// What one batch of [`collect_retired`] did.
#[derive(Debug, Default, Clone, Copy)]
pub struct Collected {
    /// Files gone from the disk, and their size.
    pub removed: usize,
    pub bytes: u64,
    /// Retired rows looked at. Zero means nothing is left before the cutoff.
    pub seen: usize,
}

/// Deletes files retired before `cutoff`, at most `limit` of them.
/// A file that a row still uses is never removed, however old its retirement.
/// A file that cannot be deleted keeps its row and moves just past the cutoff, so it
/// is tried again later and does not fill the next batch. So does one in `kept`, the
/// files a database kept for a rollback names.
pub fn collect_retired(
    db: &Connection,
    root: &Path,
    cutoff: i64,
    limit: i64,
    kept: &HashSet<String>,
) -> Result<Collected, DataError> {
    let mut stmt = db
        .prepare(
            "SELECT sha256 FROM FW_BlobRetired WHERE retiredAt <= ?1 ORDER BY retiredAt LIMIT ?2",
        )
        .map_err(|_| DataError::Internal)?;
    let shas: Vec<String> = stmt
        .query_map(params![cutoff, limit], |row| row.get(0))
        .map_err(|_| DataError::Internal)?
        .collect::<rusqlite::Result<_>>()
        .map_err(|_| DataError::Internal)?;
    let mut done = Collected {
        seen: shas.len(),
        ..Collected::default()
    };
    let forget = |sha: &str| {
        db.execute("DELETE FROM FW_BlobRetired WHERE sha256 = ?1", [sha])
            .map_err(|_| DataError::Internal)
    };
    for sha in shas {
        if blob_used(db, &sha).map_err(|_| DataError::Internal)? {
            forget(&sha)?;
            continue;
        }
        let path = blob_path(root, &sha);
        let bytes = fs::symlink_metadata(&path).map_or(0, |meta| meta.len());
        // Never through a link: the store and the folder of the file must be real ones.
        let linked = path
            .ancestors()
            .skip(1)
            .take(2)
            .any(|dir| fs::symlink_metadata(dir).is_ok_and(|meta| meta.is_symlink()));
        let deleted = if linked || kept.contains(&sha) {
            Err(std::io::ErrorKind::PermissionDenied.into())
        } else {
            fs::remove_file(&path)
        };
        match deleted {
            Ok(()) => {
                done.removed += 1;
                done.bytes += bytes;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => done.removed += 1,
            Err(_) => {
                db.execute(
                    "UPDATE FW_BlobRetired SET retiredAt = ?2 WHERE sha256 = ?1",
                    params![sha, cutoff + 1],
                )
                .map_err(|_| DataError::Internal)?;
                continue;
            }
        }
        forget(&sha)?;
        db.execute("DELETE FROM FW_Blob WHERE sha256 = ?1", [&sha])
            .map_err(|_| DataError::Internal)?;
    }
    Ok(done)
}

/// The FileRefs hook of the engine: the attachments a record owns, read from the database.
pub struct DbFiles;

impl FileRefs for DbFiles {
    fn files_for(&self, db: &Connection, table: &str, record_id: i64) -> Vec<FileRef> {
        file_refs(db, table, record_id)
    }
}

/// The attachments a record owns. Used by record-level cleanup and the FileRefs hook.
pub fn file_refs(db: &Connection, table: &str, record_id: i64) -> Vec<FileRef> {
    let Ok(mut stmt) = db.prepare(
        "SELECT attachmentId, name FROM FW_Attachment WHERE parentTable = ?1 AND parentId = ?2 ORDER BY rowid",
    ) else {
        return Vec::new();
    };
    stmt.query_map(params![table, record_id], |row| {
        Ok(FileRef {
            id: row.get(0)?,
            name: row.get(1)?,
        })
    })
    .map(|rows| rows.flatten().collect())
    .unwrap_or_default()
}

/// Verifies an uploaded file's leading bytes against its declared MIME type.
pub fn image_matches(mime: &str, head: &[u8]) -> bool {
    sniff_image(head) == Some(mime)
}

/// RFC 5987 encoding for `filename*=UTF-8''...`.
pub fn encode_filename(name: &str) -> String {
    let mut out = String::new();
    for byte in name.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

pub fn read_file(root: &Path, sha: &str) -> Result<Vec<u8>, DataError> {
    fs::read(blob_path(root, sha)).map_err(|_| DataError::NotFound)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_drop_directories_and_extensions_must_agree() {
        assert_eq!(base_name("../../etc/passwd.txt"), "passwd.txt");
        assert_eq!(base_name("C:\\x\\note.TXT"), "note.TXT");
        assert!(check_upload("a.svg", "image/svg+xml").is_err());
        assert!(check_upload("a.pdf", "text/plain").is_err());
        assert!(check_upload("a.csv", "text/plain; charset=utf-8").is_ok());
    }

    #[test]
    fn signatures_decide_images() {
        assert_eq!(sniff_image(b"\x89PNG\r\n\x1a\nxxxx"), Some("image/png"));
        assert_eq!(sniff_image(b"\xff\xd8\xffxx"), Some("image/jpeg"));
        assert_eq!(sniff_image(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
        assert!(!image_matches("image/png", b"<svg>"));
    }
}
