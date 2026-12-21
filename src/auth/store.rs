//! Database operations for identity. Callers never put secrets in errors.
use super::crypto::{self, digest_token, now};
use crate::http::error::{ApiError, ApiResult};
use rusqlite::{Connection, OptionalExtension, Transaction, params};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Local,
    Access,
    Oidc,
}

impl Mode {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "local" => Some(Self::Local),
            "access" => Some(Self::Access),
            "oidc" => Some(Self::Oidc),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Access => "access",
            Self::Oidc => "oidc",
        }
    }
}

#[derive(Debug, Clone)]
pub struct AuthConfig {
    pub mode: Mode,
    pub owner_email: String,
    pub access_issuer: Option<String>,
    pub access_aud: Option<String>,
    pub oidc_issuer: Option<String>,
    pub oidc_client_id: Option<String>,
    pub oidc_secret: Option<String>,
    pub branding_title: String,
}

#[derive(Debug, Clone)]
pub struct Account {
    pub id: i64,
    pub email: String,
    pub display_name: String,
    pub locale: String,
    pub enabled: bool,
}

pub fn tables_ready(db: &Connection) -> bool {
    db.query_row(
        "SELECT 1 FROM sqlite_schema WHERE type='table' AND name='FW_AuthConfig'",
        [],
        |_| Ok(()),
    )
    .optional()
    .ok()
    .flatten()
    .is_some()
}

pub fn load_config(db: &Connection) -> rusqlite::Result<Option<AuthConfig>> {
    if !tables_ready(db) {
        return Ok(None);
    }
    db.query_row(
        "SELECT mode, owner_email, access_issuer, access_aud, oidc_issuer, oidc_client_id, oidc_secret, branding_title FROM FW_AuthConfig WHERE id=1",
        [],
        |r| {
            Ok(AuthConfig {
                mode: Mode::parse(&r.get::<_, String>(0)?).unwrap_or(Mode::Local),
                owner_email: r.get(1)?,
                access_issuer: r.get(2)?,
                access_aud: r.get(3)?,
                oidc_issuer: r.get(4)?,
                oidc_client_id: r.get(5)?,
                oidc_secret: r.get(6)?,
                branding_title: r.get(7)?,
            })
        },
    )
    .optional()
}

pub fn audit(db: &Connection, account_id: Option<i64>, operation: &str, outcome: &str) {
    let _ = db.execute(
        "INSERT INTO FW_AuthAudit(account_id, operation, outcome) VALUES(?,?,?)",
        params![account_id, operation, outcome],
    );
}

pub fn pending_email(db: &Connection) -> rusqlite::Result<Option<String>> {
    db.query_row("SELECT email FROM FW_PendingClaim WHERE id=1", [], |r| {
        r.get(0)
    })
    .optional()
}

pub fn owner_account_id(db: &Connection) -> rusqlite::Result<Option<i64>> {
    db.query_row(
        "SELECT account_id FROM FW_InstanceOwner WHERE id=1",
        [],
        |r| r.get(0),
    )
    .optional()
}

pub fn account_by_id(db: &Connection, id: i64) -> rusqlite::Result<Option<Account>> {
    db.query_row(
        "SELECT id, email, display_name, locale, enabled FROM FW_Account WHERE id=?",
        [id],
        |r| {
            Ok(Account {
                id: r.get(0)?,
                email: r.get(1)?,
                display_name: r.get(2)?,
                locale: r.get(3)?,
                enabled: r.get::<_, i64>(4)? == 1,
            })
        },
    )
    .optional()
}

pub fn account_by_email(db: &Connection, email: &str) -> rusqlite::Result<Option<Account>> {
    db.query_row(
        "SELECT id, email, display_name, locale, enabled FROM FW_Account WHERE email=?",
        [email],
        |r| {
            Ok(Account {
                id: r.get(0)?,
                email: r.get(1)?,
                display_name: r.get(2)?,
                locale: r.get(3)?,
                enabled: r.get::<_, i64>(4)? == 1,
            })
        },
    )
    .optional()
}

pub fn identity_account(
    db: &Connection,
    issuer: &str,
    subject: &str,
) -> rusqlite::Result<Option<i64>> {
    db.query_row(
        "SELECT account_id FROM FW_Identity WHERE issuer=? AND subject=?",
        params![issuer, subject],
        |r| r.get(0),
    )
    .optional()
}

pub fn is_owner(db: &Connection, account_id: i64) -> rusqlite::Result<bool> {
    Ok(owner_account_id(db)? == Some(account_id))
}

pub fn insert_account(
    tx: &Transaction<'_>,
    email: &str,
    display_name: &str,
) -> rusqlite::Result<i64> {
    tx.execute(
        "INSERT INTO FW_Account(email, display_name) VALUES(?,?)",
        params![email, display_name],
    )?;
    Ok(tx.last_insert_rowid())
}

pub fn bind_identity(
    tx: &Transaction<'_>,
    account_id: i64,
    issuer: &str,
    subject: &str,
    email: &str,
) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT INTO FW_Identity(account_id, issuer, subject, email) VALUES(?,?,?,?)",
        params![account_id, issuer, subject, email],
    )?;
    Ok(())
}

/// Claim ownership in the current transaction. Returns the owner account id.
pub fn claim_owner(
    tx: &Transaction<'_>,
    email: &str,
    issuer: Option<(&str, &str)>,
) -> Result<i64, ClaimError> {
    if owner_account_id(tx)
        .map_err(|_| ClaimError::Storage)?
        .is_some()
    {
        return Err(ClaimError::Closed);
    }
    let pending = pending_email(tx).map_err(|_| ClaimError::Storage)?;
    let Some(pending) = pending else {
        return Err(ClaimError::Closed);
    };
    if pending != email {
        return Err(ClaimError::WrongEmail);
    }
    let display = email.split('@').next().unwrap_or(email);
    let account_id =
        if let Some(existing) = account_by_email(tx, email).map_err(|_| ClaimError::Storage)? {
            existing.id
        } else {
            insert_account(tx, email, display).map_err(|_| ClaimError::Storage)?
        };
    if let Some((issuer, subject)) = issuer {
        if identity_account(tx, issuer, subject)
            .map_err(|_| ClaimError::Storage)?
            .is_some()
        {
            return Err(ClaimError::Closed);
        }
        bind_identity(tx, account_id, issuer, subject, email).map_err(|_| ClaimError::Storage)?;
    }
    tx.execute(
        "INSERT INTO FW_InstanceOwner(id, account_id) VALUES(1,?)",
        [account_id],
    )
    .map_err(|_| ClaimError::Closed)?;
    tx.execute("DELETE FROM FW_PendingClaim WHERE id=1", [])
        .map_err(|_| ClaimError::Storage)?;
    audit(tx, Some(account_id), "owner.claim", "success");
    Ok(account_id)
}

#[derive(Debug)]
pub enum ClaimError {
    Closed,
    WrongEmail,
    Storage,
}

pub fn create_session(
    db: &Connection,
    account_id: i64,
    issuer: Option<&str>,
    subject: Option<&str>,
) -> ApiResult<String> {
    let token = crypto::random_token().map_err(|_| ApiError::internal())?;
    let now = now();
    db.execute(
        "INSERT INTO FW_Session(token_hash, account_id, signed_in_at, expires_at, identity_issuer, identity_subject) VALUES(?,?,?,?,?,?)",
        params![
            digest_token(&token),
            account_id,
            now,
            now + crypto::SESSION_TTL_SECS,
            issuer,
            subject
        ],
    )?;
    audit(db, Some(account_id), "session.create", "success");
    Ok(token)
}

pub struct SessionRow {
    pub account: Account,
    pub signed_in_at: i64,
    pub issuer: Option<String>,
    pub subject: Option<String>,
}

pub fn lookup_session(db: &Connection, token: &str) -> rusqlite::Result<Option<SessionRow>> {
    let now = now();
    let row = db
        .query_row(
            "SELECT account_id, signed_in_at, identity_issuer, identity_subject, expires_at FROM FW_Session WHERE token_hash=?",
            [digest_token(token)],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            },
        )
        .optional()?;
    let Some((account_id, signed_in_at, issuer, subject, expires)) = row else {
        return Ok(None);
    };
    if expires <= now {
        db.execute(
            "DELETE FROM FW_Session WHERE token_hash=?",
            [digest_token(token)],
        )?;
        return Ok(None);
    }
    let Some(account) = account_by_id(db, account_id)? else {
        return Ok(None);
    };
    if !account.enabled {
        return Ok(None);
    }
    Ok(Some(SessionRow {
        account,
        signed_in_at,
        issuer,
        subject,
    }))
}

pub fn delete_session(db: &Connection, token: &str) -> rusqlite::Result<()> {
    db.execute(
        "DELETE FROM FW_Session WHERE token_hash=?",
        [digest_token(token)],
    )?;
    Ok(())
}

pub fn delete_account_sessions(db: &Connection, account_id: i64) -> rusqlite::Result<()> {
    db.execute("DELETE FROM FW_Session WHERE account_id=?", [account_id])?;
    Ok(())
}

pub fn login_locked(db: &Connection, email: &str) -> rusqlite::Result<bool> {
    let now = now();
    let until: Option<i64> = db
        .query_row(
            "SELECT locked_until FROM FW_LoginLock WHERE email=?",
            [email],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    Ok(until.is_some_and(|t| t > now))
}

pub fn record_login_failure(db: &Connection, email: &str) -> rusqlite::Result<()> {
    let now = now();
    let row: Option<(i64, i64)> = db
        .query_row(
            "SELECT failures, last_failure_at FROM FW_LoginLock WHERE email=?",
            [email],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let failures = match row {
        Some((failures, last)) if now - last <= crypto::LOGIN_LOCK_SECS => failures + 1,
        _ => 1,
    };
    let locked_until =
        (failures >= crypto::LOGIN_MAX_FAILURES).then_some(now + crypto::LOGIN_LOCK_SECS);
    db.execute(
        "INSERT INTO FW_LoginLock(email, failures, last_failure_at, locked_until) VALUES(?,?,?,?)
         ON CONFLICT(email) DO UPDATE SET failures=excluded.failures, last_failure_at=excluded.last_failure_at, locked_until=excluded.locked_until",
        params![email, failures, now, locked_until],
    )?;
    Ok(())
}

pub fn clear_login_failures(db: &Connection, email: &str) -> rusqlite::Result<()> {
    db.execute("DELETE FROM FW_LoginLock WHERE email=?", [email])?;
    Ok(())
}

pub fn credential_hash(db: &Connection, account_id: i64) -> rusqlite::Result<Option<String>> {
    db.query_row(
        "SELECT password_hash FROM FW_Credential WHERE account_id=?",
        [account_id],
        |r| r.get(0),
    )
    .optional()
}

pub struct PendingSetup {
    pub email: String,
    pub setup_hash: Option<Vec<u8>>,
    pub expires_at: Option<i64>,
    pub failures: i64,
}

pub fn pending_setup(db: &Connection) -> rusqlite::Result<Option<PendingSetup>> {
    db.query_row(
        "SELECT email, setup_hash, setup_expires_at, setup_failures FROM FW_PendingClaim WHERE id=1",
        [],
        |r| {
            Ok(PendingSetup {
                email: r.get(0)?,
                setup_hash: r.get(1)?,
                expires_at: r.get(2)?,
                failures: r.get(3)?,
            })
        },
    )
    .optional()
}

pub fn bump_setup_failure(db: &Connection) -> rusqlite::Result<()> {
    db.execute(
        "UPDATE FW_PendingClaim SET setup_failures=setup_failures+1 WHERE id=1",
        [],
    )?;
    Ok(())
}

pub fn invite_valid(db: &Connection, email: &str) -> rusqlite::Result<bool> {
    let now = now();
    let found: Option<i64> = db
        .query_row(
            "SELECT id FROM FW_Invite WHERE email=? AND accepted_at IS NULL AND expires_at>?",
            params![email, now],
            |r| r.get(0),
        )
        .optional()?;
    Ok(found.is_some())
}

pub fn mark_invite_accepted(db: &Connection, email: &str, account_id: i64) -> rusqlite::Result<()> {
    db.execute(
        "UPDATE FW_Invite SET accepted_at=?, accepted_account_id=? WHERE email=? AND accepted_at IS NULL",
        params![now(), account_id, email],
    )?;
    Ok(())
}
