//! SQL for the chat tables. Callers pass their own transaction and check rights first.
use crate::{
    ai::data::store::Mode,
    auth::crypto::now,
    data::open_crypto,
    http::error::{ApiError, ApiResult},
};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde_json::Value;
use std::path::Path;

pub(crate) const DEFAULT_RETENTION_DAYS: i64 = 30;
pub(crate) const MAX_PERSONAL_CONNECTIONS: i64 = 5;
pub(crate) const DEFAULT_DAILY_TOKENS_PERSON: i64 = 500_000;
pub(crate) const DEFAULT_DAILY_TOKENS_TOTAL: i64 = 2_000_000;
pub(crate) const DEFAULT_DAILY_RUNS: i64 = 100;
/// Usage-per-day rows older than this are deleted.
const USAGE_KEEP_DAYS: i64 = 400;

pub(crate) fn day(at: i64) -> String {
    chrono::DateTime::from_timestamp(at, 0)
        .unwrap_or_default()
        .format("%Y-%m-%d")
        .to_string()
}

pub(crate) fn retention_days(db: &Connection) -> ApiResult<i64> {
    let days = db
        .query_row(
            "SELECT retention_days FROM FW_AiChatSettings WHERE id=1",
            [],
            |row| row.get(0),
        )
        .optional()?;
    Ok(days.unwrap_or(DEFAULT_RETENTION_DAYS))
}

pub(crate) fn set_retention_days(db: &Connection, days: i64) -> ApiResult<()> {
    db.execute(
        "INSERT INTO FW_AiChatSettings(id, retention_days) VALUES(1, ?1)
         ON CONFLICT(id) DO UPDATE SET retention_days=excluded.retention_days",
        [days],
    )?;
    Ok(())
}

#[derive(Clone)]
pub(crate) struct ConnectionRow {
    pub id: i64,
    pub account_id: Option<i64>,
    pub provider: String,
    pub name: String,
    pub base_url: Option<String>,
    pub model: String,
    pub secret_enc: Option<String>,
    pub enabled: bool,
    pub warning_ack_by: Option<i64>,
    pub warning_ack_at: Option<i64>,
    pub daily_tokens_person: i64,
    pub daily_tokens_total: i64,
    pub daily_runs: i64,
    pub created_at: i64,
}

const CONNECTION: &str = "SELECT id,account_id,provider,name,base_url,model,secret_enc,enabled,
    warning_ack_by,warning_ack_at,daily_tokens_person,daily_tokens_total,daily_runs,created_at
    FROM FW_AiConnection";

fn connection_from(row: &Row<'_>) -> rusqlite::Result<ConnectionRow> {
    Ok(ConnectionRow {
        id: row.get(0)?,
        account_id: row.get(1)?,
        provider: row.get(2)?,
        name: row.get(3)?,
        base_url: row.get(4)?,
        model: row.get(5)?,
        secret_enc: row.get(6)?,
        enabled: row.get(7)?,
        warning_ack_by: row.get(8)?,
        warning_ack_at: row.get(9)?,
        daily_tokens_person: row.get(10)?,
        daily_tokens_total: row.get(11)?,
        daily_runs: row.get(12)?,
        created_at: row.get(13)?,
    })
}

impl ConnectionRow {
    /// The provider and the address a connection sends its key to. The provider's own address
    /// is used when none is set.
    pub(crate) fn destination(&self) -> (String, String) {
        let address = self.base_url.clone().unwrap_or_else(|| {
            match self.provider.as_str() {
                "anthropic" => "https://api.anthropic.com",
                "openai" => "https://api.openai.com",
                _ => "",
            }
            .to_string()
        });
        (
            self.provider.clone(),
            address.trim_end_matches('/').to_string(),
        )
    }

    pub(crate) fn is_cli(&self) -> bool {
        matches!(self.provider.as_str(), "claude_cli" | "codex_cli")
    }

    pub(crate) fn is_organization(&self) -> bool {
        self.account_id.is_none()
    }
}

/// True when the account row still exists.
pub(crate) fn account_exists(db: &Connection, id: i64) -> ApiResult<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM FW_Account WHERE id=?1)",
        [id],
        |row| row.get(0),
    )?)
}

pub(crate) fn connection(db: &Connection, id: i64) -> ApiResult<Option<ConnectionRow>> {
    Ok(db
        .query_row(&format!("{CONNECTION} WHERE id=?"), [id], connection_from)
        .optional()?)
}

/// Organization connections, and the caller's own personal ones. Only the owner sees CLI ones.
pub(crate) fn connections_visible(
    db: &Connection,
    account: i64,
    owner: bool,
) -> ApiResult<Vec<ConnectionRow>> {
    // Other Master Admins see a command-line connection only while it is on, to
    // switch it off.
    let primary = owner && crate::auth::store::is_primary_owner(db, account)?;
    let mut stmt = db.prepare(&format!(
        "{CONNECTION} WHERE (account_id IS NULL AND (?2 OR enabled=1)
            AND (?3 OR (?2 AND enabled=1) OR provider NOT IN ('claude_cli','codex_cli')))
         OR account_id=?1 ORDER BY id"
    ))?;
    let rows = stmt
        .query_map(params![account, owner, primary], connection_from)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub(crate) fn personal_count(db: &Connection, account: i64) -> ApiResult<i64> {
    Ok(db.query_row(
        "SELECT count(*) FROM FW_AiConnection WHERE account_id=?",
        [account],
        |row| row.get(0),
    )?)
}

pub(crate) fn insert_connection(db: &Connection, row: &ConnectionRow) -> ApiResult<i64> {
    db.execute(
        "INSERT INTO FW_AiConnection(account_id,provider,name,base_url,model,secret_enc,enabled,
            warning_ack_by,warning_ack_at,daily_tokens_person,daily_tokens_total,daily_runs,created_at,updated_at)
         VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
        params![
            row.account_id, row.provider, row.name, row.base_url, row.model, row.secret_enc,
            row.enabled, row.warning_ack_by, row.warning_ack_at, row.daily_tokens_person,
            row.daily_tokens_total, row.daily_runs, row.created_at, now(),
        ],
    )?;
    Ok(db.last_insert_rowid())
}

pub(crate) fn save_connection(db: &Connection, row: &ConnectionRow) -> ApiResult<()> {
    db.execute(
        "UPDATE FW_AiConnection SET provider=?2,name=?3,base_url=?4,model=?5,secret_enc=?6,enabled=?7,
            warning_ack_by=?8,warning_ack_at=?9,daily_tokens_person=?10,daily_tokens_total=?11,
            daily_runs=?12,updated_at=?13
         WHERE id=?1",
        params![
            row.id, row.provider, row.name, row.base_url, row.model, row.secret_enc, row.enabled,
            row.warning_ack_by, row.warning_ack_at, row.daily_tokens_person, row.daily_tokens_total,
            row.daily_runs, now(),
        ],
    )?;
    Ok(())
}

pub(crate) fn delete_connection(db: &Connection, id: i64) -> ApiResult<()> {
    db.execute("DELETE FROM FW_AiConnection WHERE id=?", [id])?;
    Ok(())
}

/// Stores the secret encrypted. The plain value is never kept or logged.
pub(crate) fn encrypt_secret(db: &Connection, state_dir: &Path, secret: &str) -> ApiResult<String> {
    let key = open_crypto(state_dir, db).map_err(|_| ApiError::internal())?;
    db.execute(
        "INSERT OR IGNORE INTO FW_EncryptionKey(id, key_id) VALUES(1, ?1)",
        [key.key_id()],
    )?;
    key.encrypt(secret).map_err(|_| ApiError::internal())
}

pub(crate) fn decrypt_secret(
    db: &Connection,
    state_dir: &Path,
    encrypted: &str,
) -> ApiResult<String> {
    let key = open_crypto(state_dir, db).map_err(|_| ApiError::internal())?;
    key.decrypt(encrypted).map_err(|_| ApiError::internal())
}

/// Changes with every change of the connection's provider or address, also back to an old one.
pub(crate) fn destination_revision(db: &Connection, connection: i64) -> ApiResult<String> {
    Ok(db.query_row(
        "SELECT revision FROM FW_AiDestination WHERE connection_id=?",
        [connection],
        |row| row.get(0),
    )?)
}

pub(crate) fn consented(db: &Connection, account: i64, connection: i64) -> ApiResult<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM FW_AiConsent WHERE account_id=?1 AND connection_id=?2)",
        params![account, connection],
        |row| row.get(0),
    )?)
}

pub(crate) fn accept(db: &Connection, account: i64, connection: i64) -> ApiResult<()> {
    db.execute(
        "INSERT OR IGNORE INTO FW_AiConsent(account_id, connection_id, accepted_at) VALUES(?1,?2,?3)",
        params![account, connection, now()],
    )?;
    Ok(())
}

pub(crate) fn clear_consent(db: &Connection, connection: i64) -> ApiResult<()> {
    db.execute(
        "DELETE FROM FW_AiConsent WHERE connection_id=?",
        [connection],
    )?;
    Ok(())
}

pub(crate) struct ConversationRow {
    pub id: i64,
    pub account_id: i64,
    /// The plain app name; `mode` says which chat it is.
    pub app: String,
    pub mode: Mode,
    pub connection_id: Option<i64>,
    pub title: String,
    pub updated_at: i64,
}

/// Assistant conversations and runs have ids above this; Designer chat ones never reach it.
const ASSISTANT_IDS: i64 = 1 << 40;

/// SQL written for the Designer chat's tables, pointed at those of `mode`.
fn on(mode: Mode, sql: &str) -> String {
    match mode {
        Mode::Design => sql.to_string(),
        Mode::Assistant => sql
            .replace("FW_AiConversation", "FW_AiAssistantConversation")
            .replace("FW_AiRun", "FW_AiAssistantRun")
            .replace("FW_AiMessage", "FW_AiAssistantMessage"),
    }
}

/// The mode of a conversation or run id.
fn mode_of(id: i64) -> Mode {
    if id > ASSISTANT_IDS {
        Mode::Assistant
    } else {
        Mode::Design
    }
}

const CONVERSATION: &str =
    "SELECT id,account_id,app,connection_id,title,updated_at FROM FW_AiConversation";

fn conversation_from(row: &Row<'_>) -> rusqlite::Result<ConversationRow> {
    let id = row.get(0)?;
    Ok(ConversationRow {
        id,
        account_id: row.get(1)?,
        app: row.get(2)?,
        mode: mode_of(id),
        connection_id: row.get(3)?,
        title: row.get(4)?,
        updated_at: row.get(5)?,
    })
}

pub(crate) fn conversation(db: &Connection, id: i64) -> ApiResult<Option<ConversationRow>> {
    Ok(db
        .query_row(
            &on(mode_of(id), &format!("{CONVERSATION} WHERE id=?")),
            [id],
            conversation_from,
        )
        .optional()?)
}

pub(crate) fn conversations(
    db: &Connection,
    account: i64,
    app: &str,
    mode: Mode,
) -> ApiResult<Vec<ConversationRow>> {
    let mut stmt = db.prepare(&on(
        mode,
        &format!("{CONVERSATION} WHERE account_id=? AND app=? ORDER BY updated_at DESC, id DESC"),
    ))?;
    let rows = stmt
        .query_map(params![account, app], conversation_from)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub(crate) fn insert_conversation(
    db: &Connection,
    account: i64,
    app: &str,
    mode: Mode,
    connection: i64,
) -> ApiResult<i64> {
    let at = now();
    db.execute(
        &on(
            mode,
            "INSERT INTO FW_AiConversation(account_id,app,connection_id,title,created_at,updated_at)
             VALUES(?1,?2,?3,'',?4,?4)",
        ),
        params![account, app, connection, at],
    )?;
    Ok(db.last_insert_rowid())
}

pub(crate) fn delete_conversation(db: &Connection, id: i64) -> ApiResult<()> {
    db.execute(
        &on(mode_of(id), "DELETE FROM FW_AiConversation WHERE id=?"),
        [id],
    )?;
    Ok(())
}

/// Sets the title from the first message and marks the conversation active.
pub(crate) fn touch_conversation(db: &Connection, id: i64, title: Option<&str>) -> ApiResult<()> {
    db.execute(
        &on(
            mode_of(id),
            "UPDATE FW_AiConversation SET title=CASE WHEN ?2 IS NOT NULL AND title='' THEN ?2 ELSE title END,
                updated_at=?3 WHERE id=?1",
        ),
        params![id, title, now()],
    )?;
    Ok(())
}

pub(crate) struct MessageRow {
    pub id: i64,
    pub role: String,
    pub run_id: Option<i64>,
    pub content: Value,
    pub created_at: i64,
}

fn message_from(row: &Row<'_>) -> rusqlite::Result<MessageRow> {
    let raw: String = row.get(3)?;
    Ok(MessageRow {
        id: row.get(0)?,
        role: row.get(1)?,
        run_id: row.get(2)?,
        content: serde_json::from_str(&raw).unwrap_or(Value::Null),
        created_at: row.get(4)?,
    })
}

/// The newest `limit` messages, oldest first. The flag says whether older ones exist.
pub(crate) fn recent_messages(
    db: &Connection,
    conversation: i64,
    limit: usize,
) -> ApiResult<(Vec<MessageRow>, bool)> {
    let mut stmt = db.prepare(&on(
        mode_of(conversation),
        "SELECT id,role,run_id,content_json,created_at FROM FW_AiMessage
         WHERE conversation_id=? ORDER BY id DESC LIMIT ?",
    ))?;
    let mut rows = stmt
        .query_map(params![conversation, limit as i64 + 1], message_from)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let truncated = rows.len() > limit;
    rows.truncate(limit);
    rows.reverse();
    Ok((rows, truncated))
}

pub(crate) fn add_message(
    db: &Connection,
    conversation: i64,
    run: Option<i64>,
    role: &str,
    content: &Value,
) -> ApiResult<()> {
    db.execute(
        &on(
            mode_of(conversation),
            "INSERT INTO FW_AiMessage(conversation_id,run_id,role,content_json,created_at)
             VALUES(?,?,?,?,?)",
        ),
        params![conversation, run, role, content.to_string(), now()],
    )?;
    Ok(())
}

pub(crate) fn set_run_view(db: &Connection, run: i64, view: &str) -> ApiResult<()> {
    db.execute(
        "INSERT INTO FW_AiAssistantRunView(run_id, fingerprint) VALUES(?1, ?2)",
        params![run, view],
    )?;
    Ok(())
}

/// The runs of a conversation that were made under this view.
pub(crate) fn runs_under(db: &Connection, conversation: i64, view: &str) -> ApiResult<Vec<i64>> {
    let mut stmt = db.prepare(
        "SELECT v.run_id FROM FW_AiAssistantRunView v
         JOIN FW_AiAssistantRun r ON r.id=v.run_id
         WHERE r.conversation_id=?1 AND v.fingerprint=?2",
    )?;
    let runs = stmt
        .query_map(params![conversation, view], |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(runs)
}

pub(crate) struct RunRow {
    pub id: i64,
    pub conversation_id: i64,
    pub account_id: i64,
    pub status: String,
    pub reason: Option<String>,
    pub input_tokens: i64,
    pub output_tokens: i64,
}

pub(crate) fn insert_run(
    db: &Connection,
    conversation: i64,
    account: i64,
    connection: i64,
) -> ApiResult<i64> {
    db.execute(
        &on(
            mode_of(conversation),
            "INSERT INTO FW_AiRun(conversation_id,account_id,connection_id,status,started_at)
             VALUES(?,?,?,'running',?)",
        ),
        params![conversation, account, connection, now()],
    )?;
    Ok(db.last_insert_rowid())
}

pub(crate) fn run_row(db: &Connection, id: i64) -> ApiResult<Option<RunRow>> {
    Ok(db
        .query_row(
            &on(
                mode_of(id),
                "SELECT id,conversation_id,account_id,status,reason,input_tokens,output_tokens
                 FROM FW_AiRun WHERE id=?",
            ),
            [id],
            |row| {
                Ok(RunRow {
                    id: row.get(0)?,
                    conversation_id: row.get(1)?,
                    account_id: row.get(2)?,
                    status: row.get(3)?,
                    reason: row.get(4)?,
                    input_tokens: row.get(5)?,
                    output_tokens: row.get(6)?,
                })
            },
        )
        .optional()?)
}

/// Ends a run that is still `running`. Returns false when it had already ended.
pub(crate) fn end_run(
    db: &Connection,
    id: i64,
    (status, reason): (&str, &str),
    (input, output): (i64, i64),
    at: i64,
) -> ApiResult<bool> {
    let changed = db.execute(
        &on(
            mode_of(id),
            "UPDATE FW_AiRun SET status=?2,reason=?3,input_tokens=?4,output_tokens=?5,ended_at=?6
             WHERE id=?1 AND status='running'",
        ),
        params![id, status, reason, input, output, at],
    )?;
    Ok(changed == 1)
}

/// At server start, runs left `running` by a stopped server end here.
pub(crate) fn recover_runs(db: &Connection) -> ApiResult<()> {
    for mode in [Mode::Design, Mode::Assistant] {
        db.execute(
            &on(
                mode,
                "UPDATE FW_AiRun SET status='stopped', reason='server_restart', ended_at=?1
                 WHERE status='running'",
            ),
            [now()],
        )?;
    }
    Ok(())
}

pub(crate) fn add_usage(
    db: &Connection,
    day: &str,
    account: i64,
    connection: i64,
    runs: i64,
    tokens: (i64, i64),
    seconds: i64,
) -> ApiResult<()> {
    db.execute(
        "INSERT INTO FW_AiUsageDay(day,account_id,connection_id,runs,input_tokens,output_tokens,seconds)
         VALUES(?1,?2,?3,?4,?5,?6,?7)
         ON CONFLICT(day,account_id,connection_id) DO UPDATE SET
            runs=runs+excluded.runs, input_tokens=input_tokens+excluded.input_tokens,
            output_tokens=output_tokens+excluded.output_tokens, seconds=seconds+excluded.seconds",
        params![day, account, connection, runs, tokens.0, tokens.1, seconds],
    )?;
    Ok(())
}

/// Runs, input and output tokens used today: by this person on this connection.
pub(crate) fn usage_person(
    db: &Connection,
    day: &str,
    account: i64,
    connection: i64,
) -> ApiResult<(i64, i64, i64)> {
    Ok(db.query_row(
        "SELECT coalesce(sum(runs),0), coalesce(sum(input_tokens),0), coalesce(sum(output_tokens),0)
         FROM FW_AiUsageDay WHERE day=?1 AND account_id=?2 AND connection_id=?3",
        params![day, account, connection],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?)
}

/// Tokens used today by everyone on this connection.
pub(crate) fn usage_total(db: &Connection, day: &str, connection: i64) -> ApiResult<i64> {
    Ok(db.query_row(
        "SELECT coalesce(sum(input_tokens+output_tokens),0) FROM FW_AiUsageDay
         WHERE day=?1 AND connection_id=?2",
        params![day, connection],
        |row| row.get(0),
    )?)
}

/// Deletes conversations past the retention period that have no active run, and old usage rows.
pub(crate) fn purge(db: &Connection, at: i64) -> ApiResult<()> {
    let days = retention_days(db)?;
    for mode in [Mode::Design, Mode::Assistant] {
        db.execute(
            &on(
                mode,
                "DELETE FROM FW_AiConversation WHERE updated_at < ?1
                 AND NOT EXISTS (SELECT 1 FROM FW_AiRun r
                     WHERE r.conversation_id=FW_AiConversation.id AND r.status='running')",
            ),
            [at - days * 86_400],
        )?;
    }
    db.execute(
        "DELETE FROM FW_AiUsageDay WHERE day < ?1",
        [day(at - USAGE_KEEP_DAYS * 86_400)],
    )?;
    Ok(())
}
