-- data tables. Every system table uses the FW_ prefix and STRICT.
CREATE TABLE FW_ManagedIndex (
    tableName TEXT NOT NULL,
    indexName TEXT NOT NULL,
    definition TEXT NOT NULL,
    PRIMARY KEY (tableName, indexName)
) STRICT;
CREATE TABLE FW_RecordHistory (
    id INTEGER PRIMARY KEY,
    tableName TEXT NOT NULL,
    recordId INTEGER NOT NULL,
    version INTEGER NOT NULL,
    operation TEXT NOT NULL CHECK(operation IN ('insert','update','delete')),
    account_id INTEGER,
    recorded_at INTEGER NOT NULL DEFAULT(unixepoch()),
    snapshot TEXT NOT NULL
) STRICT;
CREATE TRIGGER FW_RecordHistory_keep_update BEFORE UPDATE ON FW_RecordHistory
BEGIN SELECT RAISE(ABORT, 'record history is immutable'); END;
CREATE TRIGGER FW_RecordHistory_keep_delete BEFORE DELETE ON FW_RecordHistory
BEGIN SELECT RAISE(ABORT, 'record history is immutable'); END;
CREATE TABLE FW_RecordDraft (
    token TEXT PRIMARY KEY,
    owner TEXT NOT NULL,
    account_id INTEGER NOT NULL DEFAULT 0,
    app TEXT NOT NULL DEFAULT '',
    tableName TEXT NOT NULL,
    revision TEXT NOT NULL,
    expiresAt INTEGER NOT NULL,
    snapshot TEXT NOT NULL,
    recordId INTEGER
) STRICT;
CREATE TABLE FW_SavedFilter (
    id INTEGER PRIMARY KEY,
    account_id INTEGER NOT NULL,
    app TEXT NOT NULL DEFAULT '',
    tableName TEXT NOT NULL,
    name TEXT NOT NULL,
    query TEXT NOT NULL,
    UNIQUE(account_id, tableName, name)
) STRICT;
CREATE TABLE FW_EncryptionKey (
    id INTEGER PRIMARY KEY CHECK(id = 1),
    key_id TEXT NOT NULL
) STRICT;
