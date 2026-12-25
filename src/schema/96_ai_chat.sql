CREATE TABLE IF NOT EXISTS FW_AiChatSettings (
    id INTEGER PRIMARY KEY CHECK(id = 1),
    retention_days INTEGER NOT NULL DEFAULT 30 CHECK(retention_days BETWEEN 1 AND 3650)
) STRICT;

CREATE TABLE IF NOT EXISTS FW_AiConnection (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    -- NULL is the organization's connection; otherwise it belongs to one person.
    account_id INTEGER REFERENCES FW_Account(id) ON DELETE CASCADE,
    provider TEXT NOT NULL CHECK(provider IN ('anthropic', 'openai', 'openai_compatible', 'claude_cli', 'codex_cli')),
    name TEXT NOT NULL,
    base_url TEXT,
    model TEXT NOT NULL,
    -- Encrypted with the instance key (data/crypto). Never returned.
    secret_enc TEXT,
    enabled INTEGER NOT NULL DEFAULT 0 CHECK(enabled IN (0, 1)),
    warning_ack_by INTEGER REFERENCES FW_Account(id) ON DELETE SET NULL,
    warning_ack_at INTEGER,
    daily_tokens_person INTEGER NOT NULL DEFAULT 500000,
    daily_tokens_total INTEGER NOT NULL DEFAULT 2000000,
    daily_runs INTEGER NOT NULL DEFAULT 100,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS FW_AiConsent (
    account_id INTEGER NOT NULL REFERENCES FW_Account(id) ON DELETE CASCADE,
    connection_id INTEGER NOT NULL REFERENCES FW_AiConnection(id) ON DELETE CASCADE,
    accepted_at INTEGER NOT NULL,
    PRIMARY KEY (account_id, connection_id)
) STRICT;

-- One opaque value per provider and address a connection has had, so a data notice is accepted
-- only for the destination it showed. The triggers also see writes by an older server.
CREATE TABLE IF NOT EXISTS FW_AiDestination (
    connection_id INTEGER PRIMARY KEY REFERENCES FW_AiConnection(id) ON DELETE CASCADE,
    revision TEXT NOT NULL
) STRICT;

CREATE TRIGGER IF NOT EXISTS FW_AiDestination_new
AFTER INSERT ON FW_AiConnection
BEGIN
    INSERT OR REPLACE INTO FW_AiDestination VALUES(NEW.id, lower(hex(randomblob(16))));
END;

CREATE TRIGGER IF NOT EXISTS FW_AiDestination_moved
AFTER UPDATE OF provider, base_url ON FW_AiConnection
WHEN OLD.provider IS NOT NEW.provider OR OLD.base_url IS NOT NEW.base_url
BEGIN
    INSERT OR REPLACE INTO FW_AiDestination VALUES(NEW.id, lower(hex(randomblob(16))));
END;

INSERT OR IGNORE INTO FW_AiDestination
SELECT id, lower(hex(randomblob(16))) FROM FW_AiConnection;

CREATE TABLE IF NOT EXISTS FW_AiConversation (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    account_id INTEGER NOT NULL REFERENCES FW_Account(id) ON DELETE CASCADE,
    app TEXT NOT NULL,
    connection_id INTEGER REFERENCES FW_AiConnection(id) ON DELETE SET NULL,
    title TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
) STRICT;

CREATE INDEX IF NOT EXISTS FW_AiConversation_owner_app ON FW_AiConversation(account_id, app);

CREATE TABLE IF NOT EXISTS FW_AiRun (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    conversation_id INTEGER NOT NULL REFERENCES FW_AiConversation(id) ON DELETE CASCADE,
    account_id INTEGER NOT NULL REFERENCES FW_Account(id) ON DELETE CASCADE,
    connection_id INTEGER REFERENCES FW_AiConnection(id) ON DELETE SET NULL,
    status TEXT NOT NULL CHECK(status IN ('running', 'done', 'failed', 'stopped')),
    reason TEXT,
    input_tokens INTEGER NOT NULL DEFAULT 0,
    output_tokens INTEGER NOT NULL DEFAULT 0,
    started_at INTEGER NOT NULL,
    ended_at INTEGER
) STRICT;

CREATE INDEX IF NOT EXISTS FW_AiRun_status ON FW_AiRun(status);

CREATE TABLE IF NOT EXISTS FW_AiMessage (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    conversation_id INTEGER NOT NULL REFERENCES FW_AiConversation(id) ON DELETE CASCADE,
    run_id INTEGER REFERENCES FW_AiRun(id) ON DELETE SET NULL,
    role TEXT NOT NULL CHECK(role IN ('user', 'assistant', 'tool')),
    content_json TEXT NOT NULL,
    created_at INTEGER NOT NULL
) STRICT;

CREATE INDEX IF NOT EXISTS FW_AiMessage_conversation ON FW_AiMessage(conversation_id, id);

CREATE TABLE IF NOT EXISTS FW_AiProposalChat (
    proposal_id INTEGER PRIMARY KEY REFERENCES FW_AiProposal(id) ON DELETE CASCADE,
    conversation_id INTEGER REFERENCES FW_AiConversation(id) ON DELETE SET NULL
) STRICT;

CREATE TABLE IF NOT EXISTS FW_AiUsageDay (
    day TEXT NOT NULL,
    account_id INTEGER NOT NULL REFERENCES FW_Account(id) ON DELETE CASCADE,
    connection_id INTEGER NOT NULL REFERENCES FW_AiConnection(id) ON DELETE CASCADE,
    runs INTEGER NOT NULL DEFAULT 0,
    input_tokens INTEGER NOT NULL DEFAULT 0,
    output_tokens INTEGER NOT NULL DEFAULT 0,
    seconds INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (day, account_id, connection_id)
) STRICT;
