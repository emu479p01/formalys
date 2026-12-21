//! Password, token and digest helpers. Secrets never appear in errors.
use argon2::{Algorithm, Argon2, Params, Version};
use sha2::{Digest, Sha256};

pub const MIN_PASSWORD_CHARS: usize = 12;
pub const SESSION_TTL_SECS: i64 = 12 * 60 * 60;
pub const SETUP_TTL_SECS: i64 = 15 * 60;
pub const SETUP_MAX_FAILURES: i64 = 10;
pub const LOGIN_MAX_FAILURES: i64 = 5;
pub const LOGIN_LOCK_SECS: i64 = 15 * 60;
pub const INVITE_TTL_SECS: i64 = 7 * 24 * 60 * 60;
pub const OIDC_TTL_SECS: i64 = 10 * 60;
pub const FRESH_SIGNIN_SECS: i64 = 5 * 60;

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
    let email = email.trim().to_ascii_lowercase();
    if email.len() < 3 || email.len() > 254 || email.contains(char::is_whitespace) {
        return None;
    }
    let (local, domain) = email.split_once('@')?;
    if local.is_empty() || domain.is_empty() || !domain.contains('.') || domain.starts_with('.') {
        return None;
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
