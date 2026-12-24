//! AES-256-GCM field encryption. The key file lives in the instance state directory.
use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine;
use rusqlite::{Connection, OptionalExtension};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

pub const ENCRYPTED_FIELD_MASK: &str = "••••••••";
pub const KEY_FILE_NAME: &str = "field-encryption.key";
const ENVELOPE_VERSION: &str = "v1";
const KEY_ID_DOMAIN: &[u8] = b"formalys-field-encryption-v1";

pub struct FieldEncryption {
    key: [u8; 32],
    key_id: String,
}

impl FieldEncryption {
    /// Open the instance key. A recorded key ID never causes a new key to be created.
    pub fn open(state_dir: &Path, db: Option<&Connection>) -> Result<Self, String> {
        let recorded = match db {
            Some(db) => recorded_key_id(db)?,
            None => None,
        };
        let key_path = key_path(state_dir);
        if key_path.exists() {
            let key = read_key_file(&key_path)?;
            let key_id = derive_key_id(&key);
            if let Some(expected) = recorded.as_deref()
                && expected != key_id
            {
                return Err(format!(
                    "The field encryption key file {KEY_FILE_NAME} does not match the key recorded for this instance"
                ));
            }
            return Ok(Self { key, key_id });
        }
        if recorded.is_some() {
            return Err(format!(
                "The field encryption key file {KEY_FILE_NAME} is missing"
            ));
        }
        fs::create_dir_all(state_dir).map_err(|err| err.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(state_dir, fs::Permissions::from_mode(0o700));
        }
        let mut key = [0u8; 32];
        getrandom::fill(&mut key).map_err(|err| err.to_string())?;
        if !write_private(&key_path, &encode_hex(&key))? {
            key = read_key_file(&key_path)?;
        }
        let key_id = derive_key_id(&key);
        Ok(Self { key, key_id })
    }

    pub fn key_id(&self) -> &str {
        &self.key_id
    }

    pub fn is_encrypted(&self, value: &str) -> bool {
        let parts: Vec<&str> = value.split(':').collect();
        parts.len() == 4
            && parts[0] == ENVELOPE_VERSION
            && decode_b64(parts[1]).is_ok_and(|bytes| bytes.len() == 12)
            && decode_b64(parts[2]).is_ok_and(|bytes| bytes.len() == 16)
    }

    /// Encrypt user plaintext. Envelope-shaped text is still encrypted.
    pub fn encrypt(&self, value: &str) -> Result<String, String> {
        self.encrypt_raw(value)
    }

    /// Used only by schema migration, which must stay idempotent.
    pub fn encrypt_if_plain(&self, value: &str) -> Result<String, String> {
        if self.is_encrypted(value) {
            Ok(value.to_string())
        } else {
            self.encrypt_raw(value)
        }
    }

    fn encrypt_raw(&self, value: &str) -> Result<String, String> {
        let mut iv = [0u8; 12];
        getrandom::fill(&mut iv).map_err(|err| err.to_string())?;
        let cipher = Aes256Gcm::new_from_slice(&self.key).map_err(|err| err.to_string())?;
        let encrypted = cipher
            .encrypt(Nonce::from_slice(&iv), value.as_bytes())
            .map_err(|_| "Encrypted value cannot be written".to_string())?;
        if encrypted.len() < 16 {
            return Err("Encrypted value cannot be written".into());
        }
        let (body, tag) = encrypted.split_at(encrypted.len() - 16);
        Ok(format!(
            "{ENVELOPE_VERSION}:{}:{}:{}",
            encode_b64(&iv),
            encode_b64(tag),
            encode_b64(body)
        ))
    }

    pub fn decrypt(&self, value: &str) -> Result<String, String> {
        let parts: Vec<&str> = value.split(':').collect();
        if parts.len() != 4 || parts[0] != ENVELOPE_VERSION {
            return Err(
                "Encrypted value cannot be decrypted; restore the matching secret key or replace the value"
                    .into(),
            );
        }
        let iv = decode_b64(parts[1])?;
        let tag = decode_b64(parts[2])?;
        let body = decode_b64(parts[3])?;
        if iv.len() != 12 || tag.len() != 16 {
            return Err(
                "Encrypted value cannot be decrypted; restore the matching secret key or replace the value"
                    .into(),
            );
        }
        let mut payload = body;
        payload.extend_from_slice(&tag);
        let cipher = Aes256Gcm::new_from_slice(&self.key).map_err(|err| err.to_string())?;
        let plain = cipher
            .decrypt(Nonce::from_slice(&iv), payload.as_ref())
            .map_err(|_| {
                "Encrypted value cannot be decrypted; restore the matching secret key or replace the value"
                    .to_string()
            })?;
        String::from_utf8(plain).map_err(|_| {
            "Encrypted value cannot be decrypted; restore the matching secret key or replace the value"
                .into()
        })
    }
}

/// The id of the key file on disk. Never creates a key.
pub(crate) fn existing_key_id(state_dir: &Path) -> Option<String> {
    read_key_file(&key_path(state_dir))
        .ok()
        .map(|key| derive_key_id(&key))
}

fn recorded_key_id(db: &Connection) -> Result<Option<String>, String> {
    db.query_row(
        "SELECT key_id FROM FW_EncryptionKey WHERE id=1",
        [],
        |row| row.get(0),
    )
    .optional()
    .map_err(|err| err.to_string())
}

fn derive_key_id(key: &[u8; 32]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(KEY_ID_DOMAIN);
    hasher.update(key);
    hasher
        .finalize()
        .iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn key_path(state_dir: &Path) -> PathBuf {
    state_dir.join(KEY_FILE_NAME)
}

fn read_key_file(path: &Path) -> Result<[u8; 32], String> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options
        .open(path)
        .map_err(|_| format!("The field encryption key file {KEY_FILE_NAME} cannot be opened"))?;
    let metadata = file
        .metadata()
        .map_err(|_| format!("The field encryption key file {KEY_FILE_NAME} cannot be opened"))?;
    if !metadata.is_file() {
        return Err(format!(
            "The field encryption key file {KEY_FILE_NAME} must be a regular file"
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = metadata.permissions().mode();
        if mode & 0o077 != 0 {
            return Err(format!(
                "The field encryption key file {KEY_FILE_NAME} must not be readable by other users"
            ));
        }
    }
    let mut hex = String::new();
    file.take(66)
        .read_to_string(&mut hex)
        .map_err(|_| format!("The field encryption key file {KEY_FILE_NAME} cannot be read"))?;
    if hex.len() == 66 {
        return Err(format!(
            "The field encryption key file {KEY_FILE_NAME} is invalid"
        ));
    }
    decode_hex(hex.trim())
}

/// Publish a complete key only if this request wins the creation race.
fn write_private(path: &Path, contents: &str) -> Result<bool, String> {
    let suffix = getrandom::u64().map_err(|err| err.to_string())?;
    let tmp = path.with_file_name(format!(".key.{suffix:016x}.tmp"));
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&tmp).map_err(|err| err.to_string())?;
    let result = (|| {
        file.write_all(contents.as_bytes())?;
        file.sync_all()?;
        match fs::hard_link(&tmp, path) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
            Err(error) => Err(error),
        }
    })();
    drop(file);
    let cleanup = fs::remove_file(&tmp);
    let created = result.map_err(|err| err.to_string())?;
    cleanup.map_err(|err| err.to_string())?;
    #[cfg(unix)]
    if let Some(dir) = path.parent() {
        File::open(dir)
            .and_then(|file| file.sync_all())
            .map_err(|err| err.to_string())?;
    }
    Ok(created)
}

fn encode_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn decode_hex(value: &str) -> Result<[u8; 32], String> {
    if value.len() != 64 {
        return Err("Invalid encryption key".into());
    }
    let mut out = [0u8; 32];
    for (index, chunk) in value.as_bytes().chunks(2).enumerate() {
        let hex = std::str::from_utf8(chunk).map_err(|_| "Invalid encryption key".to_string())?;
        out[index] =
            u8::from_str_radix(hex, 16).map_err(|_| "Invalid encryption key".to_string())?;
    }
    Ok(out)
}

fn encode_b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn decode_b64(value: &str) -> Result<Vec<u8>, String> {
    base64::engine::general_purpose::STANDARD
        .decode(value)
        .map_err(|_| {
            "Encrypted value cannot be decrypted; restore the matching secret key or replace the value"
                .into()
        })
}
