CREATE TABLE FW_IntegrationSetting (
    name TEXT PRIMARY KEY,
    value TEXT NOT NULL CHECK(json_valid(value)),
    modified_at INTEGER NOT NULL DEFAULT(unixepoch())
) STRICT;

CREATE TABLE FW_MailAttempt (
    id INTEGER PRIMARY KEY,
    account_id INTEGER NOT NULL,
    attempted_at INTEGER NOT NULL DEFAULT(unixepoch())
) STRICT;

CREATE INDEX FW_MailAttempt_rate ON FW_MailAttempt(account_id, attempted_at);
CREATE INDEX FW_MailAttempt_expiry ON FW_MailAttempt(attempted_at);
