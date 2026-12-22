-- access tables. Every system table uses the FW_ prefix and STRICT.
CREATE TABLE FW_UserRole (
    account_id INTEGER NOT NULL REFERENCES FW_Account(id),
    role TEXT NOT NULL,
    PRIMARY KEY (account_id, role)
) STRICT;
CREATE TABLE FW_AppAccess (
    account_id INTEGER NOT NULL REFERENCES FW_Account(id),
    app TEXT NOT NULL,
    can_open INTEGER NOT NULL CHECK(can_open IN (0, 1)),
    can_customize INTEGER NOT NULL CHECK(can_customize IN (0, 1)),
    modified_by TEXT,
    modified_at INTEGER NOT NULL DEFAULT(unixepoch()),
    PRIMARY KEY (account_id, app)
) STRICT;
CREATE TABLE FW_AppAccessOrigin (
    account_id INTEGER NOT NULL,
    app TEXT NOT NULL,
    source TEXT NOT NULL,
    PRIMARY KEY (account_id, app)
) STRICT;
CREATE TABLE FW_AccessRevocation (
    id INTEGER PRIMARY KEY,
    account_id INTEGER NOT NULL,
    email TEXT NOT NULL,
    app TEXT NOT NULL,
    revoked_at INTEGER NOT NULL DEFAULT(unixepoch())
) STRICT;
ALTER TABLE FW_Audit ADD COLUMN via TEXT NOT NULL DEFAULT 'session';
-- Encrypted fields a function may read or write. Kept outside the artifacts,
-- so exports and package imports never carry a grant.
CREATE TABLE FW_FunctionSecretField (
    function_name TEXT NOT NULL,
    table_name TEXT NOT NULL,
    field_name TEXT NOT NULL,
    granted_by INTEGER NOT NULL REFERENCES FW_Account(id),
    granted_at INTEGER NOT NULL DEFAULT(unixepoch()),
    PRIMARY KEY (function_name, table_name, field_name)
) STRICT;
