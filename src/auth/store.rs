//! Database operations for identity. Callers never put secrets in errors.
use super::crypto::{self, digest_token, now};
use crate::http::error::{ApiError, ApiResult};
use rusqlite::{Connection, OptionalExtension, Transaction, params};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionVia {
    Password,
    Access,
    Oidc,
}

impl SessionVia {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "password" => Some(Self::Password),
            "access" => Some(Self::Access),
            "oidc" => Some(Self::Oidc),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Password => "password",
            Self::Access => "access",
            Self::Oidc => "oidc",
        }
    }
    pub fn is_sso(self) -> bool {
        !matches!(self, Self::Password)
    }
}

#[derive(Debug, Clone)]
pub struct AuthConfig {
    pub owner_email: String,
    pub branding_title: String,
    pub access_enabled: bool,
    pub oidc_enabled: bool,
    pub access_issuer: Option<String>,
    pub access_aud: Option<String>,
    pub oidc_issuer: Option<String>,
    pub oidc_client_id: Option<String>,
    pub access_tested_at: Option<i64>,
    pub oidc_tested_at: Option<i64>,
    /// Never leaves the server.
    pub oidc_secret_digest: Option<Vec<u8>>,
}

#[derive(Debug, Clone)]
pub struct Account {
    pub id: i64,
    pub email: String,
    pub display_name: String,
    pub locale: String,
    pub enabled: bool,
}

#[derive(Debug, Clone)]
pub struct IdentityRow {
    pub id: i64,
    pub account_id: i64,
    pub issuer: String,
    pub subject: String,
    pub email: String,
    pub provider: String,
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
        "SELECT owner_email, branding_title, access_enabled, oidc_enabled, access_issuer, access_aud, oidc_issuer, oidc_client_id, access_tested_at, oidc_tested_at, oidc_secret_digest FROM FW_AuthConfig WHERE id=1",
        [],
        |r| {
            Ok(AuthConfig {
                owner_email: r.get(0)?,
                branding_title: r.get(1)?,
                access_enabled: r.get::<_, i64>(2)? == 1,
                oidc_enabled: r.get::<_, i64>(3)? == 1,
                access_issuer: r.get(4)?,
                access_aud: r.get(5)?,
                oidc_issuer: r.get(6)?,
                oidc_client_id: r.get(7)?,
                access_tested_at: r.get(8)?,
                oidc_tested_at: r.get(9)?,
                oidc_secret_digest: r.get(10)?,
            })
        },
    )
    .optional()
}

/// Records one auth event. `source` is the client address key, or `None` when
/// no request is involved (the command line).
pub fn audit(
    db: &Connection,
    account_id: Option<i64>,
    operation: &str,
    outcome: &str,
    source: Option<&str>,
) {
    audit_via(db, account_id, None, operation, outcome, source);
}

pub fn audit_via(
    db: &Connection,
    account_id: Option<i64>,
    via: Option<&str>,
    operation: &str,
    outcome: &str,
    source: Option<&str>,
) {
    let _ = db.execute(
        "INSERT INTO FW_AuthAudit(account_id, via, operation, outcome, source) VALUES(?,?,?,?,?)",
        params![account_id, via, operation, outcome, source],
    );
}

pub fn pending_email(db: &Connection) -> rusqlite::Result<Option<String>> {
    db.query_row("SELECT email FROM FW_PendingSetup WHERE id=1", [], |r| {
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

pub fn identity_by_id(db: &Connection, id: i64) -> rusqlite::Result<Option<IdentityRow>> {
    db.query_row(
        "SELECT id, account_id, issuer, subject, email, provider FROM FW_Identity WHERE id=?",
        [id],
        |r| {
            Ok(IdentityRow {
                id: r.get(0)?,
                account_id: r.get(1)?,
                issuer: r.get(2)?,
                subject: r.get(3)?,
                email: r.get(4)?,
                provider: r.get(5)?,
            })
        },
    )
    .optional()
}

pub fn identities_for(db: &Connection, account_id: i64) -> rusqlite::Result<Vec<IdentityRow>> {
    let mut stmt = db.prepare(
        "SELECT id, account_id, issuer, subject, email, provider FROM FW_Identity WHERE account_id=? ORDER BY id",
    )?;
    let rows = stmt.query_map([account_id], |r| {
        Ok(IdentityRow {
            id: r.get(0)?,
            account_id: r.get(1)?,
            issuer: r.get(2)?,
            subject: r.get(3)?,
            email: r.get(4)?,
            provider: r.get(5)?,
        })
    })?;
    rows.collect()
}

/// The one account in `FW_InstanceOwner`. Only it adds and removes other Master Admins
/// and transfers ownership.
pub fn is_primary_owner(db: &Connection, account_id: i64) -> rusqlite::Result<bool> {
    Ok(owner_account_id(db)? == Some(account_id))
}

/// Whether the account is a Master Admin now: the primary owner, or an enabled account
/// the primary owner added.
pub fn is_owner(db: &Connection, account_id: i64) -> rusqlite::Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM FW_InstanceOwner WHERE id=1 AND account_id=?1)
             OR EXISTS(SELECT 1 FROM FW_InstanceAdmin g JOIN FW_Account a ON a.id=g.account_id
                       WHERE g.account_id=?1 AND a.enabled=1)",
        [account_id],
        |r| r.get(0),
    )
}

/// Whether the account holds the Master Admin right, also while it is disabled. This is
/// what protects the account from other people.
pub fn holds_owner_right(db: &Connection, account_id: i64) -> rusqlite::Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM FW_InstanceOwner WHERE id=1 AND account_id=?1)
             OR EXISTS(SELECT 1 FROM FW_InstanceAdmin WHERE account_id=?1)",
        [account_id],
        |r| r.get(0),
    )
}

/// A Master Admin's account is changed by that person or by the primary owner.
pub fn may_change_account(db: &Connection, actor: i64, target: i64) -> rusqlite::Result<bool> {
    Ok(actor == target || !holds_owner_right(db, target)? || is_primary_owner(db, actor)?)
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
    provider: &str,
) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT INTO FW_Identity(account_id, issuer, subject, email, provider) VALUES(?,?,?,?,?)",
        params![account_id, issuer, subject, email, provider],
    )?;
    Ok(())
}

pub fn create_session(
    db: &Connection,
    account_id: i64,
    via: SessionVia,
    issuer: Option<&str>,
    subject: Option<&str>,
    source: Option<&str>,
) -> ApiResult<String> {
    prune_expired(db)?;
    enforce_session_cap(db, account_id)?;
    let token = crypto::random_token().map_err(|_| ApiError::internal())?;
    let now = now();
    db.execute(
        "INSERT INTO FW_Session(token_hash, account_id, signed_in_at, expires_at, via, identity_issuer, identity_subject) VALUES(?,?,?,?,?,?,?)",
        params![
            digest_token(&token),
            account_id,
            now,
            now + crypto::SESSION_TTL_SECS,
            via.as_str(),
            issuer,
            subject
        ],
    )?;
    audit_via(
        db,
        Some(account_id),
        Some(via.as_str()),
        "session.create",
        "success",
        source,
    );
    Ok(token)
}

pub struct SessionRow {
    pub account: Account,
    pub signed_in_at: i64,
    pub via: SessionVia,
    pub issuer: Option<String>,
    pub subject: Option<String>,
}

pub fn lookup_session(db: &Connection, token: &str) -> rusqlite::Result<Option<SessionRow>> {
    let now = now();
    let row = db
        .query_row(
            "SELECT account_id, signed_in_at, via, identity_issuer, identity_subject, expires_at FROM FW_Session WHERE token_hash=?",
            [digest_token(token)],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, i64>(5)?,
                ))
            },
        )
        .optional()?;
    let Some((account_id, signed_in_at, via, issuer, subject, expires)) = row else {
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
        delete_session(db, token)?;
        return Ok(None);
    };
    if !account.enabled {
        delete_session(db, token)?;
        clear_pending_auth(db, account_id)?;
        return Ok(None);
    }
    let Some(via) = SessionVia::parse(&via) else {
        delete_session(db, token)?;
        return Ok(None);
    };
    Ok(Some(SessionRow {
        account,
        signed_in_at,
        via,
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

pub fn delete_sso_sessions(db: &Connection, via: SessionVia) -> rusqlite::Result<()> {
    let via = match via {
        SessionVia::Access => "access",
        SessionVia::Oidc => "oidc",
        SessionVia::Password => return Ok(()),
    };
    db.execute("DELETE FROM FW_Session WHERE via=?", [via])?;
    Ok(())
}

pub fn prune_expired(db: &Connection) -> rusqlite::Result<()> {
    let now = now();
    db.execute("DELETE FROM FW_Session WHERE expires_at<=?", [now])?;
    db.execute("DELETE FROM FW_OidcLogin WHERE expires_at<=?", [now])?;
    db.execute(
        "DELETE FROM FW_LoginLock WHERE last_failure_at<? AND (locked_until IS NULL OR locked_until<=?)",
        params![now - crypto::LOGIN_LOCK_SECS, now],
    )?;
    db.execute(
        "DELETE FROM FW_AccountBackoff WHERE last_failure_at<?",
        [now - crypto::LOGIN_LOCK_SECS],
    )?;
    db.execute(
        "DELETE FROM FW_SourceBackoff WHERE last_failure_at<? AND (locked_until IS NULL OR locked_until<=?)",
        params![now - crypto::LOGIN_LOCK_SECS, now],
    )?;
    db.execute(
        "DELETE FROM FW_ConfirmLock WHERE last_failure_at<? AND (locked_until IS NULL OR locked_until<=?)",
        params![now - crypto::LOGIN_LOCK_SECS, now],
    )?;
    db.execute(
        "DELETE FROM FW_SsoLinkAllow WHERE expires_at<=? OR used_at IS NOT NULL",
        [now],
    )?;
    db.execute("DELETE FROM FW_LinkIntent WHERE expires_at<=?", [now])?;
    Ok(())
}

fn enforce_session_cap(db: &Connection, account_id: i64) -> rusqlite::Result<()> {
    let count: i64 = db.query_row(
        "SELECT count(*) FROM FW_Session WHERE account_id=?",
        [account_id],
        |r| r.get(0),
    )?;
    if count >= crypto::SESSION_MAX_PER_ACCOUNT {
        db.execute(
            "DELETE FROM FW_Session WHERE id IN (SELECT id FROM FW_Session WHERE account_id=? ORDER BY signed_in_at ASC, id ASC LIMIT ?)",
            params![account_id, count - crypto::SESSION_MAX_PER_ACCOUNT + 1],
        )?;
    }
    Ok(())
}

pub fn login_locked(db: &Connection, email: &str, source: &str) -> rusqlite::Result<bool> {
    let now = now();
    let until: Option<i64> = db
        .query_row(
            "SELECT locked_until FROM FW_LoginLock WHERE email=? AND source=?",
            params![email, source],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    Ok(until.is_some_and(|t| t > now))
}

pub fn source_delay_secs(db: &Connection, source: &str) -> rusqlite::Result<i64> {
    let now = now();
    let until: Option<i64> = db
        .query_row(
            "SELECT locked_until FROM FW_SourceBackoff WHERE source=?",
            [source],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    Ok(until.filter(|t| *t > now).map(|t| t - now).unwrap_or(0))
}

pub fn account_slow(db: &Connection, email: &str) -> rusqlite::Result<bool> {
    let now = now();
    let row: Option<(i64, i64)> = db
        .query_row(
            "SELECT failures, last_failure_at FROM FW_AccountBackoff WHERE email=?",
            [email],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(matches!(
        row,
        Some((failures, last))
            if failures >= crypto::ACCOUNT_SLOW_AFTER && now - last <= crypto::LOGIN_LOCK_SECS
    ))
}

pub fn confirm_locked(
    db: &Connection,
    account_id: i64,
    session_key: &str,
) -> rusqlite::Result<bool> {
    let now = now();
    let until: Option<i64> = db
        .query_row(
            "SELECT locked_until FROM FW_ConfirmLock WHERE account_id=? AND session_key=?",
            params![account_id, session_key],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    Ok(until.is_some_and(|t| t > now))
}

pub fn record_login_failure(db: &Connection, email: &str, source: &str) -> rusqlite::Result<()> {
    bump_login_lock(db, email, source, crypto::LOGIN_MAX_FAILURES)?;
    record_account_failure(db, email)?;
    record_source_failure(db, source)?;
    Ok(())
}

/// Counts one failure for the pair and locks it at `max`.
fn bump_login_lock(db: &Connection, email: &str, source: &str, max: i64) -> rusqlite::Result<()> {
    let now = now();
    let row: Option<(i64, i64)> = db
        .query_row(
            "SELECT failures, last_failure_at FROM FW_LoginLock WHERE email=? AND source=?",
            params![email, source],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let failures = match row {
        Some((failures, last)) if now - last <= crypto::LOGIN_LOCK_SECS => failures + 1,
        _ => 1,
    };
    let locked_until = (failures >= max).then_some(now + crypto::LOGIN_LOCK_SECS);
    db.execute(
        "INSERT INTO FW_LoginLock(email, source, failures, last_failure_at, locked_until) VALUES(?,?,?,?,?)
         ON CONFLICT(email, source) DO UPDATE SET failures=excluded.failures, last_failure_at=excluded.last_failure_at, locked_until=excluded.locked_until",
        params![email, source, failures, now, locked_until],
    )?;
    Ok(())
}

fn record_account_failure(db: &Connection, email: &str) -> rusqlite::Result<()> {
    let now = now();
    let row: Option<(i64, i64)> = db
        .query_row(
            "SELECT failures, last_failure_at FROM FW_AccountBackoff WHERE email=?",
            [email],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let failures = match row {
        Some((failures, last)) if now - last <= crypto::LOGIN_LOCK_SECS => failures + 1,
        _ => 1,
    };
    db.execute(
        "INSERT INTO FW_AccountBackoff(email, failures, last_failure_at) VALUES(?,?,?)
         ON CONFLICT(email) DO UPDATE SET failures=excluded.failures, last_failure_at=excluded.last_failure_at",
        params![email, failures, now],
    )?;
    Ok(())
}

pub fn record_source_failure(db: &Connection, source: &str) -> rusqlite::Result<()> {
    let now = now();
    let row: Option<(i64, i64)> = db
        .query_row(
            "SELECT failures, last_failure_at FROM FW_SourceBackoff WHERE source=?",
            [source],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let failures = match row {
        Some((failures, last)) if now - last <= crypto::LOGIN_LOCK_SECS => failures + 1,
        _ => 1,
    };
    let locked_until = if failures >= crypto::SOURCE_DELAY_AFTER {
        let shift = (failures - crypto::SOURCE_DELAY_AFTER).min(10) as u32;
        let delay = (1i64 << shift).min(crypto::LOGIN_LOCK_SECS);
        Some(now + delay)
    } else {
        None
    };
    db.execute(
        "INSERT INTO FW_SourceBackoff(source, failures, last_failure_at, locked_until) VALUES(?,?,?,?)
         ON CONFLICT(source) DO UPDATE SET failures=excluded.failures, last_failure_at=excluded.last_failure_at, locked_until=excluded.locked_until",
        params![source, failures, now, locked_until],
    )?;
    Ok(())
}

pub fn record_confirm_failure(
    db: &Connection,
    account_id: i64,
    session_key: &str,
) -> rusqlite::Result<()> {
    let now = now();
    let row: Option<(i64, i64)> = db
        .query_row(
            "SELECT failures, last_failure_at FROM FW_ConfirmLock WHERE account_id=? AND session_key=?",
            params![account_id, session_key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let failures = match row {
        Some((failures, last)) if now - last <= crypto::LOGIN_LOCK_SECS => failures + 1,
        _ => 1,
    };
    let locked_until =
        (failures >= crypto::CONFIRM_MAX_FAILURES).then_some(now + crypto::LOGIN_LOCK_SECS);
    db.execute(
        "INSERT INTO FW_ConfirmLock(account_id, session_key, failures, last_failure_at, locked_until) VALUES(?,?,?,?,?)
         ON CONFLICT(account_id, session_key) DO UPDATE SET failures=excluded.failures, last_failure_at=excluded.last_failure_at, locked_until=excluded.locked_until",
        params![account_id, session_key, failures, now, locked_until],
    )?;
    Ok(())
}

/// Administrator unlock: clears the account's lock from every address and its
/// account backoff. Source-wide backoff (FW_SourceBackoff) is never cleared here.
pub fn clear_account_login_failures(db: &Connection, email: &str) -> rusqlite::Result<()> {
    db.execute("DELETE FROM FW_LoginLock WHERE email=?", [email])?;
    db.execute("DELETE FROM FW_AccountBackoff WHERE email=?", [email])?;
    Ok(())
}

pub fn clear_login_failures(db: &Connection, email: &str, source: &str) -> rusqlite::Result<()> {
    db.execute(
        "DELETE FROM FW_LoginLock WHERE email=? AND source=?",
        params![email, source],
    )?;
    db.execute("DELETE FROM FW_AccountBackoff WHERE email=?", [email])?;
    Ok(())
}

pub fn clear_confirm_failures(
    db: &Connection,
    account_id: i64,
    session_key: &str,
) -> rusqlite::Result<()> {
    db.execute(
        "DELETE FROM FW_ConfirmLock WHERE account_id=? AND session_key=?",
        params![account_id, session_key],
    )?;
    Ok(())
}

pub fn clear_all_login_locks(db: &Connection) -> rusqlite::Result<()> {
    db.execute("DELETE FROM FW_LoginLock", [])?;
    db.execute("DELETE FROM FW_AccountBackoff", [])?;
    db.execute("DELETE FROM FW_SourceBackoff", [])?;
    db.execute("DELETE FROM FW_ConfirmLock", [])?;
    Ok(())
}

pub fn session_key(token: &str) -> String {
    crypto::hex(&crypto::digest_token(token))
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
}

pub fn pending_setup(db: &Connection) -> rusqlite::Result<Option<PendingSetup>> {
    db.query_row(
        "SELECT email, setup_hash, setup_expires_at FROM FW_PendingSetup WHERE id=1",
        [],
        |r| {
            Ok(PendingSetup {
                email: r.get(0)?,
                setup_hash: r.get(1)?,
                expires_at: r.get(2)?,
            })
        },
    )
    .optional()
}

/// Wrong setup codes are counted per client address in `FW_LoginLock` under
/// this value. It has no `@`, so it never equals an account email.
const SETUP_LOCK_KEY: &str = "setup-code";

pub fn setup_blocked(db: &Connection, source: &str) -> rusqlite::Result<bool> {
    login_locked(db, SETUP_LOCK_KEY, source)
}

/// `setup_failures` stays as a total; only the per-address count refuses.
pub fn record_setup_failure(db: &Connection, source: &str) -> rusqlite::Result<()> {
    bump_login_lock(db, SETUP_LOCK_KEY, source, crypto::SETUP_MAX_FAILURES)?;
    db.execute(
        "UPDATE FW_PendingSetup SET setup_failures=setup_failures+1 WHERE id=1",
        [],
    )?;
    Ok(())
}

/// For a new setup code and a finished setup.
pub fn clear_setup_failures(db: &Connection) -> rusqlite::Result<()> {
    db.execute("DELETE FROM FW_LoginLock WHERE email=?", [SETUP_LOCK_KEY])?;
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

pub fn link_allow(db: &Connection, account_id: i64) -> rusqlite::Result<Option<(String, i64)>> {
    let now = now();
    db.query_row(
        "SELECT expected_email, expires_at FROM FW_SsoLinkAllow WHERE account_id=? AND used_at IS NULL AND expires_at>?",
        params![account_id, now],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
}

pub fn link_allow_by_email(db: &Connection, email: &str) -> rusqlite::Result<Option<i64>> {
    let now = now();
    db.query_row(
        "SELECT a.account_id FROM FW_SsoLinkAllow a
         JOIN FW_Account acc ON acc.id=a.account_id
         WHERE a.expected_email=? AND a.used_at IS NULL AND a.expires_at>? AND acc.enabled=1",
        params![email, now],
        |r| r.get(0),
    )
    .optional()
}

pub fn active_allow_email_taken(
    db: &Connection,
    email: &str,
    account_id: i64,
) -> rusqlite::Result<bool> {
    let now = now();
    let found: Option<i64> = db
        .query_row(
            "SELECT account_id FROM FW_SsoLinkAllow WHERE expected_email=? AND used_at IS NULL AND expires_at>? AND account_id!=?",
            params![email, now, account_id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(found.is_some())
}

pub fn clear_pending_auth(db: &Connection, account_id: i64) -> rusqlite::Result<()> {
    db.execute("DELETE FROM FW_LinkIntent WHERE account_id=?", [account_id])?;
    db.execute("DELETE FROM FW_OidcLogin WHERE account_id=?", [account_id])?;
    Ok(())
}

pub fn clear_all_pending_auth(db: &Connection) -> rusqlite::Result<()> {
    db.execute("DELETE FROM FW_LinkIntent", [])?;
    db.execute("DELETE FROM FW_OidcLogin", [])?;
    Ok(())
}

/// Ties the account's link intent to the session that confirmed it with the password.
pub fn bind_link_intent(db: &Connection, account_id: i64, session: &str) -> rusqlite::Result<()> {
    db.execute(
        "INSERT INTO FW_LinkBinding(account_id, session_digest) VALUES(?1, ?2)
         ON CONFLICT(account_id) DO UPDATE SET session_digest=excluded.session_digest",
        params![account_id, digest_token(session)],
    )?;
    Ok(())
}

/// Whether the session with this digest is the one that confirmed the account's link
/// intent, and is still signed in. An intent without a binding matches nothing.
pub fn link_intent_bound(
    db: &Connection,
    account_id: i64,
    session_digest: &[u8],
) -> rusqlite::Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM FW_LinkBinding b
                       JOIN FW_Session s ON s.token_hash=b.session_digest AND s.account_id=b.account_id
                       WHERE b.account_id=?1 AND b.session_digest=?2 AND s.expires_at>?3)",
        params![account_id, session_digest, now()],
        |r| r.get(0),
    )
}

pub fn link_intent(db: &Connection, account_id: i64) -> rusqlite::Result<Option<String>> {
    let now = now();
    db.query_row(
        "SELECT provider FROM FW_LinkIntent WHERE account_id=? AND expires_at>?",
        params![account_id, now],
        |r| r.get(0),
    )
    .optional()
}
