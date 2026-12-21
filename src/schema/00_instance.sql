-- Fresh installations only. Keep the identity tuple used by the signed runner.
CREATE TABLE web_identity (
    id INTEGER PRIMARY KEY CHECK(id = 1),
    instance TEXT NOT NULL CHECK(length(instance) > 0),
    env TEXT NOT NULL CHECK(env IN ('DEV', 'UAT', 'PROD')),
    origin TEXT NOT NULL
) STRICT;
CREATE TABLE FW_Revision (
    id INTEGER PRIMARY KEY CHECK(id = 1),
    revision INTEGER NOT NULL CHECK(revision >= 0)
) STRICT;
INSERT INTO FW_Revision VALUES(1, 0);
CREATE TABLE FW_Audit (
    id INTEGER PRIMARY KEY,
    recorded_at INTEGER NOT NULL DEFAULT(unixepoch()),
    account_id INTEGER,
    app TEXT,
    operation TEXT NOT NULL,
    revision INTEGER NOT NULL,
    outcome TEXT NOT NULL CHECK(outcome IN ('success','denied','failed'))
) STRICT;
