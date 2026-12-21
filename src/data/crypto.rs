//! AES-256-GCM field encryption. The key file lives in the instance state directory.
use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

pub const ENCRYPTED_FIELD_MASK: &str = "••••••••";
const ENVELOPE_VERSION: &str = "v1";

pub struct FieldEncryption {
    key: [u8; 32],
    key_id: String,
}

impl FieldEncryption {
    pub fn open(state_dir: &Path) -> Result<Self, String> {
        let key_path = key_path(state_dir);
        let id_path = key_id_path(state_dir);
        if key_path.exists() {
            let hex = fs::read_to_string(&key_path).map_err(|err| err.to_string())?;
            let bytes = decode_hex(hex.trim())?;
            let key_id = fs::read_to_string(&id_path)
                .unwrap_or_else(|_| "unknown".into())
                .trim()
                .to_string();
            return Ok(Self { key: bytes, key_id });
        }
        fs::create_dir_all(state_dir).map_err(|err| err.to_string())?;
        let mut key = [0u8; 32];
        getrandom::fill(&mut key).map_err(|err| err.to_string())?;
        let mut id_bytes = [0u8; 8];
        getrandom::fill(&mut id_bytes).map_err(|err| err.to_string())?;
        let key_id = format!("{:016x}", u64::from_le_bytes(id_bytes));
        write_private(&key_path, &encode_hex(&key))?;
        write_private(&id_path, &key_id)?;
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

    pub fn encrypt(&self, value: &str) -> Result<String, String> {
        if self.is_encrypted(value) {
            return Ok(value.to_string());
        }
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

fn key_path(state_dir: &Path) -> PathBuf {
    state_dir.join("field-encryption.key")
}
fn key_id_path(state_dir: &Path) -> PathBuf {
    state_dir.join("field-encryption.key-id")
}

fn write_private(path: &Path, contents: &str) -> Result<(), String> {
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path).map_err(|err| err.to_string())?;
    file.write_all(contents.as_bytes())
        .map_err(|err| err.to_string())?;
    Ok(())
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
