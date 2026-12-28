//! Backup sets (format 2; format 1 is still read): online copy, full check, list, preview
//! and the prepared copy a restore swaps in. The HTTP routes and `formalys-web instance
//! backup-*` both use this module. Keys are never part of a set.
//!
//! A set is `STATE/backups/formalys-YYYYMMDDTHHMMSSZ[-digits]/` with private modes. The
//! Python code in the Home kit reads and writes the same layout, so the two must agree.
use crate::data::{archive, crypto, files, stats};
use rusqlite::backup::{Backup, StepResult};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{self, DirBuilder, File, Metadata, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

/// Free space kept on the filesystem beyond what a new set needs.
pub const RESERVE_BYTES: u64 = 256 * 1024 * 1024;
const SCRATCH_PREFIX: &str = ".scratch-";
const DELETE_PREFIX: &str = ".delete-";
const VERIFIED: &str = ".verified.json";
const MAX_MANIFEST_BYTES: u64 = 64 * 1024 * 1024;
const PAGES_PER_STEP: i32 = 256;
const MAX_RESTARTS: u32 = 5;
const MAX_CHUNKED: Duration = Duration::from_secs(20);
const MAX_BUSY: Duration = Duration::from_secs(60);

/// A stable error code. It never carries a path, key or address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    NoSpace,
    Storage,
    Incomplete,
    Corrupt,
    WrongInstance,
    KeyMismatch,
    Busy,
}

impl Failure {
    pub fn code(self) -> &'static str {
        match self {
            Self::NoSpace => "no_space",
            Self::Storage => "storage",
            Self::Incomplete => "incomplete",
            Self::Corrupt => "corrupt",
            Self::WrongInstance => "wrong_instance",
            Self::KeyMismatch => "key_mismatch",
            Self::Busy => "busy",
        }
    }
}

impl From<std::io::Error> for Failure {
    fn from(error: std::io::Error) -> Self {
        match error.raw_os_error() {
            Some(libc::ENOSPC | libc::EDQUOT) => Self::NoSpace,
            _ => Self::Storage,
        }
    }
}

impl From<rusqlite::Error> for Failure {
    fn from(error: rusqlite::Error) -> Self {
        match error.sqlite_error_code() {
            Some(rusqlite::ErrorCode::DiskFull) => Self::NoSpace,
            Some(rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase) => {
                Self::Corrupt
            }
            _ => Self::Storage,
        }
    }
}

type Outcome<T> = Result<T, Failure>;

/// Runs the given step while nothing else writes to the database.
pub type Hold<'a> = dyn Fn(&mut dyn FnMut()) + 'a;

/// `^formalys-[0-9]{8}T[0-9]{6}Z(-[0-9]+)?$`. Checked before any path is built.
pub fn valid_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("formalys-") else {
        return false;
    };
    let bytes = rest.as_bytes();
    let digits = |part: &[u8]| !part.is_empty() && part.iter().all(u8::is_ascii_digit);
    bytes.len() >= 16
        && digits(&bytes[..8])
        && bytes[8] == b'T'
        && digits(&bytes[9..15])
        && bytes[15] == b'Z'
        && match &bytes[16..] {
            [] => true,
            [b'-', tail @ ..] => digits(tail),
            _ => false,
        }
}

/// The creation time written in a valid name, in Unix seconds.
pub fn created_at(name: &str) -> Option<i64> {
    let stamp = name.get(9..25)?;
    chrono::NaiveDateTime::parse_from_str(stamp, "%Y%m%dT%H%M%SZ")
        .ok()
        .map(|at| at.and_utc().timestamp())
}

pub fn backups_dir(state_dir: &Path) -> PathBuf {
    state_dir.join("backups")
}

/// `STATE/backups` when it is a directory itself, not a link to one.
fn real_backups_dir(state_dir: &Path) -> bool {
    fs::symlink_metadata(backups_dir(state_dir)).is_ok_and(|meta| meta.is_dir())
}

/// The set directory, when the name is valid and something is there under that name.
pub fn existing_set(state_dir: &Path, name: &str) -> Option<PathBuf> {
    if !valid_name(name) || !real_backups_dir(state_dir) {
        return None;
    }
    let path = backups_dir(state_dir).join(name);
    fs::symlink_metadata(&path)
        .is_ok_and(|meta| meta.is_dir())
        .then_some(path)
}

fn secret_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    matches!(
        lower.as_str(),
        "encryption.key" | "oidc-secret" | "oidc-secret.tmp" | "provider-secret" | "secrets"
    ) || lower.ends_with(".secret")
        || lower.contains("client-secret")
        || lower.contains("client_secret")
}

fn plain_name(name: &str) -> bool {
    !name.contains('\\') && !name.chars().any(|c| c < ' ')
}

// ---------------------------------------------------------------- files

fn open_nofollow(path: &Path) -> std::io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
}

fn private_dir(meta: &Metadata) -> bool {
    meta.is_dir() && meta.permissions().mode() & 0o7777 == 0o700
}

fn private_file(meta: &Metadata) -> bool {
    meta.is_file() && meta.permissions().mode() & 0o7777 == 0o600 && meta.nlink() == 1
}

/// Opens a file of a set. Anything but a private, singly linked regular file is refused.
pub fn open_set_file(path: &Path) -> Outcome<File> {
    let file = open_nofollow(path).map_err(|_| Failure::Corrupt)?;
    if private_file(&file.metadata()?) {
        Ok(file)
    } else {
        Err(Failure::Corrupt)
    }
}

fn read_bounded(path: &Path, limit: u64) -> Outcome<Vec<u8>> {
    let mut out = Vec::new();
    open_set_file(path)?.take(limit + 1).read_to_end(&mut out)?;
    if out.len() as u64 > limit {
        return Err(Failure::Corrupt);
    }
    Ok(out)
}

fn make_dirs(path: &Path) -> Outcome<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(path)?;
    Ok(())
}

fn create_private(path: &Path) -> Outcome<File> {
    let file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)?;
    // The mode above is narrowed by the umask; a set needs exactly 0600.
    file.set_permissions(fs::Permissions::from_mode(0o600))?;
    Ok(file)
}

/// Copies while hashing, so the digest is of the bytes that were written.
fn copy_hashed(source: &mut File, target: &Path) -> Outcome<String> {
    let mut out = create_private(target)?;
    let mut digest = Sha256::new();
    let mut buffer = vec![0u8; 256 * 1024];
    loop {
        let read = source.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
        out.write_all(&buffer[..read])?;
    }
    out.sync_all()?;
    Ok(files::hex(&digest.finalize()))
}

fn hash_file(mut file: File) -> Outcome<String> {
    let mut digest = Sha256::new();
    let mut buffer = vec![0u8; 256 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            return Ok(files::hex(&digest.finalize()));
        }
        digest.update(&buffer[..read]);
    }
}

fn sync_dir(path: &Path) -> Outcome<()> {
    File::open(path)?.sync_all()?;
    Ok(())
}

fn sync_tree(root: &Path) -> Outcome<()> {
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            sync_tree(&entry.path())?;
        }
    }
    sync_dir(root)
}

/// Removes a half-made directory when the work ends early.
struct Cleanup(Option<PathBuf>);

impl Drop for Cleanup {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = fs::remove_dir_all(path);
        }
    }
}

fn random_suffix() -> Outcome<String> {
    Ok(format!(
        "{:016x}",
        getrandom::u64().map_err(|_| Failure::Storage)?
    ))
}

// ---------------------------------------------------------------- identity and keys

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub instance: String,
    pub env: String,
    pub origin: String,
}

/// Identity as the launcher's `config` and the ready marker both state it.
fn identity_of(config: &[u8], marker: &[u8]) -> Outcome<Identity> {
    let text = std::str::from_utf8(config).map_err(|_| Failure::Corrupt)?;
    let mut values = BTreeMap::new();
    for line in text.lines() {
        let (key, value) = line.split_once('=').ok_or(Failure::Corrupt)?;
        if value.is_empty() || values.insert(key, value).is_some() {
            return Err(Failure::Corrupt);
        }
    }
    let marker: Value = serde_json::from_slice(marker).map_err(|_| Failure::Corrupt)?;
    let field = |name: &str| -> Outcome<String> {
        let value = values.get(name).ok_or(Failure::Corrupt)?;
        if marker.get(name).and_then(Value::as_str) != Some(value) {
            return Err(Failure::Corrupt);
        }
        Ok((*value).to_string())
    };
    if marker.get("schema").and_then(Value::as_i64) != Some(crate::schema::VERSION) {
        return Err(Failure::Corrupt);
    }
    Ok(Identity {
        instance: field("instance")?,
        env: field("env")?,
        origin: field("origin")?,
    })
}

fn read_state_file(path: &Path) -> Outcome<Vec<u8>> {
    let mut out = Vec::new();
    let file = open_nofollow(path)?;
    if !file.metadata()?.is_file() {
        return Err(Failure::Storage);
    }
    file.take(64 * 1024).read_to_end(&mut out)?;
    Ok(out)
}

fn state_identity(state_dir: &Path) -> Outcome<Identity> {
    identity_of(
        &read_state_file(&state_dir.join("config"))?,
        &read_state_file(&state_dir.join("instance.json"))?,
    )
    .map_err(|_| Failure::Storage)
}

/// The id of the launcher's key, checked against the key itself.
fn state_key_id(state_dir: &Path) -> Outcome<String> {
    let recorded =
        read_state_file(&state_dir.join("encryption.key-id")).map_err(|_| Failure::KeyMismatch)?;
    let recorded = std::str::from_utf8(&recorded)
        .map_err(|_| Failure::KeyMismatch)?
        .trim();
    let key =
        read_state_file(&state_dir.join("encryption.key")).map_err(|_| Failure::KeyMismatch)?;
    if files::hex(&Sha256::digest(&key)).get(..16) != Some(recorded) {
        return Err(Failure::KeyMismatch);
    }
    Ok(recorded.to_string())
}

// ---------------------------------------------------------------- manifest and payload

#[derive(Debug, Clone)]
pub struct Manifest {
    pub format: i64,
    pub identity: Identity,
    pub key_id: String,
    /// Absent in format 1; [`field_key_of`] reads it from the database then.
    field_key_id: Option<String>,
    files: BTreeMap<String, String>,
}

impl Manifest {
    fn parse(bytes: &[u8]) -> Outcome<Self> {
        let value: Value = serde_json::from_slice(bytes).map_err(|_| Failure::Corrupt)?;
        let object = value.as_object().ok_or(Failure::Corrupt)?;
        let format = object
            .get("format")
            .and_then(Value::as_i64)
            .filter(|format| matches!(format, 1 | 2))
            .ok_or(Failure::Corrupt)?;
        let expected = if format == 1 { 9 } else { 10 };
        let text = |name: &str| {
            object
                .get(name)
                .and_then(Value::as_str)
                .map(str::to_owned)
                .ok_or(Failure::Corrupt)
        };
        if object.len() != expected
            || object.get("schema").and_then(Value::as_i64) != Some(crate::schema::VERSION)
            || text("encryption_key")? != "excluded"
            || text("provider_secret_files")? != "excluded"
        {
            return Err(Failure::Corrupt);
        }
        let field_key_id = match (format, object.get("field_key_id")) {
            (1, None) | (2, Some(Value::Null)) => None,
            (2, Some(Value::String(id))) => Some(id.clone()),
            _ => return Err(Failure::Corrupt),
        };
        let mut listed = BTreeMap::new();
        for entry in object
            .get("files")
            .and_then(Value::as_array)
            .ok_or(Failure::Corrupt)?
        {
            let path = entry.get("path").and_then(Value::as_str);
            let digest = entry.get("sha256").and_then(Value::as_str);
            let (Some(path), Some(digest)) = (path, digest) else {
                return Err(Failure::Corrupt);
            };
            if listed.insert(path.to_owned(), digest.to_owned()).is_some() {
                return Err(Failure::Corrupt);
            }
        }
        Ok(Self {
            format,
            identity: Identity {
                instance: text("instance")?,
                env: text("env")?,
                origin: text("origin")?,
            },
            key_id: text("key_id")?,
            field_key_id,
            files: listed,
        })
    }

    fn encode(&self) -> Outcome<Vec<u8>> {
        let entries: Vec<BTreeMap<&str, &str>> = self
            .files
            .iter()
            .map(|(path, digest)| BTreeMap::from([("path", path.as_str()), ("sha256", digest)]))
            .collect();
        let manifest = BTreeMap::from([
            ("format", json!(self.format)),
            ("schema", json!(crate::schema::VERSION)),
            ("instance", json!(self.identity.instance)),
            ("env", json!(self.identity.env)),
            ("origin", json!(self.identity.origin)),
            ("key_id", json!(self.key_id)),
            ("field_key_id", json!(self.field_key_id)),
            ("encryption_key", json!("excluded")),
            ("provider_secret_files", json!("excluded")),
            ("files", json!(entries)),
        ]);
        let mut bytes = serde_json::to_vec(&manifest).map_err(|_| Failure::Storage)?;
        bytes.push(b'\n');
        Ok(bytes)
    }
}

/// One directory or file of a set, relative to the set, parents before children.
#[derive(Debug, Clone)]
pub struct Entry {
    pub path: String,
    pub dir: bool,
    pub bytes: u64,
}

fn walk_set(root: &Path, prefix: &str, depth: u32, out: &mut Vec<Entry>) -> Outcome<()> {
    if depth > 8 {
        return Err(Failure::Corrupt);
    }
    let mut names = Vec::new();
    for entry in fs::read_dir(root.join(prefix))? {
        names.push(
            entry?
                .file_name()
                .into_string()
                .map_err(|_| Failure::Corrupt)?,
        );
    }
    names.sort();
    for name in names {
        // Archive and font names come from entity names and digests, never from secrets.
        let data = matches!(prefix.split('/').next(), Some("archive" | "fonts"));
        if (!data && secret_name(&name)) || !plain_name(&name) {
            return Err(Failure::Corrupt);
        }
        let path = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        let meta = fs::symlink_metadata(root.join(&path))?;
        if private_dir(&meta) {
            out.push(Entry {
                path: path.clone(),
                dir: true,
                bytes: 0,
            });
            walk_set(root, &path, depth + 1, out)?;
        } else if private_file(&meta) {
            out.push(Entry {
                path,
                dir: false,
                bytes: meta.len(),
            });
        } else {
            return Err(Failure::Corrupt);
        }
    }
    Ok(())
}

/// The content of a set with its names, types and modes checked, but not its hashes.
pub fn entries(set: &Path) -> Outcome<Vec<Entry>> {
    if !private_dir(&fs::symlink_metadata(set).map_err(|_| Failure::Corrupt)?) {
        return Err(Failure::Corrupt);
    }
    let mut out = Vec::new();
    walk_set(set, "", 0, &mut out)?;
    Ok(out)
}

/// Checks the top level of a set against its format.
fn check_layout(entries: &[Entry], format: i64) -> Outcome<()> {
    let top: BTreeMap<&str, bool> = entries
        .iter()
        .filter(|entry| !entry.path.contains('/'))
        .map(|entry| (entry.path.as_str(), entry.dir))
        .collect();
    for required in ["web.db", "config", "instance.json", "manifest.json"] {
        match top.get(required) {
            Some(false) => {}
            Some(true) => return Err(Failure::Corrupt),
            None => return Err(Failure::Incomplete),
        }
    }
    let allowed = top.iter().all(|(name, dir)| match *name {
        "web.db" | "config" | "instance.json" | "manifest.json" => !dir,
        "files" => *dir,
        "archive" | "fonts" => *dir && format == 2,
        _ => false,
    });
    if allowed {
        Ok(())
    } else {
        Err(Failure::Corrupt)
    }
}

fn manifest_of(set: &Path) -> Outcome<Manifest> {
    Manifest::parse(&read_bounded(
        &set.join("manifest.json"),
        MAX_MANIFEST_BYTES,
    )?)
}

// ---------------------------------------------------------------- database

/// Opens a set's database without creating or changing anything beside it.
fn open_frozen(path: &Path) -> Outcome<Connection> {
    let mut uri = String::from("file:");
    for byte in path.as_os_str().as_encoded_bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/".contains(byte) {
            uri.push(*byte as char);
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri.push_str("?mode=ro&immutable=1");
    let db = Connection::open_with_flags(
        uri,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
    )?;
    db.execute_batch("PRAGMA trusted_schema=OFF")?;
    Ok(db)
}

/// The live database, for short reads beside the running server.
fn open_live(state_dir: &Path) -> Outcome<Connection> {
    let db = Connection::open_with_flags(
        state_dir.join("web.db"),
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON; PRAGMA busy_timeout=5000")?;
    Ok(db)
}

fn field_key_of(db: &Connection) -> Outcome<Option<String>> {
    Ok(db
        .query_row(
            "SELECT key_id FROM FW_EncryptionKey WHERE id=1",
            [],
            |row| row.get(0),
        )
        .optional()?)
}

/// True when the instance's current field key can read what needs `wanted`.
fn field_key_matches(state_dir: &Path, wanted: Option<&str>) -> bool {
    wanted.is_none_or(|id| crypto::existing_key_id(state_dir).as_deref() == Some(id))
}

/// The digests of the installed font files. A row the server cannot read names none.
const FONT_FILES: &str = "SELECT v.value FROM FW_Font,
     json_each(CASE WHEN json_valid(FW_Font.json) THEN FW_Font.json ELSE '{}' END, '$.variants') v
     WHERE v.type='text'";

/// Every blob, archive document and font the database refers to is listed with its hash.
/// Format 1 sets carry no archive or fonts, and only their live attachments are required.
fn check_references(db: &Connection, manifest: &Manifest) -> Outcome<()> {
    let present = |path: &str, digest: &str| {
        if manifest.files.get(path).map(String::as_str) == Some(digest) {
            Ok(())
        } else {
            Err(Failure::Incomplete)
        }
    };
    let blobs = |sql: &str, root: &str| -> Outcome<()> {
        let mut statement = db.prepare(sql)?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let sha: String = row.get(0)?;
            let folder = sha.get(..2).ok_or(Failure::Corrupt)?;
            present(&format!("{root}/{folder}/{sha}"), &sha)?;
        }
        Ok(())
    };
    blobs(
        "SELECT sha256 FROM FW_Attachment WHERE sha256 IS NOT NULL",
        "files",
    )?;
    if manifest.format == 2 {
        // An archived document keeps its attachments in the archive, not in files/.
        blobs(
            "SELECT r.sha256 FROM FW_ArchiveBlobRef r
             LEFT JOIN FW_ArchiveDocument d ON d.archiveId = r.archiveId
             WHERE d.restoredAt IS NULL",
            "archive/blobs",
        )?;
        let mut documents = db.prepare("SELECT payloadPath, checksum FROM FW_ArchiveDocument")?;
        let mut rows = documents.query([])?;
        while let Some(row) = rows.next()? {
            let path: String = row.get(0)?;
            let checksum: String = row.get(1)?;
            present(&format!("archive/{path}"), &checksum)?;
        }
        let mut fonts = db.prepare(FONT_FILES)?;
        let mut rows = fonts.query([])?;
        while let Some(row) = rows.next()? {
            let sha: String = row.get(0)?;
            present(&format!("fonts/{sha}.ttf"), &sha)?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- verify

/// Names, modes, hashes, database integrity, references and identity of one set
/// directory. Keys are compared by the callers that need them.
fn check_set(set: &Path) -> Outcome<Manifest> {
    let entries = entries(set)?;
    let manifest = manifest_of(set)?;
    check_layout(&entries, manifest.format)?;
    let present: BTreeMap<&str, ()> = entries
        .iter()
        .filter(|entry| !entry.dir && entry.path != "manifest.json")
        .map(|entry| (entry.path.as_str(), ()))
        .collect();
    if manifest
        .files
        .keys()
        .any(|path| !present.contains_key(path.as_str()))
    {
        return Err(Failure::Incomplete);
    }
    for path in present.keys() {
        let expected = manifest.files.get(*path).ok_or(Failure::Corrupt)?;
        if &hash_file(open_set_file(&set.join(path))?)? != expected {
            return Err(Failure::Corrupt);
        }
    }
    let identity = identity_of(
        &read_bounded(&set.join("config"), 64 * 1024)?,
        &read_bounded(&set.join("instance.json"), 64 * 1024)?,
    )?;
    if identity != manifest.identity {
        return Err(Failure::Corrupt);
    }
    let db = open_frozen(&set.join("web.db"))?;
    let version: i64 = db.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    let integrity: String = db.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
    if version != crate::schema::VERSION || integrity != "ok" {
        return Err(Failure::Corrupt);
    }
    let stored: (String, String, String) = db
        .query_row(
            "SELECT instance, env, origin FROM web_identity WHERE id=1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .map_err(|_| Failure::Corrupt)?;
    if (stored.0, stored.1, stored.2) != (identity.instance, identity.env, identity.origin) {
        return Err(Failure::Corrupt);
    }
    if manifest.format == 2 && field_key_of(&db)? != manifest.field_key_id {
        return Err(Failure::Corrupt);
    }
    check_references(&db, &manifest).map_err(|error| match error {
        Failure::Storage => Failure::Corrupt,
        other => other,
    })?;
    drop(db);
    crate::server::check_state(set).map_err(|_| Failure::Corrupt)?;
    Ok(manifest)
}

fn check_owner_instance(state_dir: &Path, manifest: &Manifest) -> Outcome<()> {
    if manifest.identity != state_identity(state_dir)? {
        return Err(Failure::WrongInstance);
    }
    if manifest.key_id != state_key_id(state_dir)? {
        return Err(Failure::KeyMismatch);
    }
    Ok(())
}

fn set_of(state_dir: &Path, name: &str) -> Outcome<PathBuf> {
    let set = existing_set(state_dir, name).ok_or(Failure::Corrupt)?;
    let parent = fs::symlink_metadata(backups_dir(state_dir))?;
    if private_dir(&parent) {
        Ok(set)
    } else {
        Err(Failure::Corrupt)
    }
}

fn verify_set(state_dir: &Path, name: &str) -> Outcome<(PathBuf, Manifest)> {
    let set = set_of(state_dir, name)?;
    let manifest = check_set(&set)?;
    check_owner_instance(state_dir, &manifest)?;
    let wanted = field_key_of(&open_frozen(&set.join("web.db"))?)?;
    if !field_key_matches(state_dir, wanted.as_deref()) {
        return Err(Failure::KeyMismatch);
    }
    Ok((set, manifest))
}

/// The full check of a set in the list, including that this instance can use it.
/// The result is remembered for the list.
pub fn verify(state_dir: &Path, name: &str) -> Outcome<()> {
    let result = verify_set(state_dir, name).map(|_| ());
    record_verified(state_dir, name, result.is_ok());
    result
}

fn verified_map(state_dir: &Path) -> BTreeMap<String, Value> {
    read_bounded(&backups_dir(state_dir).join(VERIFIED), 1024 * 1024)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Whether the database in the set has the application. Verify the set first.
pub fn holds_app(state_dir: &Path, name: &str, app: &str) -> bool {
    set_of(state_dir, name)
        .and_then(|set| open_frozen(&set.join("web.db")))
        .is_ok_and(|db| {
            db.query_row(
                "SELECT 1 FROM FW_Artifact WHERE kind='app' AND name=?1",
                [app],
                |_| Ok(()),
            )
            .is_ok()
        })
}

/// Best effort: a lost record only shows a set as not yet verified.
fn record_verified(state_dir: &Path, name: &str, ok: bool) {
    let dir = backups_dir(state_dir);
    if !real_backups_dir(state_dir) {
        return;
    }
    let mut map = verified_map(state_dir);
    map.retain(|known, _| existing_set(state_dir, known).is_some());
    if existing_set(state_dir, name).is_some() {
        map.insert(name.to_owned(), json!({"at": files::now_secs(), "ok": ok}));
    }
    let Ok(suffix) = random_suffix() else { return };
    let scratch = dir.join(format!("{VERIFIED}.{suffix}"));
    let written = create_private(&scratch).and_then(|mut file| {
        file.write_all(&serde_json::to_vec(&map).map_err(|_| Failure::Storage)?)?;
        fs::rename(&scratch, dir.join(VERIFIED))?;
        Ok(())
    });
    if written.is_err() {
        let _ = fs::remove_file(scratch);
    }
}

// ---------------------------------------------------------------- create

/// A live file to copy: path inside the set and its size.
fn walk_live(state_dir: &Path, relative: &str, out: &mut Vec<(String, u64)>) -> Outcome<()> {
    let listing = match fs::read_dir(state_dir.join(relative)) {
        Ok(listing) => listing,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    for entry in listing {
        let name = entry?
            .file_name()
            .into_string()
            .map_err(|_| Failure::Corrupt)?;
        // Uploads in progress and scratch files stay out, as do secrets among the files.
        // Archive paths hold entity names, which must not be taken for secrets.
        let scratch = (relative == "files" && name == "tmp")
            || ((relative == "fonts" || relative.starts_with("archive/"))
                && name.ends_with(".tmp"));
        let secret = relative.split('/').next() == Some("files") && secret_name(&name);
        if scratch || secret {
            continue;
        }
        if !plain_name(&name) {
            return Err(Failure::Corrupt);
        }
        let path = format!("{relative}/{name}");
        match fs::symlink_metadata(state_dir.join(&path)) {
            Ok(meta) if meta.is_dir() => walk_live(state_dir, &path, out)?,
            Ok(meta) if meta.is_file() => out.push((path, meta.len())),
            Ok(_) => return Err(Failure::Corrupt),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

fn live_files(state_dir: &Path) -> Outcome<Vec<(String, u64)>> {
    let mut out = Vec::new();
    for root in ["files", "archive", "fonts"] {
        match fs::symlink_metadata(state_dir.join(root)) {
            Ok(meta) if meta.is_dir() => walk_live(state_dir, root, &mut out)?,
            Ok(_) => return Err(Failure::Corrupt),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(out)
}

/// About how many bytes a new set takes.
pub fn estimate_bytes(state_dir: &Path) -> u64 {
    let database = fs::metadata(state_dir.join("web.db")).map_or(0, |meta| meta.len());
    live_files(state_dir).map_or(database, |files| {
        files
            .iter()
            .fold(database, |total, (_, bytes)| total + bytes)
    })
}

fn has_room(free: u64, needed: u64) -> bool {
    free >= needed.saturating_add(RESERVE_BYTES)
}

/// Refuses before anything is written when the set and the reserve would not fit.
pub fn check_space(state_dir: &Path) -> Outcome<()> {
    let (_, free) = archive::filesystem(state_dir).ok_or(Failure::Storage)?;
    if has_room(free, estimate_bytes(state_dir)) {
        Ok(())
    } else {
        Err(Failure::NoSpace)
    }
}

/// The backup directory, made private when it is new.
fn ensure_backups_dir(state_dir: &Path) -> Outcome<PathBuf> {
    let dir = backups_dir(state_dir);
    match fs::symlink_metadata(&dir) {
        Ok(meta) if private_dir(&meta) => {}
        Ok(_) => return Err(Failure::Storage),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            make_dirs(&dir)?;
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        }
        Err(error) => return Err(error.into()),
    }
    Ok(dir)
}

/// Removes what a crashed or killed job left behind. Call only as the one job.
fn remove_stale_in(dir: &Path) {
    let Ok(listing) = fs::read_dir(dir) else {
        return;
    };
    for entry in listing.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(SCRATCH_PREFIX) || name.starts_with(DELETE_PREFIX) {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

/// Clears the leftovers of an earlier job, at the start of the next one.
pub fn remove_stale(state_dir: &Path) {
    if !real_backups_dir(state_dir) {
        return;
    }
    remove_stale_in(&backups_dir(state_dir));
}

/// A name that is not in use, from the current time.
pub fn new_name(state_dir: &Path) -> String {
    let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ");
    let base = format!("formalys-{stamp}");
    let taken = |name: &str| fs::symlink_metadata(backups_dir(state_dir).join(name)).is_ok();
    if !taken(&base) {
        return base;
    }
    (2..)
        .map(|number| format!("{base}-{number}"))
        .find(|name| !taken(name))
        .unwrap_or(base)
}

/// Copies the database in chunks. Writes by others restart the copy; when that keeps
/// happening, it is finished in one step while `hold` keeps the writer out.
fn copy_database(state_dir: &Path, target: &Path, hold: &Hold<'_>) -> Outcome<()> {
    drop(create_private(target)?);
    let source = Connection::open_with_flags(
        state_dir.join("web.db"),
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    source.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON")?;
    let mut copy = Connection::open(target)?;
    {
        let backup = Backup::new(&source, &mut copy)?;
        let started = Instant::now();
        let mut restarts = 0;
        let mut left = i32::MAX;
        loop {
            let step = backup.step(PAGES_PER_STEP)?;
            if step == StepResult::Done {
                break;
            }
            if step == StepResult::More {
                let remaining = backup.progress().remaining;
                if remaining >= left {
                    restarts += 1;
                }
                left = remaining;
            }
            if restarts >= MAX_RESTARTS || started.elapsed() >= MAX_CHUNKED {
                let mut last = Err(Failure::Storage);
                hold(&mut || last = finish_copy(&backup));
                last?;
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    copy.close().map_err(|(_, error)| Failure::from(error))?;
    File::open(target)?.sync_all()?;
    Ok(())
}

fn finish_copy(backup: &Backup<'_, '_>) -> Outcome<()> {
    let started = Instant::now();
    loop {
        if backup.step(-1)? == StepResult::Done {
            return Ok(());
        }
        if started.elapsed() >= MAX_BUSY {
            return Err(Failure::Busy);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Makes the set `name` while the instance may be serving. Nothing appears in the list
/// unless the whole set passes its check. `phase` receives the progress words.
pub fn create(
    state_dir: &Path,
    name: &str,
    hold: &Hold<'_>,
    phase: &dyn Fn(&'static str),
) -> Outcome<()> {
    if !valid_name(name) {
        return Err(Failure::Storage);
    }
    let dir = ensure_backups_dir(state_dir)?;
    remove_stale_in(&dir);
    let identity = state_identity(state_dir)?;
    let key_id = state_key_id(state_dir)?;
    check_space(state_dir)?;
    let scratch = dir.join(format!("{SCRATCH_PREFIX}{}", random_suffix()?));
    make_dirs(&scratch)?;
    let cleanup = Cleanup(Some(scratch.clone()));
    let set = scratch.join("set");
    make_dirs(&set)?;

    phase("database");
    copy_database(state_dir, &set.join("web.db"), hold)?;
    let mut listed = BTreeMap::new();
    listed.insert(
        "web.db".to_owned(),
        hash_file(open_set_file(&set.join("web.db"))?)?,
    );

    // Files are copied after the database: whatever its rows name must already exist.
    phase("files");
    for path in ["config", "instance.json"] {
        let mut source = open_nofollow(&state_dir.join(path))?;
        listed.insert(path.to_owned(), copy_hashed(&mut source, &set.join(path))?);
    }
    for (path, _) in live_files(state_dir)? {
        let mut source = match open_nofollow(&state_dir.join(&path)) {
            Ok(source) => source,
            // Gone since the listing. The reference check decides whether it mattered.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        };
        let target = set.join(&path);
        make_dirs(target.parent().ok_or(Failure::Storage)?)?;
        listed.insert(path, copy_hashed(&mut source, &target)?);
    }

    let manifest = Manifest {
        format: 2,
        identity,
        key_id,
        field_key_id: field_key_of(&open_frozen(&set.join("web.db"))?)?,
        files: listed,
    };
    let mut file = create_private(&set.join("manifest.json"))?;
    file.write_all(&manifest.encode()?)?;
    file.sync_all()?;
    sync_tree(&set)?;

    phase("verifying");
    check_set(&set)?;
    let target = dir.join(name);
    if fs::symlink_metadata(&target).is_ok() {
        return Err(Failure::Storage);
    }
    fs::rename(&set, &target)?;
    sync_dir(&dir)?;
    sync_dir(state_dir)?;
    drop(cleanup);
    record_verified(state_dir, name, true);
    Ok(())
}

/// Removes a set from the list in one step, then deletes its content.
pub fn delete(state_dir: &Path, name: &str) -> Outcome<()> {
    let set = existing_set(state_dir, name).ok_or(Failure::Storage)?;
    let gone = backups_dir(state_dir).join(format!("{DELETE_PREFIX}{}", random_suffix()?));
    fs::rename(set, &gone)?;
    sync_dir(&backups_dir(state_dir))?;
    fs::remove_dir_all(gone)?;
    Ok(())
}

// ---------------------------------------------------------------- list and preview

fn list_one(
    state_dir: &Path,
    set: &Path,
    identity: Option<&Identity>,
    key_id: Option<&str>,
) -> Outcome<Value> {
    let entries = entries(set)?;
    let manifest = manifest_of(set)?;
    check_layout(&entries, manifest.format)?;
    let field = match manifest.format {
        1 => field_key_of(&open_frozen(&set.join("web.db"))?)?,
        _ => manifest.field_key_id.clone(),
    };
    Ok(json!({
        "readable": true,
        "bytes": entries.iter().map(|entry| entry.bytes).sum::<u64>(),
        "format": manifest.format,
        "fieldKeyMatches": field_key_matches(state_dir, field.as_deref()),
        "keyMatches": Some(manifest.key_id.as_str()) == key_id,
        "sameInstance": Some(&manifest.identity) == identity,
    }))
}

/// Every set, newest first. A set that cannot be read shows only its name and time.
pub fn list(state_dir: &Path) -> Outcome<Vec<Value>> {
    if fs::symlink_metadata(backups_dir(state_dir)).is_ok_and(|meta| !meta.is_dir()) {
        return Err(Failure::Storage);
    }
    let listing = match fs::read_dir(backups_dir(state_dir)) {
        Ok(listing) => listing,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let identity = state_identity(state_dir).ok();
    let key_id = state_key_id(state_dir).ok();
    let verified = verified_map(state_dir);
    let mut out = Vec::new();
    for entry in listing {
        let Ok(name) = entry?.file_name().into_string() else {
            continue;
        };
        let Some(created) = created_at(&name).filter(|_| valid_name(&name)) else {
            continue;
        };
        let set = backups_dir(state_dir).join(&name);
        let mut item = list_one(state_dir, &set, identity.as_ref(), key_id.as_deref())
            .map(|mut item| {
                item["lastVerified"] = verified.get(&name).cloned().unwrap_or(Value::Null);
                item
            })
            .unwrap_or_else(|_| json!({"readable": false}));
        item["name"] = json!(name);
        item["createdAt"] = json!(created);
        out.push(item);
    }
    let key = |item: &Value| {
        (
            item["createdAt"].as_i64(),
            item["name"].as_str().map(str::len),
            item["name"].as_str().map(str::to_owned),
        )
    };
    out.sort_by_key(|item| std::cmp::Reverse(key(item)));
    Ok(out)
}

struct Counts {
    json: Value,
    owner: Option<String>,
    sso: bool,
    archived: i64,
}

fn counts(db: &Connection) -> Outcome<Counts> {
    let one = |sql: &str| db.query_row(sql, [], |row| row.get::<_, i64>(0));
    let held = stats::counts(db)?;
    let owner = db
        .query_row(
            "SELECT a.email FROM FW_InstanceOwner o JOIN FW_Account a ON a.id=o.account_id
             UNION ALL SELECT email FROM FW_PendingSetup LIMIT 1",
            [],
            |row| row.get(0),
        )
        .optional()?;
    Ok(Counts {
        json: json!({
            "accounts": held.accounts,
            "apps": held.apps,
            "records": held.records,
            "attachments": held.attachments,
            "archived": held.archived,
        }),
        owner,
        sso: one("SELECT count(*) FROM FW_AuthConfig WHERE access_enabled=1 OR oidc_enabled=1")?
            > 0,
        archived: held.archived,
    })
}

fn setup_pending(db: &Connection) -> Outcome<bool> {
    Ok(
        db.query_row("SELECT count(*) FROM FW_PendingSetup", [], |row| {
            row.get::<_, i64>(0)
        })? > 0,
    )
}

/// True when the set was taken before the owner setup was finished: nobody could sign in
/// after a restore in the browser. A set that cannot be read is left to the full check.
pub fn owner_setup_pending(state_dir: &Path, name: &str) -> bool {
    set_of(state_dir, name)
        .and_then(|set| setup_pending(&open_frozen(&set.join("web.db"))?))
        .unwrap_or(false)
}

/// What a restore of this set would change. Reads the set without the full check,
/// which a restore runs before it touches anything.
pub fn preview(state_dir: &Path, name: &str) -> Outcome<Value> {
    let set = set_of(state_dir, name)?;
    let entries = entries(&set)?;
    let manifest = manifest_of(&set)?;
    check_layout(&entries, manifest.format)?;
    check_owner_instance(state_dir, &manifest)?;
    let db = open_frozen(&set.join("web.db"))?;
    let backup = counts(&db)?;
    let live = counts(&open_live(state_dir)?)?;
    let mut warnings = Vec::new();
    if backup.owner != live.owner {
        warnings.push("owner_differs");
    }
    if manifest.format == 1 && backup.archived > 0 {
        warnings.push("archives_missing");
    }
    if manifest.format == 1 && db.prepare(FONT_FILES)?.exists([])? {
        warnings.push("fonts_missing");
    }
    if !field_key_matches(state_dir, field_key_of(&db)?.as_deref()) {
        warnings.push("field_key_mismatch");
    }
    if setup_pending(&db)? {
        warnings.push("owner_setup_pending");
    }
    warnings.push("sessions_end");
    if backup.sso || live.sso {
        warnings.push("sso_off");
    }
    warnings.push("password_from_backup");
    Ok(json!({
        "name": name,
        "createdAt": created_at(name),
        "appVersion": null,
        "ownerEmail": backup.owner,
        "counts": backup.json,
        "current": live.json,
        "warnings": warnings,
    }))
}

// ---------------------------------------------------------------- prepare

/// The same changes `sanitize()` in the Home kit makes to a restored database.
fn sanitize(database: &Path, account: i64) -> Outcome<()> {
    let mut db = Connection::open_with_flags(
        database,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.execute_batch("PRAGMA trusted_schema=OFF")?;
    let tx = db.transaction()?;
    tx.execute_batch(
        "DELETE FROM FW_Session;
         DELETE FROM FW_OidcLogin;
         DELETE FROM FW_LinkIntent;
         UPDATE FW_PendingSetup SET setup_hash=NULL, setup_expires_at=NULL, setup_failures=0;
         UPDATE FW_AuthConfig SET access_enabled=0, oidc_enabled=0;",
    )?;
    tx.execute(
        "INSERT INTO FW_AuthAudit(account_id, operation, outcome) VALUES(?1, 'backup_restore', 'success')",
        params![account],
    )?;
    tx.commit()?;
    db.execute_batch("VACUUM")?;
    db.close().map_err(|(_, error)| Failure::from(error))?;
    File::open(database)?.sync_all()?;
    Ok(())
}

/// Verifies a set, then writes into `out` the database ready to be swapped in, with the
/// set's `files/`, `archive/` and `fonts/`. `out` must be new or empty.
pub fn prepare(state_dir: &Path, name: &str, out: &Path, account: i64) -> Outcome<()> {
    let (set, manifest) = verify_set(state_dir, name)?;
    let existed = out.exists();
    make_dirs(out)?;
    if fs::symlink_metadata(out)?.file_type().is_symlink() || fs::read_dir(out)?.next().is_some() {
        return Err(Failure::Storage);
    }
    fs::set_permissions(out, fs::Permissions::from_mode(0o700))?;
    let result = (|| {
        for root in ["files", "archive", "fonts"] {
            make_dirs(&out.join(root))?;
        }
        for (path, digest) in &manifest.files {
            if path == "config" || path == "instance.json" {
                continue;
            }
            let relative = Path::new(path);
            if !relative
                .components()
                .all(|part| matches!(part, Component::Normal(_)))
            {
                return Err(Failure::Corrupt);
            }
            let target = out.join(relative);
            make_dirs(target.parent().ok_or(Failure::Storage)?)?;
            // The bytes copied are checked, not only the ones verified a moment ago.
            if &copy_hashed(&mut open_set_file(&set.join(relative))?, &target)? != digest {
                return Err(Failure::Corrupt);
            }
        }
        sanitize(&out.join("web.db"), account)?;
        sync_tree(out)?;
        sync_dir(
            out.parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new(".")),
        )
    })();
    if result.is_err() {
        for root in ["files", "archive", "fonts"] {
            let _ = fs::remove_dir_all(out.join(root));
        }
        let _ = fs::remove_file(out.join("web.db"));
        if !existed {
            let _ = fs::remove_dir(out);
        }
    }
    result
}

// ---------------------------------------------------------------- archive download

const BLOCK: usize = 512;
/// The largest size the 11 octal digits of a header hold.
const MAX_HEADER_SIZE: u64 = 0o77_777_777_777;

fn octal(field: &mut [u8], value: u64) {
    let digits = field.len() - 1;
    let text = format!("{value:0digits$o}");
    field[..digits].copy_from_slice(&text.as_bytes()[text.len() - digits..]);
}

/// The `prefix` and `name` fields of a ustar header, when the path fits them.
fn split_path(path: &str) -> Option<(&str, &str)> {
    if path.len() <= 100 {
        return Some(("", path));
    }
    path.match_indices('/')
        .map(|(at, _)| (&path[..at], &path[at + 1..]))
        .find(|(prefix, name)| prefix.len() <= 155 && name.len() <= 100 && !name.is_empty())
}

fn header(path: &str, kind: u8, size: u64, meta: &Metadata, mtime: i64) -> [u8; BLOCK] {
    let mut block = [0u8; BLOCK];
    let (prefix, name) = split_path(path).unwrap_or_else(|| {
        // The real path is in the extended header before this one.
        let mut end = 100.min(path.len());
        while !path.is_char_boundary(end) {
            end -= 1;
        }
        ("", &path[..end])
    });
    block[..name.len()].copy_from_slice(name.as_bytes());
    let id = |value: u32| u64::from(value).min(0o777_7777);
    octal(
        &mut block[100..108],
        if kind == b'5' { 0o700 } else { 0o600 },
    );
    octal(&mut block[108..116], id(meta.uid()));
    octal(&mut block[116..124], id(meta.gid()));
    octal(&mut block[124..136], size.min(MAX_HEADER_SIZE));
    octal(&mut block[136..148], u64::try_from(mtime).unwrap_or(0));
    block[148..156].fill(b' ');
    block[156] = kind;
    block[257..263].copy_from_slice(b"ustar\0");
    block[263..265].copy_from_slice(b"00");
    block[345..345 + prefix.len()].copy_from_slice(prefix.as_bytes());
    let sum: u64 = block.iter().map(|byte| u64::from(*byte)).sum();
    octal(&mut block[148..155], sum);
    block
}

/// One pax record: its own length in decimal, the key and the value.
fn pax_record(key: &str, value: &str) -> String {
    let rest = format!(" {key}={value}\n");
    let mut length = rest.len() + 1;
    while length != rest.len() + length.to_string().len() {
        length = rest.len() + length.to_string().len();
    }
    format!("{length}{rest}")
}

fn pad(out: &mut dyn Write, size: u64) -> std::io::Result<()> {
    let tail = (size % BLOCK as u64) as usize;
    if tail != 0 {
        out.write_all(&[0; BLOCK][tail..])?;
    }
    Ok(())
}

fn member(
    out: &mut dyn Write,
    path: &str,
    kind: u8,
    size: u64,
    meta: &Metadata,
    mtime: i64,
) -> std::io::Result<()> {
    let mut extended = String::new();
    if split_path(path).is_none() {
        extended.push_str(&pax_record("path", path));
    }
    if size > MAX_HEADER_SIZE {
        extended.push_str(&pax_record("size", &size.to_string()));
    }
    if !extended.is_empty() {
        let length = extended.len() as u64;
        out.write_all(&header("PaxHeader", b'x', length, meta, mtime))?;
        out.write_all(extended.as_bytes())?;
        pad(out, length)?;
    }
    out.write_all(&header(path, kind, size, meta, mtime))
}

/// Copies exactly `size` bytes and fails when the file is not the one with `digest`.
fn copy_checked(
    file: &mut File,
    out: &mut dyn Write,
    size: u64,
    digest: &str,
) -> std::io::Result<()> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 256 * 1024];
    let mut left = size;
    while left > 0 {
        let want = buffer
            .len()
            .min(usize::try_from(left).unwrap_or(usize::MAX));
        let read = file.read(&mut buffer[..want])?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        out.write_all(&buffer[..read])?;
        left -= read as u64;
    }
    if left != 0 || file.read(&mut buffer[..1])? != 0 || files::hex(&hasher.finalize()) != digest {
        return Err(std::io::Error::other("a backup file changed"));
    }
    Ok(())
}

/// Writes the set as `NAME/...` in ustar with pax where a path or size needs it, keeping
/// the private modes so the extracted directory is a set again. Only the files the manifest
/// names are sent. A file that is missing or differs ends the stream without the tar end.
pub fn write_tar(set: &Path, name: &str, out: &mut dyn Write) -> std::io::Result<()> {
    let failed = |_: Failure| std::io::Error::other("the backup set cannot be read");
    let mtime = created_at(name).unwrap_or(0);
    let listed = entries(set).map_err(failed)?;
    let bytes = read_bounded(&set.join("manifest.json"), MAX_MANIFEST_BYTES).map_err(failed)?;
    let manifest = Manifest::parse(&bytes).map_err(failed)?;
    let own = files::hex(&Sha256::digest(&bytes));
    let mut sent = 0;
    member(
        out,
        &format!("{name}/"),
        b'5',
        0,
        &fs::symlink_metadata(set)?,
        mtime,
    )?;
    for entry in listed {
        let source = set.join(&entry.path);
        if entry.dir {
            let meta = fs::symlink_metadata(&source)?;
            member(
                out,
                &format!("{name}/{}/", entry.path),
                b'5',
                0,
                &meta,
                mtime,
            )?;
            continue;
        }
        let digest = if entry.path == "manifest.json" {
            &own
        } else if let Some(digest) = manifest.files.get(&entry.path) {
            sent += 1;
            digest
        } else {
            continue;
        };
        let mut file = open_set_file(&source).map_err(failed)?;
        let meta = file.metadata()?;
        let size = meta.len();
        member(
            out,
            &format!("{name}/{}", entry.path),
            b'0',
            size,
            &meta,
            mtime,
        )?;
        copy_checked(&mut file, out, size, digest)?;
        pad(out, size)?;
    }
    if sent != manifest.files.len() {
        return Err(std::io::Error::other("a backup file is missing"));
    }
    out.write_all(&[0; BLOCK * 2])?;
    out.flush()
}

// ---------------------------------------------------------------- command line

const USAGE: &str = "formalys-web instance backup-create --state-dir D | backup-verify --state-dir D --name N | backup-prepare --state-dir D --name N --out DIR --account ID | restore-protocol";

/// The offline commands of the runner. Like `instance check` they take no lock: the
/// caller holds it. The returned line is JSON; on failure it is printed here.
pub(crate) fn command(cmd: &str, args: &[String]) -> Result<String, (u8, String)> {
    let usage = || (2, USAGE.to_owned());
    let mut flags = BTreeMap::new();
    for pair in args.chunks(2) {
        let [flag, value] = pair else {
            return Err(usage());
        };
        if flags.insert(flag.as_str(), value.as_str()).is_some() {
            return Err(usage());
        }
    }
    let wanted: &[&str] = match cmd {
        "restore-protocol" => &[],
        "backup-create" => &["--state-dir"],
        "backup-verify" => &["--name", "--state-dir"],
        "backup-prepare" => &["--account", "--name", "--out", "--state-dir"],
        _ => return Err(usage()),
    };
    if !flags.keys().copied().eq(wanted.iter().copied()) {
        return Err(usage());
    }
    if cmd == "restore-protocol" {
        return Ok(r#"{"v":1}"#.to_owned());
    }
    let state_dir = Path::new(flags["--state-dir"]);
    let result = crate::server::check_state(state_dir)
        .map_err(|_| Failure::Storage)
        .and_then(|()| match cmd {
            "backup-create" => {
                let name = new_name(state_dir);
                create(state_dir, &name, &|step| step(), &|_| {})?;
                Ok(json!({"name": name}))
            }
            "backup-verify" => {
                let name = flags["--name"];
                verify(state_dir, name)?;
                Ok(json!({"name": name}))
            }
            _ => {
                let name = flags["--name"];
                let account = flags["--account"].parse().map_err(|_| Failure::Storage)?;
                prepare(state_dir, name, Path::new(flags["--out"]), account)?;
                Ok(json!({"name": name}))
            }
        });
    match result {
        Ok(value) => Ok(value.to_string()),
        Err(error) => {
            let line = json!({"error": error.code()}).to_string();
            println!("{line}");
            Err((1, format!("{cmd} failed: {}", error.code())))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_set_names_are_accepted() {
        for name in ["formalys-20261224T010203Z", "formalys-20261224T010203Z-12"] {
            assert!(valid_name(name), "{name}");
            assert!(created_at(name).is_some(), "{name}");
        }
        for name in [
            "..",
            "formalys-..",
            "formalys-20261224T010203Z/..",
            "formalys-20261224T010203Z%2f..",
            "formalys-20261224T010203Z-",
            "formalys-20261224T010203Z-a",
            "formalys-2026122T0102034Z",
            "formalys-20261224T010203",
        ] {
            assert!(!valid_name(name), "{name}");
        }
    }

    #[test]
    fn room_includes_the_reserve() {
        assert!(has_room(RESERVE_BYTES + 10, 10));
        assert!(!has_room(RESERVE_BYTES + 9, 10));
        assert!(!has_room(u64::MAX - 1, u64::MAX));
    }
}
