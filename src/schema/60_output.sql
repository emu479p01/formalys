-- output tables. Every system table uses the FW_ prefix and STRICT.

-- A service token reads the views it names with the rights of the account that
-- made it. Only the SHA-256 of the secret is stored.
CREATE TABLE FW_ViewToken (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    tokenHash BLOB NOT NULL UNIQUE CHECK(length(tokenHash) = 32),
    account_id INTEGER NOT NULL REFERENCES FW_Account(id) ON DELETE CASCADE,
    createdBy TEXT NOT NULL,
    createdAt INTEGER NOT NULL DEFAULT(unixepoch()),
    expiresAt INTEGER,
    lastUsedAt INTEGER,
    revokedAt INTEGER
) STRICT;

CREATE TABLE FW_ViewTokenScope (
    tokenId INTEGER NOT NULL REFERENCES FW_ViewToken(id) ON DELETE CASCADE,
    viewName TEXT NOT NULL,
    PRIMARY KEY(tokenId, viewName)
) STRICT;

-- Fonts the owner installed. The files are in the state directory, by hash.
CREATE TABLE FW_Font (
    family TEXT PRIMARY KEY,
    json TEXT NOT NULL,
    installedAt INTEGER NOT NULL DEFAULT(unixepoch())
) STRICT;
