-- Append-only form snapshots. Existing apps start from their current form: no earlier history is invented.
CREATE TABLE form_history(
    app TEXT NOT NULL REFERENCES forms,
    revision INTEGER NOT NULL CHECK(revision>0),
    body TEXT NOT NULL CHECK(json_valid(body)),
    user TEXT,
    at INTEGER NOT NULL DEFAULT(unixepoch()),
    restored_from INTEGER,
    PRIMARY KEY(app,revision)
);
CREATE TRIGGER form_history_keep_update BEFORE UPDATE ON form_history
BEGIN SELECT RAISE(ABORT,'form history is immutable'); END;
CREATE TRIGGER form_history_keep_delete BEFORE DELETE ON form_history
BEGIN SELECT RAISE(ABORT,'form history is immutable'); END;
INSERT INTO form_history(app,revision,body) SELECT app,json_extract(body,'$.revision'),body FROM forms;
PRAGMA user_version=5;
