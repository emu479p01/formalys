-- Saved record views: a named search, sort and value filter per app.
CREATE TABLE saved_views(
    id INTEGER PRIMARY KEY,
    app TEXT NOT NULL REFERENCES forms,
    name TEXT NOT NULL,
    query TEXT NOT NULL CHECK(json_valid(query)),
    revision INTEGER NOT NULL CHECK(revision>0),
    user TEXT,
    at INTEGER NOT NULL DEFAULT(unixepoch()),
    UNIQUE(app,name)
);
CREATE INDEX saved_views_by_app ON saved_views(app,name);
PRAGMA user_version=6;
