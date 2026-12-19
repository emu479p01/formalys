-- Portable cores: one immutable lineage identity per core family, and expiring
-- single-use previews of a core version change.
CREATE TABLE core_lineages(
    name TEXT PRIMARY KEY,
    lineage TEXT NOT NULL UNIQUE CHECK(length(lineage)=64 AND lineage NOT GLOB '*[^0-9a-f]*'),
    at INTEGER NOT NULL DEFAULT(unixepoch())
);
CREATE TRIGGER core_lineages_keep_update BEFORE UPDATE ON core_lineages
BEGIN SELECT RAISE(ABORT,'core lineages are immutable'); END;
CREATE TRIGGER core_lineages_keep_delete BEFORE DELETE ON core_lineages
BEGIN SELECT RAISE(ABORT,'core lineages are immutable'); END;
CREATE TABLE change_previews(
    digest BLOB PRIMARY KEY,
    app TEXT NOT NULL UNIQUE REFERENCES forms,
    core TEXT NOT NULL,
    version INTEGER NOT NULL,
    from_version INTEGER NOT NULL,
    app_revision INTEGER NOT NULL,
    impact TEXT NOT NULL CHECK(json_valid(impact)),
    expires INTEGER NOT NULL,
    FOREIGN KEY(core,version) REFERENCES cores(name,version)
);
PRAGMA user_version=9;
