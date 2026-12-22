-- exchange_meta tables. Every system table uses the FW_ prefix and STRICT.
-- Installation identity, vendor trust and model licences stay outside packages.
CREATE TABLE FW_LicenseIdentity (
    id INTEGER PRIMARY KEY CHECK(id = 1),
    installation_id TEXT NOT NULL CHECK(length(installation_id) > 0),
    customer TEXT NOT NULL
) STRICT;
CREATE TABLE FW_LicenseVendor (
    vendor TEXT PRIMARY KEY CHECK(length(vendor) > 0),
    public_key TEXT NOT NULL CHECK(length(public_key) > 0)
) STRICT;
CREATE TABLE FW_ModelLicense (
    app TEXT NOT NULL,
    model TEXT NOT NULL,
    json TEXT NOT NULL,
    sequence INTEGER NOT NULL CHECK(sequence >= 1),
    PRIMARY KEY (app, model)
) STRICT;
CREATE TABLE FW_LicenseAudit (
    id INTEGER PRIMARY KEY,
    created_at TEXT NOT NULL,
    actor TEXT NOT NULL,
    action TEXT NOT NULL,
    detail TEXT NOT NULL
) STRICT;
CREATE TABLE FW_PackageAudit (
    id INTEGER PRIMARY KEY,
    recorded_at INTEGER NOT NULL DEFAULT(unixepoch()),
    account_id INTEGER NOT NULL,
    action TEXT NOT NULL,
    app TEXT NOT NULL,
    models TEXT NOT NULL,
    checksum TEXT NOT NULL,
    outcome TEXT NOT NULL CHECK(outcome IN ('success','denied','failed'))
) STRICT;
