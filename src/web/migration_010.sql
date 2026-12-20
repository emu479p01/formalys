-- Operator-stored links between a corporate identity and a Formalys principal.
-- Nothing reads this table for sign-in in this release.
CREATE TABLE sso_links(
    user TEXT PRIMARY KEY REFERENCES principals(user) ON DELETE CASCADE,
    issuer TEXT NOT NULL,
    subject TEXT NOT NULL,
    app TEXT NOT NULL,
    role TEXT NOT NULL CHECK(role IN ('designer','viewer','editor','app-admin')),
    at INTEGER NOT NULL DEFAULT(unixepoch()),
    UNIQUE(issuer, subject)
);
PRAGMA user_version=10;
