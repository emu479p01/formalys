//! Password, token and digest helpers. Secrets never appear in errors.
use argon2::{Algorithm, Argon2, Params, Version};
use sha2::{Digest, Sha256};

pub const MIN_PASSWORD_CHARS: usize = 12;
pub const SESSION_TTL_SECS: i64 = 12 * 60 * 60;
pub const SETUP_TTL_SECS: i64 = 15 * 60;
pub const SETUP_MAX_FAILURES: i64 = 10;
pub const LOGIN_MAX_FAILURES: i64 = 5;
pub const SOURCE_DELAY_AFTER: i64 = 5;
pub const ACCOUNT_SLOW_AFTER: i64 = 10;
pub const LOGIN_LOCK_SECS: i64 = 15 * 60;
pub const CONFIRM_MAX_FAILURES: i64 = 5;
pub const INVITE_TTL_SECS: i64 = 7 * 24 * 60 * 60;
pub const OIDC_TTL_SECS: i64 = 10 * 60;
pub const FRESH_SIGNIN_SECS: i64 = 5 * 60;
pub const LINK_ALLOW_SECS: i64 = 7 * 24 * 60 * 60;
pub const LINK_INTENT_SECS: i64 = 10 * 60;
pub const SESSION_MAX_PER_ACCOUNT: i64 = 10;
pub const HASH_CONCURRENCY: usize = 2;

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[derive(Debug)]
pub struct CryptoError;

pub fn random_bytes(n: usize) -> Result<Vec<u8>, CryptoError> {
    let mut bytes = vec![0u8; n];
    getrandom::fill(&mut bytes).map_err(|_| CryptoError)?;
    Ok(bytes)
}

pub fn random_token() -> Result<String, CryptoError> {
    Ok(hex(&random_bytes(32)?))
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn sha256(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

pub fn digest_token(token: &str) -> Vec<u8> {
    sha256(token.as_bytes()).to_vec()
}

pub fn constant_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub fn normalize_email(email: &str) -> Option<String> {
    let email = email.trim();
    if email.len() < 3 || email.len() > 254 {
        return None;
    }
    if !email.is_ascii() {
        return None;
    }
    if email.bytes().any(|b| b < 0x21 || b == 0x7f) {
        return None;
    }
    let email = email.to_ascii_lowercase();
    let (local, domain) = email.split_once('@')?;
    if local.is_empty() || domain.is_empty() || local.contains('@') || domain.contains('@') {
        return None;
    }
    if local.starts_with('.') || local.ends_with('.') || local.contains("..") {
        return None;
    }
    if !local
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'+' | b'-'))
    {
        return None;
    }
    let labels: Vec<&str> = domain.split('.').collect();
    if labels.len() < 2 {
        return None;
    }
    for label in labels {
        if label.is_empty() || label.len() > 63 {
            return None;
        }
        if label.starts_with('-') || label.ends_with('-') {
            return None;
        }
        if !label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return None;
        }
    }
    Some(email)
}

pub fn password_ok(password: &str) -> bool {
    let n = password.chars().count();
    (MIN_PASSWORD_CHARS..=1024).contains(&n)
}

fn argon2() -> Argon2<'static> {
    Argon2::new(Algorithm::Argon2id, Version::V0x13, Params::default())
}

pub fn hash_password(password: &str) -> Result<String, CryptoError> {
    let salt = random_bytes(16)?;
    let mut out = [0u8; 32];
    argon2()
        .hash_password_into(password.as_bytes(), &salt, &mut out)
        .map_err(|_| CryptoError)?;
    Ok(format!("argon2id${}${}", hex(&salt), hex(&out)))
}

pub fn verify_password(password: &str, stored: &str) -> bool {
    let mut parts = stored.split('$');
    if parts.next() != Some("argon2id") {
        return false;
    }
    let Some(salt_hex) = parts.next() else {
        return false;
    };
    let Some(hash_hex) = parts.next() else {
        return false;
    };
    if parts.next().is_some() {
        return false;
    }
    let Ok(salt) = decode_hex(salt_hex) else {
        return false;
    };
    let Ok(expected) = decode_hex(hash_hex) else {
        return false;
    };
    let mut out = vec![0u8; expected.len()];
    if argon2()
        .hash_password_into(password.as_bytes(), &salt, &mut out)
        .is_err()
    {
        return false;
    }
    constant_eq(&out, &expected)
}

fn decode_hex(text: &str) -> Result<Vec<u8>, CryptoError> {
    if !text.len().is_multiple_of(2) {
        return Err(CryptoError);
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).map_err(|_| CryptoError))
        .collect()
}

const SETUP_ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

pub fn generate_setup_code() -> Result<String, CryptoError> {
    let bytes = random_bytes(10)?;
    let mut chars = String::new();
    for (i, b) in bytes.iter().enumerate() {
        if i == 5 {
            chars.push('-');
        }
        chars.push(SETUP_ALPHABET[(*b as usize) % SETUP_ALPHABET.len()] as char);
    }
    Ok(chars)
}

pub fn normalize_setup_code(code: &str) -> String {
    code.chars()
        .filter(|c| *c != '-' && !c.is_whitespace())
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

pub fn hash_setup_code(code: &str) -> Vec<u8> {
    sha256(normalize_setup_code(code).as_bytes()).to_vec()
}

pub fn pkce_challenge(verifier: &str) -> String {
    base64_url(&sha256(verifier.as_bytes()))
}

pub fn base64_url(data: &[u8]) -> String {
    base64::Engine::encode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, data)
}

pub fn dummy_verify(password: &str) {
    let _ = verify_password(
        password,
        "argon2id$00000000000000000000000000000000$0000000000000000000000000000000000000000000000000000000000000000",
    );
}

/// Callers allowed to wait for a hashing slot before new ones are turned away.
pub const HASH_MAX_WAITERS: usize = 64;

static HASH_WAITERS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn hash_slots() -> &'static std::sync::Arc<tokio::sync::Semaphore> {
    static SLOTS: std::sync::OnceLock<std::sync::Arc<tokio::sync::Semaphore>> =
        std::sync::OnceLock::new();
    SLOTS.get_or_init(|| std::sync::Arc::new(tokio::sync::Semaphore::new(HASH_CONCURRENCY)))
}

/// Counts one waiter, also when the waiting request is dropped.
struct Waiter;

impl Waiter {
    fn join() -> Option<Self> {
        use std::sync::atomic::Ordering::SeqCst;
        HASH_WAITERS
            .try_update(SeqCst, SeqCst, |n| (n < HASH_MAX_WAITERS).then_some(n + 1))
            .ok()
            .map(|_| Waiter)
    }
}

impl Drop for Waiter {
    fn drop(&mut self) {
        HASH_WAITERS.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Wait on the async side, so a queue never occupies blocking threads.
/// The permit is owned: it stays taken until the hashing itself ends.
async fn acquire_hash_permit() -> Result<tokio::sync::OwnedSemaphorePermit, CryptoError> {
    if let Ok(permit) = hash_slots().clone().try_acquire_owned() {
        return Ok(permit);
    }
    let _waiter = Waiter::join().ok_or(CryptoError)?;
    hash_slots()
        .clone()
        .acquire_owned()
        .await
        .map_err(|_| CryptoError)
}

/// Take every hashing slot, so tests can see what runs before hashing.
#[doc(hidden)]
pub async fn hold_hash_slots() -> Vec<tokio::sync::OwnedSemaphorePermit> {
    let mut held = Vec::new();
    for _ in 0..HASH_CONCURRENCY {
        if let Ok(permit) = hash_slots().clone().acquire_owned().await {
            held.push(permit);
        }
    }
    held
}

async fn hash_job<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, CryptoError> {
    let permit = acquire_hash_permit().await?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        work()
    })
    .await
    .map_err(|_| CryptoError)
}

/// Argon2id on a bounded blocking pool. Never call this while holding the database lock.
pub async fn hash_password_async(password: String) -> Result<String, CryptoError> {
    hash_job(move || hash_password(&password)).await?
}

/// An error means the password was not checked; it is not a wrong password.
pub async fn verify_password_async(password: String, stored: String) -> Result<bool, CryptoError> {
    hash_job(move || verify_password(&password, &stored)).await
}

pub async fn dummy_verify_async(password: String) -> Result<(), CryptoError> {
    hash_job(move || dummy_verify(&password)).await
}
