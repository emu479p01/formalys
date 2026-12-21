-- meta tables. Every system table uses the FW_ prefix and STRICT.
CREATE TABLE FW_Artifact (
    kind TEXT NOT NULL,
    name TEXT NOT NULL,
    app TEXT NOT NULL,
    model TEXT NOT NULL,
    layer TEXT,
    json TEXT NOT NULL,
    PRIMARY KEY (kind, name, app, model)
) STRICT;
CREATE INDEX FW_Artifact_app_model ON FW_Artifact(app, model);
CREATE INDEX FW_Artifact_kind_name ON FW_Artifact(kind, name);
CREATE TABLE FW_ChangeSetAudit (
    id INTEGER PRIMARY KEY,
    recorded_at INTEGER NOT NULL DEFAULT(unixepoch()),
    account_id INTEGER NOT NULL,
    source TEXT NOT NULL,
    base_revision TEXT NOT NULL,
    next_revision TEXT NOT NULL,
    description TEXT,
    change_set_json TEXT NOT NULL,
    result_json TEXT NOT NULL
) STRICT;
CREATE TABLE FW_OrphanTable (
    name TEXT PRIMARY KEY,
    app TEXT,
    recorded_at INTEGER NOT NULL DEFAULT(unixepoch())
) STRICT;
