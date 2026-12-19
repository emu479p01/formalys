CREATE TABLE identity(instance TEXT, url TEXT, env TEXT CHECK(env='DEV'), nonce BLOB);
CREATE TABLE apps(name TEXT PRIMARY KEY);
CREATE TABLE members(app TEXT REFERENCES apps, user TEXT, role TEXT CHECK(role IN ('admin','member')), PRIMARY KEY(app,user));
CREATE TABLE history(app TEXT REFERENCES apps, rev INTEGER, version INTEGER, body BLOB, PRIMARY KEY(app,rev));
CREATE TABLE audit(id INTEGER PRIMARY KEY, at INTEGER DEFAULT(unixepoch()), actor TEXT, action TEXT,
 app TEXT, target TEXT, ok INTEGER, reason TEXT, prior INTEGER, current INTEGER);
CREATE INDEX history_version ON history(app, version);
CREATE INDEX app_events ON audit(app, id);
