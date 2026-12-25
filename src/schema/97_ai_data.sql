-- What the Master Admin opened to the AI assistant, and the record changes it proposed.
CREATE TABLE IF NOT EXISTS FW_AiDataApp (
    app TEXT PRIMARY KEY,
    enabled INTEGER NOT NULL DEFAULT 0 CHECK(enabled IN (0, 1)),
    updated_by INTEGER REFERENCES FW_Account(id) ON DELETE SET NULL,
    updated_at INTEGER NOT NULL,
    -- The metadata revision this policy was checked against. Software that changes metadata
    -- without moving it leaves the app closed until the policy is saved again.
    revision INTEGER NOT NULL DEFAULT -1
) STRICT;

-- Advances with every metadata change, and when a policy that had fallen behind is saved. It is
-- part of each view, so what a model was told before is not sent to it again. Never reused.
CREATE TABLE IF NOT EXISTS FW_AiViewGeneration (
    id INTEGER PRIMARY KEY CHECK(id = 1),
    generation INTEGER NOT NULL
) STRICT;
INSERT OR IGNORE INTO FW_AiViewGeneration(id, generation) VALUES(1, 0);

CREATE TABLE IF NOT EXISTS FW_AiDataTable (
    app TEXT NOT NULL,
    table_name TEXT NOT NULL,
    can_read INTEGER NOT NULL DEFAULT 0 CHECK(can_read IN (0, 1)),
    can_create INTEGER NOT NULL DEFAULT 0 CHECK(can_create IN (0, 1)),
    can_edit INTEGER NOT NULL DEFAULT 0 CHECK(can_edit IN (0, 1)),
    PRIMARY KEY (app, table_name),
    CHECK(can_read = 1 OR (can_create = 0 AND can_edit = 0))
) STRICT;

-- A row means the field is open. No row means closed.
CREATE TABLE IF NOT EXISTS FW_AiDataField (
    app TEXT NOT NULL,
    table_name TEXT NOT NULL,
    field TEXT NOT NULL,
    PRIMARY KEY (app, table_name, field)
) STRICT;

CREATE TABLE IF NOT EXISTS FW_AiDataConsent (
    account_id INTEGER NOT NULL REFERENCES FW_Account(id) ON DELETE CASCADE,
    connection_id INTEGER NOT NULL REFERENCES FW_AiConnection(id) ON DELETE CASCADE,
    accepted_at INTEGER NOT NULL,
    PRIMARY KEY (account_id, connection_id)
) STRICT;

-- Assistant history has tables of its own: an older server's history queries cannot select it
-- after a rollback. Ids start above the Designer chat's, so one id names one row.
CREATE TABLE IF NOT EXISTS FW_AiAssistantConversation (
    id INTEGER PRIMARY KEY AUTOINCREMENT CHECK(id > 1099511627776),
    account_id INTEGER NOT NULL REFERENCES FW_Account(id) ON DELETE CASCADE,
    app TEXT NOT NULL,
    connection_id INTEGER REFERENCES FW_AiConnection(id) ON DELETE SET NULL,
    title TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
) STRICT;

CREATE INDEX IF NOT EXISTS FW_AiAssistantConversation_owner_app
ON FW_AiAssistantConversation(account_id, app);

CREATE TABLE IF NOT EXISTS FW_AiAssistantRun (
    id INTEGER PRIMARY KEY AUTOINCREMENT CHECK(id > 1099511627776),
    conversation_id INTEGER NOT NULL REFERENCES FW_AiAssistantConversation(id) ON DELETE CASCADE,
    account_id INTEGER NOT NULL REFERENCES FW_Account(id) ON DELETE CASCADE,
    connection_id INTEGER REFERENCES FW_AiConnection(id) ON DELETE SET NULL,
    status TEXT NOT NULL CHECK(status IN ('running', 'done', 'failed', 'stopped')),
    reason TEXT,
    input_tokens INTEGER NOT NULL DEFAULT 0,
    output_tokens INTEGER NOT NULL DEFAULT 0,
    started_at INTEGER NOT NULL,
    ended_at INTEGER
) STRICT;

CREATE INDEX IF NOT EXISTS FW_AiAssistantRun_status ON FW_AiAssistantRun(status);

-- The view a run was made under: what of the app the person's assistant could use. Its turns
-- are replayed to a model only under the same view.
CREATE TABLE IF NOT EXISTS FW_AiAssistantRunView (
    run_id INTEGER PRIMARY KEY REFERENCES FW_AiAssistantRun(id) ON DELETE CASCADE,
    fingerprint TEXT NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS FW_AiAssistantMessage (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    conversation_id INTEGER NOT NULL REFERENCES FW_AiAssistantConversation(id) ON DELETE CASCADE,
    run_id INTEGER REFERENCES FW_AiAssistantRun(id) ON DELETE SET NULL,
    role TEXT NOT NULL CHECK(role IN ('user', 'assistant', 'tool')),
    content_json TEXT NOT NULL,
    created_at INTEGER NOT NULL
) STRICT;

CREATE INDEX IF NOT EXISTS FW_AiAssistantMessage_conversation
ON FW_AiAssistantMessage(conversation_id, id);

INSERT INTO sqlite_sequence(name, seq)
SELECT 'FW_AiAssistantConversation', 1099511627776
WHERE NOT EXISTS (SELECT 1 FROM sqlite_sequence WHERE name='FW_AiAssistantConversation');
INSERT INTO sqlite_sequence(name, seq)
SELECT 'FW_AiAssistantRun', 1099511627776
WHERE NOT EXISTS (SELECT 1 FROM sqlite_sequence WHERE name='FW_AiAssistantRun');

CREATE TABLE IF NOT EXISTS FW_AiRecordProposal (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    conversation_id INTEGER REFERENCES FW_AiAssistantConversation(id) ON DELETE SET NULL,
    account_id INTEGER NOT NULL REFERENCES FW_Account(id) ON DELETE CASCADE,
    app TEXT NOT NULL,
    table_name TEXT NOT NULL,
    op TEXT NOT NULL CHECK(op IN ('create', 'update')),
    record_id INTEGER,
    base_version INTEGER,
    body_json TEXT NOT NULL,
    before_json TEXT NOT NULL,
    status TEXT NOT NULL CHECK(status IN ('pending', 'confirmed', 'discarded', 'expired', 'failed')),
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    reviewed_at INTEGER,
    result_record_id INTEGER,
    error_code TEXT
) STRICT;

CREATE INDEX IF NOT EXISTS FW_AiRecordProposal_owner ON FW_AiRecordProposal(account_id, status);
CREATE INDEX IF NOT EXISTS FW_AiRecordProposal_conversation ON FW_AiRecordProposal(conversation_id);

-- Proposed values go with their conversation, however it is deleted.
CREATE TRIGGER IF NOT EXISTS FW_AiRecordProposal_forget
BEFORE DELETE ON FW_AiAssistantConversation
BEGIN
    UPDATE FW_AiRecordProposal
    SET body_json = '{}', before_json = '{}',
        status = CASE status WHEN 'pending' THEN 'discarded' ELSE status END
    WHERE conversation_id = OLD.id;
END;

-- A changed provider or address is a new recipient: the data notice is accepted again.
CREATE TRIGGER IF NOT EXISTS FW_AiDataConsent_moved
AFTER UPDATE OF provider, base_url ON FW_AiConnection
WHEN OLD.provider IS NOT NEW.provider OR OLD.base_url IS NOT NEW.base_url
BEGIN
    DELETE FROM FW_AiDataConsent WHERE connection_id = NEW.id;
END;
