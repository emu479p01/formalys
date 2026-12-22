-- auth tables. Every system table uses the FW_ prefix and STRICT.
-- Identity v2: accounts are email + password. SSO is optional, linked per person,
-- and off until the Master Admin enables a tested provider.
CREATE TABLE FW_AuthConfig (
    id INTEGER PRIMARY KEY CHECK(id = 1),
    owner_email TEXT NOT NULL CHECK(length(owner_email) > 2),
    branding_title TEXT NOT NULL DEFAULT 'Formalys',
    access_enabled INTEGER NOT NULL DEFAULT 0 CHECK(access_enabled IN (0, 1)),
    oidc_enabled INTEGER NOT NULL DEFAULT 0 CHECK(oidc_enabled IN (0, 1)),
    access_issuer TEXT,
    access_aud TEXT,
    oidc_issuer TEXT,
    oidc_client_id TEXT,
    access_tested_at INTEGER,
    oidc_tested_at INTEGER,
    -- SHA-256 of the client secret the settings expect in the secret file.
    oidc_secret_digest BLOB
) STRICT;
CREATE TABLE FW_Account (
    id INTEGER PRIMARY KEY,
    email TEXT NOT NULL UNIQUE,
    display_name TEXT NOT NULL,
    locale TEXT NOT NULL DEFAULT 'en',
    enabled INTEGER NOT NULL DEFAULT 1 CHECK(enabled IN (0, 1)),
    created_at INTEGER NOT NULL DEFAULT(unixepoch())
) STRICT;
CREATE TABLE FW_Identity (
    id INTEGER PRIMARY KEY,
    account_id INTEGER NOT NULL REFERENCES FW_Account(id),
    issuer TEXT NOT NULL,
    subject TEXT NOT NULL,
    email TEXT NOT NULL,
    provider TEXT NOT NULL CHECK(provider IN ('access', 'oidc')),
    UNIQUE(issuer, subject),
    UNIQUE(account_id, provider)
) STRICT;
CREATE TABLE FW_Credential (
    account_id INTEGER PRIMARY KEY REFERENCES FW_Account(id),
    password_hash TEXT NOT NULL
) STRICT;
CREATE TABLE FW_PendingSetup (
    id INTEGER PRIMARY KEY CHECK(id = 1),
    email TEXT NOT NULL,
    setup_hash BLOB,
    setup_expires_at INTEGER,
    setup_failures INTEGER NOT NULL DEFAULT 0 CHECK(setup_failures >= 0)
) STRICT;
CREATE TABLE FW_InstanceOwner (
    id INTEGER PRIMARY KEY CHECK(id = 1),
    account_id INTEGER NOT NULL UNIQUE REFERENCES FW_Account(id)
) STRICT;
CREATE TABLE FW_Session (
    id INTEGER PRIMARY KEY,
    token_hash BLOB NOT NULL UNIQUE,
    account_id INTEGER NOT NULL REFERENCES FW_Account(id),
    signed_in_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    via TEXT NOT NULL CHECK(via IN ('password', 'access', 'oidc')),
    identity_issuer TEXT,
    identity_subject TEXT
) STRICT;
CREATE TABLE FW_Invite (
    id INTEGER PRIMARY KEY,
    email TEXT NOT NULL,
    token_hash BLOB NOT NULL UNIQUE,
    created_by INTEGER NOT NULL REFERENCES FW_Account(id),
    expires_at INTEGER NOT NULL,
    accepted_at INTEGER,
    accepted_account_id INTEGER REFERENCES FW_Account(id)
) STRICT;
CREATE TABLE FW_LoginLock (
    email TEXT NOT NULL,
    source TEXT NOT NULL,
    failures INTEGER NOT NULL,
    last_failure_at INTEGER NOT NULL,
    locked_until INTEGER,
    PRIMARY KEY (email, source)
) STRICT;
CREATE TABLE FW_AccountBackoff (
    email TEXT PRIMARY KEY,
    failures INTEGER NOT NULL,
    last_failure_at INTEGER NOT NULL
) STRICT;
CREATE TABLE FW_SourceBackoff (
    source TEXT PRIMARY KEY,
    failures INTEGER NOT NULL,
    last_failure_at INTEGER NOT NULL,
    locked_until INTEGER
) STRICT;
CREATE TABLE FW_ConfirmLock (
    account_id INTEGER NOT NULL REFERENCES FW_Account(id),
    session_key TEXT NOT NULL,
    failures INTEGER NOT NULL,
    last_failure_at INTEGER NOT NULL,
    locked_until INTEGER,
    PRIMARY KEY (account_id, session_key)
) STRICT;
CREATE TABLE FW_OidcLogin (
    state TEXT PRIMARY KEY,
    nonce TEXT NOT NULL,
    verifier TEXT NOT NULL,
    expires_at INTEGER NOT NULL,
    purpose TEXT NOT NULL CHECK(purpose IN ('login', 'link')),
    account_id INTEGER REFERENCES FW_Account(id)
) STRICT;
CREATE TABLE FW_SsoLinkAllow (
    account_id INTEGER PRIMARY KEY REFERENCES FW_Account(id),
    expected_email TEXT NOT NULL,
    expires_at INTEGER NOT NULL,
    used_at INTEGER
) STRICT;
CREATE UNIQUE INDEX FW_SsoLinkAllow_expected_active
    ON FW_SsoLinkAllow(expected_email) WHERE used_at IS NULL;
CREATE TABLE FW_LinkIntent (
    account_id INTEGER PRIMARY KEY REFERENCES FW_Account(id),
    provider TEXT NOT NULL CHECK(provider IN ('access', 'oidc')),
    expires_at INTEGER NOT NULL
) STRICT;
CREATE TABLE FW_AuthAudit (
    id INTEGER PRIMARY KEY,
    recorded_at INTEGER NOT NULL DEFAULT(unixepoch()),
    account_id INTEGER,
    via TEXT,
    operation TEXT NOT NULL,
    outcome TEXT NOT NULL CHECK(outcome IN ('success', 'denied', 'failed')),
    source TEXT
) STRICT;
