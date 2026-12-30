-- Tables added within schema 11. A server start adds them, so an instance or a restored
-- backup from an earlier release works without them until then. An earlier server does not
-- know them: the cascades keep its account and intent deletes working.

-- Master Admins besides the primary owner in FW_InstanceOwner.
CREATE TABLE IF NOT EXISTS FW_InstanceAdmin (
    account_id INTEGER PRIMARY KEY REFERENCES FW_Account(id) ON DELETE CASCADE,
    granted_by INTEGER NOT NULL,
    granted_at INTEGER NOT NULL DEFAULT(unixepoch())
) STRICT;

-- The session that confirmed a link request, and the one that started a provider round trip.
CREATE TABLE IF NOT EXISTS FW_LinkBinding (
    account_id INTEGER PRIMARY KEY REFERENCES FW_LinkIntent(account_id) ON DELETE CASCADE,
    session_digest BLOB NOT NULL
) STRICT;
CREATE TABLE IF NOT EXISTS FW_OidcLinkBinding (
    state TEXT PRIMARY KEY REFERENCES FW_OidcLogin(state) ON DELETE CASCADE,
    session_digest BLOB NOT NULL
) STRICT;

-- Which Master Admin allowed a provider account to be linked, so that it ends with the right.
CREATE TABLE IF NOT EXISTS FW_SsoLinkAllowBy (
    account_id INTEGER PRIMARY KEY REFERENCES FW_SsoLinkAllow(account_id) ON DELETE CASCADE,
    created_by INTEGER NOT NULL
) STRICT;

-- A service token runs the functions it names as the account in run_as. account_id made it.
-- Only the SHA-256 of the secret is stored.
CREATE TABLE IF NOT EXISTS FW_FunctionToken (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    tokenHash BLOB NOT NULL UNIQUE CHECK(length(tokenHash) = 32),
    account_id INTEGER NOT NULL REFERENCES FW_Account(id) ON DELETE CASCADE,
    run_as INTEGER NOT NULL REFERENCES FW_Account(id) ON DELETE CASCADE,
    createdBy TEXT NOT NULL,
    createdAt INTEGER NOT NULL DEFAULT(unixepoch()),
    expiresAt INTEGER,
    lastUsedAt INTEGER,
    revokedAt INTEGER
) STRICT;
CREATE TABLE IF NOT EXISTS FW_FunctionTokenScope (
    tokenId INTEGER NOT NULL REFERENCES FW_FunctionToken(id) ON DELETE CASCADE,
    functionName TEXT NOT NULL,
    PRIMARY KEY(tokenId, functionName)
) STRICT;

-- A function call with an Idempotency-Key, kept for 24 hours: SHA-256 of the key and of the
-- arguments, and the answer. Without a status the call started and has not ended. The answer
-- of an ended call is missing when it was too large to keep.
CREATE TABLE IF NOT EXISTS FW_FunctionCall (
    tokenId INTEGER NOT NULL REFERENCES FW_FunctionToken(id) ON DELETE CASCADE,
    functionName TEXT NOT NULL,
    keyHash BLOB NOT NULL CHECK(length(keyHash) = 32),
    argsHash BLOB NOT NULL CHECK(length(argsHash) = 32),
    status INTEGER,
    answer TEXT,
    createdAt INTEGER NOT NULL DEFAULT(unixepoch()),
    PRIMARY KEY(tokenId, functionName, keyHash)
) STRICT;
CREATE INDEX IF NOT EXISTS FW_FunctionCall_createdAt ON FW_FunctionCall(createdAt);
