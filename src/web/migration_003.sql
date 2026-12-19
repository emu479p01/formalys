ALTER TABLE principals ADD COLUMN app_admin INTEGER NOT NULL DEFAULT 0 CHECK(app_admin IN (0,1));
ALTER TABLE principals ADD COLUMN editor INTEGER NOT NULL DEFAULT 0 CHECK(editor IN (0,1));
ALTER TABLE events ADD COLUMN target TEXT;
CREATE TABLE records(
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    app TEXT NOT NULL REFERENCES forms,
    version INTEGER NOT NULL CHECK(version>0),
    form_revision INTEGER NOT NULL,
    body TEXT NOT NULL CHECK(json_valid(body))
);
CREATE INDEX records_by_app ON records(app,id);
PRAGMA user_version=3;
