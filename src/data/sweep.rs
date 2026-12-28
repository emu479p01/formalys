//! Old files under the state directory that no database row names, such as the files
//! left when the server stops in the middle of a removal. Only the names the server
//! writes are looked at, links are never followed, and nothing outside the state
//! directory is touched.
use super::record::DataError;
use super::{archive, files};
use rusqlite::{Connection, OpenFlags, params};
use serde_json::Value;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Files deleted, and their size.
#[derive(Debug, Default, Clone, Copy)]
pub struct Freed {
    pub files: usize,
    pub bytes: u64,
}

/// What a row would name the file by.
enum Named {
    Blob(String),
    ArchiveBlob(String),
    /// The path inside the archive folder.
    Document(String),
    JobInput(String),
    JobErrors(String),
    /// A file being written. No row ever names it.
    Scratch,
}

pub struct Candidate {
    path: PathBuf,
    named: Named,
}

fn hex_name(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The entries of a real directory, with their names. Anything else is empty.
fn entries(dir: &Path) -> Vec<(String, fs::FileType, PathBuf)> {
    if !fs::symlink_metadata(dir).is_ok_and(|meta| meta.is_dir()) {
        return Vec::new();
    }
    let Ok(listing) = fs::read_dir(dir) else {
        return Vec::new();
    };
    listing
        .flatten()
        .filter_map(|entry| {
            Some((
                entry.file_name().into_string().ok()?,
                entry.file_type().ok()?,
                entry.path(),
            ))
        })
        .collect()
}

/// A regular file, not a link, last changed at or before `cutoff`.
fn old_file(path: &Path, cutoff: SystemTime) -> Option<u64> {
    let meta = fs::symlink_metadata(path).ok()?;
    (meta.is_file() && meta.modified().ok()? <= cutoff).then_some(meta.len())
}

/// Adds the old files of `dir` whose name `named` knows.
fn take(
    out: &mut Vec<Candidate>,
    dir: &Path,
    cutoff: SystemTime,
    named: impl Fn(&str) -> Option<Named>,
) {
    for (name, _, path) in entries(dir) {
        if old_file(&path, cutoff).is_some()
            && let Some(named) = named(&name)
        {
            out.push(Candidate { path, named });
        }
    }
}

/// The `<two characters>` folders of a content store, with their real path.
fn shards(root: &Path) -> impl Iterator<Item = (String, PathBuf)> {
    entries(root)
        .into_iter()
        .filter(|(name, kind, _)| kind.is_dir() && hex_name(name, 2))
        .map(|(name, _, path)| (name, path))
}

fn blob_name<'a>(name: &'a str, shard: &str) -> Option<&'a str> {
    (hex_name(name, 64) && name.starts_with(shard)).then_some(name)
}

/// Old files with a name the server writes. Whether a row names them is asked later.
pub fn candidates(state_dir: &Path, cutoff: SystemTime) -> Vec<Candidate> {
    let mut out = Vec::new();
    let store = files::root(state_dir);
    for (shard, dir) in shards(&store) {
        take(&mut out, &dir, cutoff, |name| {
            blob_name(name, &shard).map(|sha| Named::Blob(sha.into()))
        });
    }
    // Uploads and restored attachments on their way into the store.
    if fs::symlink_metadata(&store).is_ok_and(|meta| meta.is_dir()) {
        take(&mut out, &files::tmp_dir(&store), cutoff, |name| {
            hex_name(name.strip_suffix(".upload").unwrap_or(name), 32).then_some(Named::Scratch)
        });
    }
    let archived = archive::root(state_dir);
    if fs::symlink_metadata(&archived).is_ok_and(|meta| meta.is_dir()) {
        let blobs = archived.join("blobs");
        for (shard, dir) in shards(&blobs) {
            take(&mut out, &dir, cutoff, |name| {
                if let Some(stem) = name.strip_suffix(".tmp") {
                    return blob_name(stem, &shard).map(|_| Named::Scratch);
                }
                blob_name(name, &shard).map(|sha| Named::ArchiveBlob(sha.into()))
            });
        }
        for (entity, kind, dir) in entries(&archived.join("documents")) {
            if !kind.is_dir() {
                continue;
            }
            take(&mut out, &dir, cutoff, |name| match name.split_once('.') {
                Some((id, "json")) if hex_name(id, 32) => {
                    Some(Named::Document(format!("documents/{entity}/{name}")))
                }
                Some((id, "tmp")) if hex_name(id, 32) => Some(Named::Scratch),
                _ => None,
            });
        }
    }
    take(&mut out, &state_dir.join("jobs"), cutoff, |name| {
        if let Some(id) = name.strip_suffix(".json") {
            return hex_name(id, 32).then(|| Named::JobInput(id.into()));
        }
        let id = name.strip_suffix("-errors.csv")?;
        hex_name(id, 32).then(|| Named::JobErrors(id.into()))
    });
    out
}

fn is_named(db: &Connection, named: &Named) -> rusqlite::Result<bool> {
    let (sql, value) = match named {
        Named::Blob(sha) => (
            "SELECT EXISTS(SELECT 1 FROM FW_Attachment WHERE sha256 = ?1)
                 OR EXISTS(SELECT 1 FROM FW_ArchiveBlobRef WHERE sha256 = ?1)
                 OR EXISTS(SELECT 1 FROM FW_BlobRetired WHERE sha256 = ?1)
                 OR EXISTS(SELECT 1 FROM FW_Blob WHERE sha256 = ?1)",
            sha,
        ),
        Named::ArchiveBlob(sha) => (
            "SELECT EXISTS(SELECT 1 FROM FW_ArchiveBlobRef WHERE sha256 = ?1)",
            sha,
        ),
        Named::Document(path) => (
            "SELECT EXISTS(SELECT 1 FROM FW_ArchiveDocument WHERE payloadPath = ?1)",
            path,
        ),
        Named::JobInput(id) => (
            "SELECT EXISTS(SELECT 1 FROM FW_DataJob WHERE jobId = ?1 AND inputPath IS NOT NULL)",
            id,
        ),
        Named::JobErrors(id) => (
            "SELECT EXISTS(SELECT 1 FROM FW_DataJob WHERE jobId = ?1 AND resultPath IS NOT NULL)",
            id,
        ),
        Named::Scratch => return Ok(false),
    };
    db.query_row(sql, params![value], |row| row.get(0))
}

/// The files named by the databases that `rollback --restore-backup` can still put
/// back, by file name: the ones saved before an update to the running version, and
/// the newest one.
/// Such a rollback restores the database only, so its files must still be there.
/// An error when one of them cannot be read; nothing may be deleted then.
pub fn kept_for_rollback(state_dir: &Path, version: &str) -> Result<HashSet<String>, DataError> {
    let mut saved: Vec<(i64, bool, PathBuf)> = entries(&state_dir.join("backups/updates"))
        .into_iter()
        .map(|(_, _, dir)| (dir.join("meta.json"), dir.join("web.db")))
        .filter(|(_, db)| db.is_file())
        .map(|(meta, db)| {
            let meta: Value = fs::read(meta)
                .ok()
                .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                .unwrap_or_default();
            // One that does not say what it is for counts as usable.
            let usable = meta["target"]
                .as_str()
                .is_none_or(|target| target == version);
            (meta["created"].as_i64().unwrap_or(0), usable, db)
        })
        .collect();
    saved.sort();
    if let Some(newest) = saved.last_mut() {
        newest.1 = true;
    }
    let mut kept = HashSet::new();
    for (_, _, path) in saved.into_iter().filter(|(_, usable, _)| *usable) {
        let read = || -> rusqlite::Result<Vec<String>> {
            let db = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            db.prepare(
                "SELECT sha256 FROM FW_Attachment WHERE sha256 IS NOT NULL
                 UNION SELECT sha256 FROM FW_ArchiveBlobRef
                 UNION SELECT payloadPath FROM FW_ArchiveDocument
                 UNION SELECT inputPath FROM FW_DataJob WHERE inputPath IS NOT NULL
                 UNION SELECT resultPath FROM FW_DataJob WHERE resultPath IS NOT NULL",
            )?
            .query_map([], |row| row.get(0))?
            .collect()
        };
        let names = read().map_err(|_| DataError::Internal)?;
        kept.extend(names.iter().filter_map(|name| file_name(Path::new(name))));
    }
    Ok(kept)
}

fn file_name(path: &Path) -> Option<String> {
    Some(path.file_name()?.to_str()?.to_string())
}

/// The files of a removal that can go at once. One that a rollback needs is left to
/// the daily pass, and so are all of them when that cannot be read.
pub fn free_now(state_dir: &Path, version: &str, paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let Ok(kept) = kept_for_rollback(state_dir, version) else {
        return Vec::new();
    };
    paths
        .into_iter()
        .filter(|path| file_name(path).is_some_and(|name| !kept.contains(&name)))
        .collect()
}

/// Deletes the candidates that no row names, except those in `kept`. Call it under the writer. Every read
/// comes before the first delete, so a failed read deletes nothing.
pub fn remove_unnamed(
    db: &Connection,
    batch: &[Candidate],
    cutoff: SystemTime,
    kept: &HashSet<String>,
) -> Result<Freed, DataError> {
    let failed = |_: rusqlite::Error| DataError::Internal;
    // All the tables that can name a file must be readable, whatever the batch holds.
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM FW_Attachment), EXISTS(SELECT 1 FROM FW_ArchiveBlobRef),
             EXISTS(SELECT 1 FROM FW_ArchiveDocument), EXISTS(SELECT 1 FROM FW_DataJob),
             EXISTS(SELECT 1 FROM FW_Blob), EXISTS(SELECT 1 FROM FW_BlobRetired)",
        [],
        |_| Ok(()),
    )
    .map_err(failed)?;
    let mut unnamed = Vec::new();
    for candidate in batch {
        if file_name(&candidate.path).is_none_or(|name| kept.contains(&name)) {
            continue;
        }
        if !is_named(db, &candidate.named).map_err(failed)? {
            unnamed.push(&candidate.path);
        }
    }
    let mut freed = Freed::default();
    for path in unnamed {
        if let Some(bytes) = old_file(path, cutoff)
            && fs::remove_file(path).is_ok()
        {
            freed.files += 1;
            freed.bytes += bytes;
        }
    }
    Ok(freed)
}
