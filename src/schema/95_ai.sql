CREATE TABLE IF NOT EXISTS FW_AiToken (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    account_id INTEGER NOT NULL REFERENCES FW_Account(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    token_hash BLOB NOT NULL UNIQUE CHECK(length(token_hash) = 32),
    apps_json TEXT NOT NULL,
    scopes_json TEXT NOT NULL,
    expires_at INTEGER NOT NULL,
    revoked_at INTEGER,
    created_at INTEGER NOT NULL,
    last_used_at INTEGER
) STRICT;

CREATE TABLE IF NOT EXISTS FW_AiProposal (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    -- NULL is kept for proposals that do not come from a token. This version never writes it and does not list it.
    token_id INTEGER REFERENCES FW_AiToken(id) ON DELETE CASCADE,
    account_id INTEGER NOT NULL REFERENCES FW_Account(id) ON DELETE CASCADE,
    change_set_json TEXT NOT NULL,
    preview_json TEXT NOT NULL,
    status TEXT NOT NULL CHECK(status IN ('pending', 'approved', 'rejected')),
    created_at INTEGER NOT NULL,
    reviewed_at INTEGER,
    reviewed_by INTEGER REFERENCES FW_Account(id) ON DELETE SET NULL,
    result_json TEXT
) STRICT;
