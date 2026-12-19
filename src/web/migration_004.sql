CREATE TABLE catalogs(app TEXT PRIMARY KEY REFERENCES forms,body TEXT NOT NULL CHECK(json_valid(body)));
CREATE TABLE import_previews(
    user TEXT PRIMARY KEY REFERENCES principals,
    token BLOB NOT NULL,
    app TEXT NOT NULL REFERENCES forms,
    package BLOB NOT NULL,
    revision INTEGER NOT NULL,
    expires INTEGER NOT NULL
);
PRAGMA user_version=4;
