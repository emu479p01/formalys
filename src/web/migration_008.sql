-- Layers: immutable versioned ISV cores, app bindings, per-app LOC/DEV/CUS overlays and layer grants.
-- forms.body stays the published, materialized effective form.
CREATE TABLE cores(
    name TEXT NOT NULL,
    version INTEGER NOT NULL CHECK(version>0),
    body TEXT NOT NULL CHECK(json_valid(body)),
    at INTEGER NOT NULL DEFAULT(unixepoch()),
    PRIMARY KEY(name,version)
);
CREATE TRIGGER cores_keep_update BEFORE UPDATE ON cores
BEGIN SELECT RAISE(ABORT,'cores are immutable'); END;
CREATE TRIGGER cores_keep_delete BEFORE DELETE ON cores
BEGIN SELECT RAISE(ABORT,'cores are immutable'); END;
CREATE TABLE bindings(
    app TEXT PRIMARY KEY REFERENCES forms,
    core TEXT NOT NULL,
    version INTEGER NOT NULL,
    FOREIGN KEY(core,version) REFERENCES cores(name,version)
);
CREATE TABLE overlays(
    app TEXT NOT NULL REFERENCES bindings,
    layer TEXT NOT NULL CHECK(layer IN ('LOC','DEV','CUS')),
    body TEXT NOT NULL CHECK(json_valid(body)),
    PRIMARY KEY(app,layer)
);
CREATE TABLE layer_grants(
    user TEXT NOT NULL REFERENCES principals ON DELETE CASCADE,
    app TEXT NOT NULL REFERENCES forms,
    layer TEXT NOT NULL CHECK(layer IN ('LOC','CUS')),
    PRIMARY KEY(user,app,layer)
);
PRAGMA user_version=8;
