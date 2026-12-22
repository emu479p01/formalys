//! Password, token and digest helpers. Secrets never appear in errors.
use argon2::{Algorithm, Argon2, Params, Version};
use sha2::{Digest, Sha256};

pub const MIN_PASSWORD_CHARS: usize = 12;
pub const SESSION_TTL_SECS: i64 = 12 * 60 * 60;
pub const SETUP_TTL_SECS: i64 = 15 * 60;
pub const SETUP_MAX_FAILURES: i64 = 10;
pub const LOGIN_MAX_FAILURES: i64 = 5;
pub const SOURCE_DELAY_AFTER: i64 = 30;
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

/// Anonymous callers allowed to wait for a hashing slot before new ones are
/// turned away.
pub const HASH_MAX_WAITERS: usize = 64;
/// Part of that queue kept for sources with no other hash in flight.
pub const HASH_NEW_SOURCE_RESERVE: usize = 16;
/// Hashes one source or one signed-in account may have running or queued.
/// Sized so an office behind one address can sign in together; queued waiters
/// still come out of the shared queue, so one source cannot fill it alone.
pub const HASH_PER_CLIENT: usize = 16;
/// Extra hashing slot, and its queue, that only signed-in callers can use.
pub const HASH_SIGNED_IN_SLOTS: usize = 1;
pub const HASH_SIGNED_IN_WAITERS: usize = 16;

/// Who asks for a hash. Decides which limits and which capacity apply.
#[derive(Debug, Clone)]
pub enum HashClient {
    Anonymous(String),
    SignedIn(i64),
}

impl HashClient {
    /// An IPv6 host usually owns a whole /64, so that counts as one source.
    pub fn source(source: &str) -> Self {
        let key = match source.parse() {
            Ok(std::net::IpAddr::V6(ip)) if ip.to_ipv4_mapped().is_none() => {
                let s = ip.segments();
                format!("{:x}:{:x}:{:x}:{:x}::/64", s[0], s[1], s[2], s[3])
            }
            _ => source.to_string(),
        };
        Self::Anonymous(key)
    }
}

#[derive(Default)]
struct HashLoad {
    in_flight: std::collections::HashMap<String, usize>,
    anonymous_waiting: usize,
    signed_in_waiting: usize,
}

fn hash_load() -> std::sync::MutexGuard<'static, HashLoad> {
    static LOAD: std::sync::OnceLock<std::sync::Mutex<HashLoad>> = std::sync::OnceLock::new();
    LOAD.get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|err| err.into_inner())
}

type Slots = std::sync::Arc<tokio::sync::Semaphore>;

fn hash_slots() -> &'static Slots {
    static SLOTS: std::sync::OnceLock<Slots> = std::sync::OnceLock::new();
    SLOTS.get_or_init(|| std::sync::Arc::new(tokio::sync::Semaphore::new(HASH_CONCURRENCY)))
}

fn signed_in_slots() -> &'static Slots {
    static SLOTS: std::sync::OnceLock<Slots> = std::sync::OnceLock::new();
    SLOTS.get_or_init(|| std::sync::Arc::new(tokio::sync::Semaphore::new(HASH_SIGNED_IN_SLOTS)))
}

/// One hash in flight for a client, also when the request is dropped.
struct Seat {
    key: String,
    first: bool,
}

impl Seat {
    fn take(client: &HashClient) -> Option<Self> {
        let key = match client {
            HashClient::Anonymous(source) => format!("source:{source}"),
            HashClient::SignedIn(account) => format!("account:{account}"),
        };
        let mut load = hash_load();
        let held = load.in_flight.entry(key.clone()).or_insert(0);
        if *held >= HASH_PER_CLIENT {
            return None;
        }
        *held += 1;
        let first = *held == 1;
        Some(Seat { key, first })
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        let mut load = hash_load();
        if let Some(held) = load.in_flight.get_mut(&self.key) {
            *held -= 1;
            if *held == 0 {
                load.in_flight.remove(&self.key);
            }
        }
    }
}

/// Counts one waiter, also when the waiting request is dropped.
struct Waiter {
    signed_in: bool,
}

impl Waiter {
    fn join(signed_in: bool, first: bool) -> Option<Self> {
        let mut load = hash_load();
        let (count, limit) = if signed_in {
            (&mut load.signed_in_waiting, HASH_SIGNED_IN_WAITERS)
        } else if first {
            (&mut load.anonymous_waiting, HASH_MAX_WAITERS)
        } else {
            (
                &mut load.anonymous_waiting,
                HASH_MAX_WAITERS - HASH_NEW_SOURCE_RESERVE,
            )
        };
        if *count >= limit {
            return None;
        }
        *count += 1;
        Some(Waiter { signed_in })
    }
}

impl Drop for Waiter {
    fn drop(&mut self) {
        let mut load = hash_load();
        if self.signed_in {
            load.signed_in_waiting -= 1;
        } else {
            load.anonymous_waiting -= 1;
        }
    }
}

/// Wait on the async side, so a queue never occupies blocking threads.
/// Both values are held until the hashing itself ends.
async fn acquire_hash_permit(
    client: HashClient,
) -> Result<(tokio::sync::OwnedSemaphorePermit, Seat), CryptoError> {
    let seat = Seat::take(&client).ok_or(CryptoError)?;
    if let Ok(permit) = hash_slots().clone().try_acquire_owned() {
        return Ok((permit, seat));
    }
    let signed_in = matches!(client, HashClient::SignedIn(_));
    let slots = if signed_in {
        if let Ok(permit) = signed_in_slots().clone().try_acquire_owned() {
            return Ok((permit, seat));
        }
        signed_in_slots()
    } else {
        hash_slots()
    };
    let _waiter = Waiter::join(signed_in, seat.first).ok_or(CryptoError)?;
    let permit = slots
        .clone()
        .acquire_owned()
        .await
        .map_err(|_| CryptoError)?;
    Ok((permit, seat))
}

/// Take every shared hashing slot, so tests can see what runs before hashing.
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
    client: HashClient,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, CryptoError> {
    let permit = acquire_hash_permit(client).await?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        work()
    })
    .await
    .map_err(|_| CryptoError)
}

/// Argon2id on a bounded blocking pool. Never call this while holding the database lock.
pub async fn hash_password_async(
    client: HashClient,
    password: String,
) -> Result<String, CryptoError> {
    hash_job(client, move || hash_password(&password)).await?
}

/// An error means the password was not checked; it is not a wrong password.
pub async fn verify_password_async(
    client: HashClient,
    password: String,
    stored: String,
) -> Result<bool, CryptoError> {
    hash_job(client, move || verify_password(&password, &stored)).await
}

pub async fn dummy_verify_async(client: HashClient, password: String) -> Result<(), CryptoError> {
    hash_job(client, move || dummy_verify(&password)).await
}
