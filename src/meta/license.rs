//! Offline ISV licences matching EmuFramework 1.4.8.
//!
//! Signatures use the vendor Ed25519 public key over the payload's top-level
//! keys sorted with localeCompare. Installation identity, trusted keys and
//! installed licences stay outside metadata packages. A missing licence never
//! deletes data; it only makes the owning app and its dependents read-only.
use super::types::AppManifest;
use base64::Engine;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

const EXPIRING_MS: i64 = 30 * 86_400_000;

#[derive(Debug, Clone)]
pub struct LicenseError {
    pub message: String,
}

impl LicenseError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl std::fmt::Display for LicenseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

#[derive(Debug, Clone)]
pub struct LicenseStatus {
    pub status: String,
    pub blocked: bool,
    pub vendor: Option<String>,
    pub expires_at: Option<String>,
}

impl LicenseStatus {
    pub fn to_json(&self) -> Value {
        json!({
            "status": self.status,
            "blocked": self.blocked,
            "vendor": self.vendor,
            "expiresAt": self.expires_at,
        })
    }
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn iso8601_ms(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let millis = ms.rem_euclid(1000);
    let days = secs.div_euclid(86400);
    let tod = secs.rem_euclid(86400);
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{millis:03}Z",
        tod / 3600,
        (tod % 3600) / 60,
        tod % 60
    )
}

/// Parse an ISO-8601 UTC timestamp that ends with Z. Returns Unix milliseconds.
pub fn parse_utc_ms(value: &str) -> Option<i64> {
    if !value.ends_with('Z') {
        return None;
    }
    let body = &value[..value.len() - 1];
    let (date, time) = body.split_once('T')?;
    let mut date_parts = date.split('-');
    let year: i32 = date_parts.next()?.parse().ok()?;
    let month: u32 = date_parts.next()?.parse().ok()?;
    let day: u32 = date_parts.next()?.parse().ok()?;
    if date_parts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let (hms, frac) = match time.split_once('.') {
        Some((hms, frac)) => (hms, frac),
        None => (time, ""),
    };
    let mut time_parts = hms.split(':');
    let hour: u32 = time_parts.next()?.parse().ok()?;
    let minute: u32 = time_parts.next()?.parse().ok()?;
    let second: u32 = time_parts.next()?.parse().ok()?;
    if time_parts.next().is_some() || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let millis: u32 = if frac.is_empty() {
        0
    } else if frac.chars().all(|c| c.is_ascii_digit()) {
        let padded = format!("{frac:0<3}");
        padded.get(..3)?.parse().ok()?
    } else {
        return None;
    };
    let days = days_from_civil(year, month, day)?;
    Some(
        days * 86_400_000
            + i64::from(hour) * 3_600_000
            + i64::from(minute) * 60_000
            + i64::from(second) * 1_000
            + i64::from(millis),
    )
}

fn days_from_civil(year: i32, month: u32, day: u32) -> Option<i64> {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u32;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(i64::from(era) * 146097 + i64::from(doe) - 719468)
}

/// The signed bytes, as Emu builds them: the payload's top-level keys in
/// `localeCompare` order (array-index keys first, as in any JavaScript object).
/// Keys are compared without case first, then lower case before upper.
pub fn license_bytes(payload: &Value) -> Result<Vec<u8>, LicenseError> {
    let invalid = || LicenseError::new("Invalid license payload");
    let object = payload.as_object().ok_or_else(invalid)?;
    let index = |key: &str| match key.parse::<u32>() {
        Ok(number) if number.to_string() == key => number,
        _ => u32::MAX,
    };
    let upper = |key: &str| key.chars().map(char::is_uppercase).collect::<Vec<_>>();
    let mut keys: Vec<&String> = object.keys().collect();
    keys.sort_by(|a, b| {
        (index(a), a.to_lowercase(), upper(a)).cmp(&(index(b), b.to_lowercase(), upper(b)))
    });
    let mut out = String::from("{");
    for (position, key) in keys.into_iter().enumerate() {
        if position != 0 {
            out.push(',');
        }
        out.push_str(&serde_json::to_string(key).map_err(|_| invalid())?);
        out.push(':');
        out.push_str(&super::package::js_json(&object[key]).map_err(|_| invalid())?);
    }
    out.push('}');
    Ok(out.into_bytes())
}

fn uuid_v4() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("installation id");
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15]
    )
}

pub fn ensure_identity(db: &Connection) -> Result<(String, String), LicenseError> {
    let existing: Option<(String, String)> = db
        .query_row(
            "SELECT installation_id, customer FROM FW_LicenseIdentity WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|_| LicenseError::new("Licence store is unavailable"))?;
    if let Some(identity) = existing {
        return Ok(identity);
    }
    let installation_id = uuid_v4();
    db.execute(
        "INSERT INTO FW_LicenseIdentity(id, installation_id, customer) VALUES(1, ?1, '')",
        [&installation_id],
    )
    .map_err(|_| LicenseError::new("Licence store is unavailable"))?;
    Ok((installation_id, String::new()))
}

pub fn identity(db: &Connection) -> Result<Value, LicenseError> {
    let (installation_id, customer) = ensure_identity(db)?;
    Ok(json!({
        "installationId": installation_id,
        "customer": customer,
    }))
}

pub fn audit(db: &Connection, actor: &str, action: &str, detail: &str) -> Result<(), LicenseError> {
    db.execute(
        "INSERT INTO FW_LicenseAudit(created_at, actor, action, detail) VALUES(?1, ?2, ?3, ?4)",
        params![iso8601_ms(now_ms()), actor, action, detail],
    )
    .map_err(|_| LicenseError::new("Licence store is unavailable"))?;
    Ok(())
}

pub fn set_customer(db: &Connection, customer: &str, actor: &str) -> Result<(), LicenseError> {
    if customer.trim().is_empty() {
        return Err(LicenseError::new("Customer is required"));
    }
    let (_, current) = ensure_identity(db)?;
    if !current.is_empty() && current != customer {
        return Err(LicenseError::new(
            "Installation customer is already registered",
        ));
    }
    db.execute(
        "UPDATE FW_LicenseIdentity SET customer = ?1 WHERE id = 1",
        [customer],
    )
    .map_err(|_| LicenseError::new("Licence store is unavailable"))?;
    audit(db, actor, "customer", customer)
}

/// The raw key of a PEM SubjectPublicKeyInfo Ed25519 public key.
fn decode_pem_ed25519(public_key: &str) -> Result<[u8; 32], LicenseError> {
    // SPKI prefix for Ed25519: 30 2a 30 05 06 03 2b 65 70 03 21 00
    const PREFIX: &[u8] = &[
        0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
    ];
    let invalid = || LicenseError::new("An Ed25519 vendor public key is required");
    let body = public_key
        .trim()
        .strip_prefix("-----BEGIN PUBLIC KEY-----")
        .and_then(|rest| rest.strip_suffix("-----END PUBLIC KEY-----"))
        .ok_or_else(invalid)?;
    let body: String = body.split_whitespace().collect();
    let der = base64::engine::general_purpose::STANDARD
        .decode(body.as_bytes())
        .map_err(|_| invalid())?;
    der.strip_prefix(PREFIX)
        .and_then(|key| key.try_into().ok())
        .ok_or_else(invalid)
}

pub fn trust(
    db: &Connection,
    vendor: &str,
    public_key: &str,
    actor: &str,
) -> Result<(), LicenseError> {
    if vendor.trim().is_empty() {
        return Err(LicenseError::new(
            "An Ed25519 vendor public key is required",
        ));
    }
    decode_pem_ed25519(public_key)?;
    let old: Option<String> = db
        .query_row(
            "SELECT public_key FROM FW_LicenseVendor WHERE vendor = ?1",
            [vendor],
            |row| row.get(0),
        )
        .optional()
        .map_err(|_| LicenseError::new("Licence store is unavailable"))?;
    if let Some(old) = old {
        if old != public_key {
            return Err(LicenseError::new(
                "Vendor key is already registered; key replacement is not supported",
            ));
        }
        audit(db, actor, "trust-vendor", vendor)?;
        return Ok(());
    }
    db.execute(
        "INSERT INTO FW_LicenseVendor(vendor, public_key) VALUES(?1, ?2)",
        params![vendor, public_key],
    )
    .map_err(|_| LicenseError::new("Licence store is unavailable"))?;
    audit(db, actor, "trust-vendor", vendor)
}

fn verify_signature(public_key: &str, payload: &Value, signature: &str) -> bool {
    let Ok(key) = decode_pem_ed25519(public_key) else {
        return false;
    };
    let Ok(bytes) = license_bytes(payload) else {
        return false;
    };
    let Ok(sig) = base64::engine::general_purpose::STANDARD.decode(signature.as_bytes()) else {
        return false;
    };
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, key)
        .verify(&bytes, &sig)
        .is_ok()
}

fn payload_strings(payload: &Value) -> bool {
    payload.get("version").and_then(Value::as_i64) == Some(1)
        && [
            "vendor",
            "customer",
            "installationId",
            "app",
            "model",
            "notBefore",
            "expiresAt",
        ]
        .iter()
        .all(|key| payload.get(*key).and_then(Value::as_str).is_some())
}

pub fn install(
    db: &Connection,
    input: &Value,
    actor: &str,
    apps: &[AppManifest],
    now: i64,
) -> Result<(), LicenseError> {
    let result = install_inner(db, input, apps, now);
    match &result {
        Ok(()) => {
            let payload = &input["payload"];
            let _ = audit(
                db,
                actor,
                "install",
                &format!(
                    "{}/{} sequence {}",
                    payload.get("app").and_then(Value::as_str).unwrap_or(""),
                    payload.get("model").and_then(Value::as_str).unwrap_or(""),
                    payload.get("sequence").and_then(Value::as_i64).unwrap_or(0)
                ),
            );
        }
        Err(error) => {
            let _ = audit(db, actor, "rejected", &error.message);
        }
    }
    result
}

fn install_inner(
    db: &Connection,
    input: &Value,
    apps: &[AppManifest],
    now: i64,
) -> Result<(), LicenseError> {
    let payload = input
        .get("payload")
        .ok_or_else(|| LicenseError::new("Invalid license payload"))?;
    if !payload_strings(payload) {
        return Err(LicenseError::new("Invalid license payload"));
    }
    let vendor_id = payload["vendor"].as_str().unwrap_or("");
    let public_key: Option<String> = db
        .query_row(
            "SELECT public_key FROM FW_LicenseVendor WHERE vendor = ?1",
            [vendor_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|_| LicenseError::new("Licence store is unavailable"))?;
    let signature = input.get("signature").and_then(Value::as_str).unwrap_or("");
    if public_key
        .as_deref()
        .is_none_or(|key| !verify_signature(key, payload, signature))
    {
        return Err(LicenseError::new(
            "License signature is invalid or vendor is untrusted",
        ));
    }
    let (installation_id, customer) = ensure_identity(db)?;
    if customer.is_empty()
        || payload["customer"].as_str() != Some(customer.as_str())
        || payload["installationId"].as_str() != Some(installation_id.as_str())
    {
        return Err(LicenseError::new(
            "License belongs to another customer or installation",
        ));
    }
    let app = payload["app"].as_str().unwrap_or("");
    let model_name = payload["model"].as_str().unwrap_or("");
    let model = apps
        .iter()
        .find(|item| item.name == app)
        .and_then(|item| item.models.as_ref())
        .and_then(|models| models.iter().find(|model| model.name == model_name));
    let vendor_ok = model.is_some_and(|model| {
        model.layer == super::types::Layer::ISV
            && model
                .license
                .as_ref()
                .and_then(|license| license.get("vendor"))
                .and_then(Value::as_str)
                == Some(vendor_id)
    });
    if !vendor_ok {
        return Err(LicenseError::new(
            "License does not match an installed licensed ISV model",
        ));
    }
    let not_before = payload["notBefore"].as_str().unwrap_or("");
    let expires_at = payload["expiresAt"].as_str().unwrap_or("");
    let start = parse_utc_ms(not_before);
    let end = parse_utc_ms(expires_at);
    if start.is_none() || end.is_none() || start.unwrap() >= end.unwrap() || end.unwrap() <= now {
        return Err(LicenseError::new("License dates are invalid or expired"));
    }
    let sequence = payload.get("sequence").and_then(Value::as_i64).unwrap_or(0);
    if !(1..=9_007_199_254_740_991).contains(&sequence) {
        return Err(LicenseError::new("Invalid renewal sequence"));
    }
    let old: Option<(i64, String)> = db
        .query_row(
            "SELECT sequence, json FROM FW_ModelLicense WHERE app = ?1 AND model = ?2",
            params![app, model_name],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|_| LicenseError::new("Licence store is unavailable"))?;
    // After the app was removed, the licence it had may be installed again, not an older one.
    if let Some((old_sequence, json)) = &old
        && (sequence < *old_sequence || (sequence == *old_sequence && !json.is_empty()))
    {
        return Err(LicenseError::new("License renewal sequence must increase"));
    }
    // A removed app keeps only the sequence: there is no active licence to replace.
    if old.as_ref().is_some_and(|(_, json)| !json.is_empty()) && start.unwrap() > now {
        return Err(LicenseError::new(
            "Renewal must already be valid to avoid replacing an active license with a future license",
        ));
    }
    db.execute(
        "INSERT INTO FW_ModelLicense(app, model, json, sequence) VALUES(?1, ?2, ?3, ?4)
         ON CONFLICT(app, model) DO UPDATE SET json = excluded.json, sequence = excluded.sequence",
        params![app, model_name, input.to_string(), sequence],
    )
    .map_err(|_| LicenseError::new("Licence store is unavailable"))?;
    Ok(())
}

pub fn status(
    db: &Connection,
    app: &str,
    model: &super::types::AppModel,
    now: i64,
) -> LicenseStatus {
    match inspect(db, app, model, now) {
        Ok(status) => status,
        Err(_) => LicenseStatus {
            status: "invalid".into(),
            blocked: true,
            vendor: model
                .license
                .as_ref()
                .and_then(|license| license.get("vendor"))
                .and_then(Value::as_str)
                .map(str::to_string),
            expires_at: None,
        },
    }
}

fn inspect(
    db: &Connection,
    app: &str,
    model: &super::types::AppModel,
    now: i64,
) -> Result<LicenseStatus, LicenseError> {
    let Some(license) = &model.license else {
        return Ok(LicenseStatus {
            status: "not-required".into(),
            blocked: false,
            vendor: None,
            expires_at: None,
        });
    };
    let vendor = license
        .get("vendor")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let row: Option<String> = db
        .query_row(
            "SELECT json FROM FW_ModelLicense WHERE app = ?1 AND model = ?2",
            params![app, model.name],
            |row| row.get(0),
        )
        .optional()
        .map_err(|_| LicenseError::new("Licence store is unavailable"))?;
    // Empty after the app was removed: only the sequence is kept.
    let Some(json) = row.filter(|json| !json.is_empty()) else {
        return Ok(LicenseStatus {
            status: "missing".into(),
            blocked: true,
            vendor: Some(vendor),
            expires_at: None,
        });
    };
    let signed: Value = serde_json::from_str(&json).map_err(|_| LicenseError::new("invalid"))?;
    let payload = &signed["payload"];
    let trusted: Option<String> = db
        .query_row(
            "SELECT public_key FROM FW_LicenseVendor WHERE vendor = ?1",
            [&vendor],
            |row| row.get(0),
        )
        .optional()
        .map_err(|_| LicenseError::new("Licence store is unavailable"))?;
    let (installation_id, customer) = ensure_identity(db)?;
    let signature = signed
        .get("signature")
        .and_then(Value::as_str)
        .unwrap_or("");
    let valid = trusted.as_deref().is_some_and(|key| {
        payload["vendor"].as_str() == Some(vendor.as_str())
            && payload["app"].as_str() == Some(app)
            && payload["model"].as_str() == Some(model.name.as_str())
            && payload["installationId"].as_str() == Some(installation_id.as_str())
            && payload["customer"].as_str() == Some(customer.as_str())
            && verify_signature(key, payload, signature)
    });
    let expires_at = payload
        .get("expiresAt")
        .and_then(Value::as_str)
        .map(str::to_string);
    let not_before = payload
        .get("notBefore")
        .and_then(Value::as_str)
        .and_then(parse_utc_ms);
    let expires = expires_at.as_deref().and_then(parse_utc_ms);
    let status = if !valid {
        "invalid"
    } else if not_before.is_some_and(|start| now < start) {
        "not-yet-valid"
    } else if expires.is_some_and(|end| now >= end) {
        "expired"
    } else if expires.is_some_and(|end| end - now <= EXPIRING_MS) {
        "expiring"
    } else {
        "active"
    };
    Ok(LicenseStatus {
        blocked: !matches!(status, "active" | "expiring"),
        status: status.into(),
        vendor: Some(vendor),
        expires_at,
    })
}

pub fn blocked_apps(
    db: &Connection,
    apps: &[AppManifest],
    now: i64,
) -> HashMap<String, Vec<String>> {
    let mut blocked = HashMap::new();
    for app in apps {
        for model in app.models.iter().flatten() {
            let item = status(db, &app.name, model, now);
            if item.blocked {
                blocked
                    .entry(app.name.clone())
                    .or_insert_with(Vec::new)
                    .push(format!("{}/{}: {}", app.name, model.name, item.status));
            }
        }
    }
    let mut changed = true;
    while changed {
        changed = false;
        for app in apps {
            if blocked.contains_key(&app.name) {
                continue;
            }
            let deps: Vec<String> = app
                .depends_on
                .iter()
                .flatten()
                .filter(|name| blocked.contains_key(*name))
                .cloned()
                .collect();
            if !deps.is_empty() {
                let reasons = deps
                    .iter()
                    .flat_map(|name| blocked.get(name).cloned().unwrap_or_default())
                    .collect();
                blocked.insert(app.name.clone(), reasons);
                changed = true;
            }
        }
    }
    blocked
}

/// Refuse a write to an app's data when the app, or an app it depends on, has
/// a model whose licence is missing, invalid or expired. Call it inside the
/// write transaction, before commit: the data engine does, and an app data
/// import or replacement must too. Reads and exports stay open, and a missing
/// licence never deletes stored data.
pub fn assert_app_writable(
    db: &Connection,
    apps: &[AppManifest],
    app: Option<&str>,
    now: i64,
) -> Result<(), LicenseError> {
    let Some(app) = app.filter(|name| !name.is_empty() && *name != "system") else {
        return Ok(());
    };
    let licensed = |item: &AppManifest| item.models.iter().flatten().any(|m| m.license.is_some());
    if !apps.iter().any(licensed) {
        return Ok(());
    }
    if let Some(reasons) = blocked_apps(db, apps, now).get(app) {
        return Err(LicenseError::new(format!(
            "App '{app}' is read-only: {}",
            reasons.join("; ")
        )));
    }
    Ok(())
}

pub fn vendors(db: &Connection) -> Result<Vec<Value>, LicenseError> {
    let mut stmt = db
        .prepare("SELECT vendor, public_key FROM FW_LicenseVendor ORDER BY vendor")
        .map_err(|_| LicenseError::new("Licence store is unavailable"))?;
    let rows = stmt
        .query_map([], |row| {
            Ok(json!({
                "vendor": row.get::<_, String>(0)?,
                "publicKey": row.get::<_, String>(1)?,
            }))
        })
        .map_err(|_| LicenseError::new("Licence store is unavailable"))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|_| LicenseError::new("Licence store is unavailable"))?);
    }
    Ok(out)
}

pub fn license_audit(db: &Connection) -> Result<Vec<Value>, LicenseError> {
    let mut stmt = db
        .prepare(
            "SELECT id, created_at, actor, action, detail FROM FW_LicenseAudit ORDER BY id DESC LIMIT 100",
        )
        .map_err(|_| LicenseError::new("Licence store is unavailable"))?;
    let rows = stmt
        .query_map([], |row| {
            Ok(json!({
                "id": row.get::<_, i64>(0)?,
                "createdAt": row.get::<_, String>(1)?,
                "actor": row.get::<_, String>(2)?,
                "action": row.get::<_, String>(3)?,
                "detail": row.get::<_, String>(4)?,
            }))
        })
        .map_err(|_| LicenseError::new("Licence store is unavailable"))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|_| LicenseError::new("Licence store is unavailable"))?);
    }
    Ok(out)
}

pub fn record_package_audit(
    db: &Connection,
    account_id: i64,
    action: &str,
    app: &str,
    models: &str,
    checksum: &str,
    outcome: &str,
) {
    let _ = db.execute(
        "INSERT INTO FW_PackageAudit(account_id, action, app, models, checksum, outcome)
         VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
        params![account_id, action, app, models, checksum, outcome],
    );
    let _ = db.execute(
        "INSERT INTO FW_Audit(account_id, app, operation, revision, outcome)
         VALUES(?1, ?2, ?3, (SELECT revision FROM FW_Revision WHERE id=1), ?4)",
        params![account_id, app, action, outcome],
    );
}

/// Models whose names appear in more than one stored layer cannot be opened
/// as unique names in Emu's web store.
pub fn duplicate_name_warnings(artifacts: &[Value]) -> Vec<String> {
    let mut counts: BTreeMap<(String, String), HashSet<String>> = BTreeMap::new();
    for artifact in artifacts {
        let kind = artifact.get("kind").and_then(Value::as_str).unwrap_or("");
        if kind == "app" {
            continue;
        }
        let name = artifact.get("name").and_then(Value::as_str).unwrap_or("");
        let model = artifact.get("model").and_then(Value::as_str).unwrap_or("");
        counts
            .entry((kind.to_string(), name.to_string()))
            .or_default()
            .insert(model.to_string());
    }
    counts
        .into_iter()
        .filter(|(_, models)| models.len() > 1)
        .map(|((kind, name), models)| {
            format!(
                "{kind} '{name}' is stored in {} models and cannot be opened in Emu",
                models.len()
            )
        })
        .collect()
}
