use crate::{
    access::{ActorVia, record_audit},
    auth::{Caller, store},
    data::open_crypto,
    http::error::{ApiError, ApiResult},
};
use axum::http::StatusCode;
use lettre::{
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
    message::{Mailbox, MultiPart, SinglePart},
    transport::smtp::{
        authentication::Credentials,
        client::{Tls, TlsParameters, TlsVersion},
    },
};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{path::Path, time::Duration};

const TIMEOUT: Duration = Duration::from_secs(15);
const MAX_RECIPIENTS: usize = 50;
const MAX_MESSAGE: usize = 1024 * 1024;
const SENDS_PER_HOUR: i64 = 30;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Settings {
    host: String,
    port: u16,
    secure: bool,
    username: String,
    encrypted_password: Option<String>,
    from_address: String,
    from_name: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            host: String::new(),
            port: 587,
            secure: false,
            username: String::new(),
            encrypted_password: None,
            from_address: String::new(),
            from_name: String::new(),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SettingsInput {
    host: String,
    port: Option<u16>,
    #[serde(default)]
    secure: bool,
    #[serde(default)]
    username: String,
    password: Option<String>,
    from_address: String,
    #[serde(default)]
    from_name: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Addresses {
    One(String),
    Many(Vec<String>),
}

impl Addresses {
    fn into_list(self) -> Vec<String> {
        match self {
            Self::One(one) => vec![one],
            Self::Many(many) => many,
        }
        .into_iter()
        .map(|entry| entry.trim_matches(' ').to_string())
        .filter(|entry| !entry.is_empty())
        .collect()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MailInput {
    to: Addresses,
    cc: Option<Addresses>,
    bcc: Option<Addresses>,
    reply_to: Option<String>,
    subject: String,
    text: Option<String>,
    html: Option<String>,
}

impl MailInput {
    pub(crate) fn test(to: String) -> Self {
        Self {
            to: Addresses::One(to),
            cc: None,
            bcc: None,
            reply_to: None,
            subject: "EmuFramework SMTP test".into(),
            text: Some("SMTP configuration is working.".into()),
            html: Some("<p>SMTP configuration is working.</p>".into()),
        }
    }
}

pub(crate) struct MailConnection {
    transport: AsyncSmtpTransport<Tokio1Executor>,
}

pub(crate) struct SendMail {
    connection: MailConnection,
    message: Message,
    message_id: String,
    recipients: Vec<String>,
}

fn load(db: &Connection) -> ApiResult<Settings> {
    let value: Option<String> = db
        .query_row(
            "SELECT value FROM FW_IntegrationSetting WHERE name = 'smtp'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    value
        .map(|value| serde_json::from_str(&value))
        .transpose()
        .map_err(|_| ApiError::internal())
        .map(Option::unwrap_or_default)
}

/// Reads the owner right on the given connection. Inside a write transaction
/// the caller passes that transaction, so the answer is the one that commits.
fn is_owner_now(db: &Connection, caller: &Caller) -> ApiResult<bool> {
    Ok(crate::access::account_enabled(db, caller.account_id)
        && store::is_owner(db, caller.account_id)?)
}

/// Audits a refusal and returns the error to send. The audit row must be
/// written on a connection outside any transaction that is rolled back.
fn deny(db: &Connection, caller: &Caller) -> ApiResult<ApiError> {
    record_audit(
        db,
        Some(caller.account_id),
        ActorVia::Session,
        "",
        "smtp.settings",
        "denied",
    )?;
    Ok(ApiError::forbidden())
}

pub(crate) fn owner(db: &Connection, caller: &Caller) -> ApiResult<()> {
    if is_owner_now(db, caller)? {
        Ok(())
    } else {
        Err(deny(db, caller)?)
    }
}

fn public_settings(settings: Settings) -> Value {
    json!({
        "configured": !settings.host.is_empty() && !settings.from_address.is_empty(),
        "host": settings.host, "port": settings.port, "secure": settings.secure,
        "username": settings.username, "passwordConfigured": settings.encrypted_password.is_some(),
        "fromAddress": settings.from_address, "fromName": settings.from_name,
    })
}

pub(crate) fn read_settings(db: &Connection, caller: &Caller) -> ApiResult<Value> {
    owner(db, caller)?;
    let settings = load(db)?;
    record_audit(
        db,
        Some(caller.account_id),
        ActorVia::Session,
        "",
        "smtp.settings.read",
        "success",
    )?;
    Ok(public_settings(settings))
}

pub(crate) fn save_settings(
    db: &mut Connection,
    directory: &Path,
    caller: &Caller,
    input: SettingsInput,
) -> ApiResult<Value> {
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    // The owner right is read again inside the transaction that writes, so a
    // revoked owner cannot write between the route check and the commit.
    if !is_owner_now(&tx, caller)? {
        tx.rollback()?;
        return Err(deny(db, caller)?);
    }
    let prior = load(&tx)?;
    let host = input.host.trim();
    let username = input.username.trim();
    let port = input.port.unwrap_or(587);
    let from_address = input.from_address.trim();
    let from_name = input.from_name.trim();
    if !valid_host(host)
        || port == 0
        || username.len() > 320
        || !header_safe(&input.username)
        || !header_safe(&input.from_address)
        || !header_safe(&input.from_name)
    {
        return Err(invalid("SMTP host, port, username or sender is invalid"));
    }
    let _ = mailbox(from_address)?;
    let credential_target_changed = prior.host != host
        || prior.port != port
        || prior.username != username
        || prior.secure != input.secure;
    let password = input.password.filter(|password| !password.is_empty());
    if password
        .as_ref()
        .is_some_and(|password| password.len() > 4096)
    {
        return Err(invalid("SMTP password is too long"));
    }
    if password.is_none()
        && ((credential_target_changed && prior.encrypted_password.is_some())
            || (!username.is_empty() && prior.encrypted_password.is_none()))
    {
        return Err(invalid(
            "Enter the SMTP password for these connection settings",
        ));
    }
    let encrypted_password = if let Some(password) = password {
        let key = open_crypto(directory, &tx).map_err(|_| ApiError::internal())?;
        tx.execute(
            "INSERT OR IGNORE INTO FW_EncryptionKey(id, key_id) VALUES(1, ?1)",
            [key.key_id()],
        )?;
        Some(key.encrypt(&password).map_err(|_| ApiError::internal())?)
    } else {
        prior.encrypted_password
    };
    let settings = Settings {
        host: host.to_owned(),
        port,
        secure: input.secure,
        username: username.to_owned(),
        encrypted_password,
        from_address: from_address.to_owned(),
        from_name: from_name.to_owned(),
    };
    let stored = serde_json::to_string(&settings).map_err(|_| ApiError::internal())?;
    tx.execute(
        "INSERT INTO FW_IntegrationSetting(name, value) VALUES('smtp', ?1)
         ON CONFLICT(name) DO UPDATE SET value = excluded.value, modified_at = unixepoch()",
        [stored],
    )?;
    record_audit(
        &tx,
        Some(caller.account_id),
        ActorVia::Session,
        "",
        "smtp.settings.write",
        "success",
    )?;
    tx.commit()?;
    Ok(public_settings(settings))
}

fn valid_host(host: &str) -> bool {
    host.parse::<std::net::IpAddr>().is_ok()
        || (!host.is_empty()
            && host.len() <= 253
            && host.trim_end_matches('.').split('.').all(|part| {
                !part.is_empty()
                    && part.len() <= 63
                    && !part.starts_with('-')
                    && !part.ends_with('-')
                    && part
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            }))
}

/// The owner's test message. The owner right and the send reservation are read
/// and written in one transaction, so a revoked owner reserves nothing.
pub(crate) fn prepare_test(
    db: &mut Connection,
    directory: &Path,
    caller: &Caller,
    to: String,
) -> ApiResult<SendMail> {
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    if !is_owner_now(&tx, caller)? {
        tx.rollback()?;
        return Err(deny(db, caller)?);
    }
    let prepared = prepare_send(
        &tx,
        directory,
        caller.account_id,
        ActorVia::Session,
        MailInput::test(to),
    );
    // The refusal of a send is audited inside prepare_send, so commit either way.
    tx.commit()?;
    prepared
}

pub(crate) fn prepare_verify(
    db: &Connection,
    directory: &Path,
    caller: &Caller,
) -> ApiResult<MailConnection> {
    owner(db, caller)?;
    connection(db, directory, &load(db)?)
}

fn connection(db: &Connection, directory: &Path, settings: &Settings) -> ApiResult<MailConnection> {
    if settings.host.is_empty() {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "smtp_not_configured",
            "SMTP is not configured",
        ));
    }
    let tls = TlsParameters::builder(settings.host.clone())
        .set_min_tls_version(TlsVersion::Tlsv12)
        .build_rustls()
        .map_err(|_| unavailable("TLS configuration"))?;
    let tls = if settings.secure {
        Tls::Wrapper(tls)
    } else {
        Tls::Required(tls)
    };
    let mut builder = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&settings.host)
        .port(settings.port)
        .tls(tls)
        .timeout(Some(TIMEOUT));
    if !settings.username.is_empty() {
        let encrypted = settings
            .encrypted_password
            .as_deref()
            .ok_or_else(ApiError::internal)?;
        let key = open_crypto(directory, db).map_err(|_| ApiError::internal())?;
        let password = key.decrypt(encrypted).map_err(|_| ApiError::internal())?;
        builder = builder.credentials(Credentials::new(settings.username.clone(), password));
    }
    Ok(MailConnection {
        transport: builder.build(),
    })
}

impl MailConnection {
    pub(crate) async fn verify(self) -> ApiResult<Value> {
        match tokio::time::timeout(TIMEOUT, self.transport.test_connection()).await {
            Ok(Ok(true)) => Ok(json!({"ok": true})),
            Ok(_) => Err(unavailable("verification")),
            Err(_) => Err(unavailable("timeout")),
        }
    }
}

pub(crate) fn prepare_send(
    db: &Connection,
    directory: &Path,
    account_id: i64,
    via: ActorVia,
    input: MailInput,
) -> ApiResult<SendMail> {
    let settings = load(db)?;
    let to = input.to.into_list();
    let cc = input.cc.map_or_else(Vec::new, Addresses::into_list);
    let bcc = input.bcc.map_or_else(Vec::new, Addresses::into_list);
    let subject = input.subject;
    let text = input.text.unwrap_or_default();
    let html = input.html.unwrap_or_default();
    if to.is_empty() || to.len() + cc.len() + bcc.len() > MAX_RECIPIENTS {
        return Err(invalid(
            "Email requires a To recipient and allows at most 50 recipients",
        ));
    }
    if subject.trim().is_empty() || !header_safe(&subject) || (text.is_empty() && html.is_empty()) {
        return Err(invalid("Email requires a valid subject and text or HTML"));
    }
    if subject.len() + text.len() + html.len() > MAX_MESSAGE {
        return Err(invalid("Email content exceeds 1 MiB"));
    }
    let connection = connection(db, directory, &settings)?;
    let mut from = mailbox(&settings.from_address)?;
    if !settings.from_name.is_empty() {
        from.name = Some(settings.from_name);
    }
    let message_id = format!(
        "<{:016x}{:016x}@formalys>",
        getrandom::u64().map_err(|_| ApiError::internal())?,
        getrandom::u64().map_err(|_| ApiError::internal())?
    );
    let mut message = Message::builder()
        .from(from)
        .subject(subject)
        .message_id(Some(message_id.clone()));
    let mut recipients = Vec::new();
    for (list, add) in [
        (to, lettre::message::MessageBuilder::to as fn(_, _) -> _),
        (cc, lettre::message::MessageBuilder::cc),
        (bcc, lettre::message::MessageBuilder::bcc),
    ] {
        for address in list {
            let parsed = mailbox(&address)?;
            recipients.push(parsed.email.to_string());
            message = add(message, parsed);
        }
    }
    if let Some(reply_to) = input.reply_to.as_deref() {
        message = message.reply_to(mailbox(reply_to)?);
    }
    let message = match (text.is_empty(), html.is_empty()) {
        (false, false) => message.multipart(MultiPart::alternative_plain_html(text, html)),
        (true, false) => message.singlepart(SinglePart::html(html)),
        _ => message.singlepart(SinglePart::plain(text)),
    }
    .map_err(|_| invalid("Email could not be formatted"))?;

    // A single conditional statement reserves the attempt even with concurrent senders.
    db.execute(
        "DELETE FROM FW_MailAttempt WHERE attempted_at <= unixepoch() - 3600",
        [],
    )?;
    let reserved = db.execute(
        "INSERT INTO FW_MailAttempt(account_id) SELECT ?1 WHERE
         (SELECT count(*) FROM FW_MailAttempt WHERE account_id = ?1 AND attempted_at > unixepoch() - 3600) < ?2",
        rusqlite::params![account_id, SENDS_PER_HOUR],
    )?;
    if reserved == 0 {
        record_audit(db, Some(account_id), via, "", "smtp.send", "denied")?;
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "smtp_rate_limit",
            "Email rate limit reached",
        ));
    }
    record_audit(
        db,
        Some(account_id),
        via,
        "",
        "smtp.send.attempt",
        "success",
    )?;
    Ok(SendMail {
        connection,
        message,
        message_id,
        recipients,
    })
}

impl SendMail {
    pub(crate) async fn send(self, budget: Duration) -> ApiResult<Value> {
        match tokio::time::timeout(
            TIMEOUT.min(budget),
            self.connection.transport.send(self.message),
        )
        .await
        {
            Ok(Ok(_)) => Ok(
                json!({"messageId": self.message_id, "accepted": self.recipients, "rejected": []}),
            ),
            Ok(Err(_)) => Err(unavailable("delivery")),
            Err(_) => Err(unavailable("timeout")),
        }
    }
}

pub(crate) fn audit_result(
    db: &Connection,
    account_id: i64,
    via: ActorVia,
    operation: &str,
    result: &ApiResult<Value>,
) -> ApiResult<()> {
    let outcome = if result.is_ok() { "success" } else { "failed" };
    record_audit(db, Some(account_id), via, "", operation, outcome)?;
    Ok(())
}

fn mailbox(input: &str) -> ApiResult<Mailbox> {
    if !header_safe(input) || input.len() > 1024 {
        return Err(invalid("Invalid email address"));
    }
    input
        .parse::<Mailbox>()
        .map_err(|_| invalid("Invalid email address"))
}

fn header_safe(input: &str) -> bool {
    !input.chars().any(char::is_control)
}

fn invalid(message: &str) -> ApiError {
    ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "invalid_smtp", message)
}

fn unavailable(stage: &str) -> ApiError {
    eprintln!("SMTP operation failed ({stage})");
    ApiError::new(
        StatusCode::BAD_GATEWAY,
        "smtp_failed",
        "SMTP operation failed",
    )
}
