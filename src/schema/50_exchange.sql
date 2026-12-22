-- Attachments and content-addressed files. Every system table uses the FW_ prefix and STRICT.
-- A file is immutable and named by its SHA-256. The row is the truth; files
-- outside the database are kept until a retention period has passed.
CREATE TABLE FW_Blob (
    sha256 TEXT PRIMARY KEY CHECK(length(sha256) = 64 AND sha256 NOT GLOB '*[^0-9a-f]*'),
    bytes INTEGER NOT NULL CHECK(bytes >= 0),
    createdAt INTEGER NOT NULL DEFAULT(unixepoch())
) STRICT;
CREATE TABLE FW_BlobRetired (
    sha256 TEXT PRIMARY KEY REFERENCES FW_Blob(sha256),
    retiredAt INTEGER NOT NULL
) STRICT;
CREATE TABLE FW_Attachment (
    attachmentId TEXT PRIMARY KEY CHECK(length(attachmentId) = 32),
    parentTable TEXT NOT NULL,
    parentId INTEGER NOT NULL CHECK(parentId > 0),
    kind TEXT NOT NULL CHECK(kind IN ('file', 'note', 'url')),
    name TEXT NOT NULL,
    sha256 TEXT REFERENCES FW_Blob(sha256),
    originalName TEXT,
    mimeType TEXT,
    bytes INTEGER,
    text TEXT,
    url TEXT,
    createdAt INTEGER NOT NULL DEFAULT(unixepoch()),
    createdBy TEXT NOT NULL,
    CHECK((kind = 'file') = (sha256 IS NOT NULL))
) STRICT;
CREATE INDEX FW_Attachment_parent ON FW_Attachment(parentTable, parentId);
CREATE INDEX FW_Attachment_sha ON FW_Attachment(sha256);
-- Files kept by archived documents. Counted with live attachments before a file is retired.
CREATE TABLE FW_ArchiveBlobRef (
    archiveId TEXT NOT NULL,
    sha256 TEXT NOT NULL REFERENCES FW_Blob(sha256),
    PRIMARY KEY(archiveId, sha256)
) STRICT;
-- Long work as jobs with status. A job that was running at start becomes failed.
CREATE TABLE FW_DataJob (
    jobId TEXT PRIMARY KEY CHECK(length(jobId) = 32),
    type TEXT NOT NULL CHECK(type IN ('table-import', 'entity-import', 'archive')),
    entityName TEXT NOT NULL DEFAULT '',
    status TEXT NOT NULL CHECK(status IN ('staged', 'running', 'completed', 'failed', 'expired')),
    requestedBy TEXT NOT NULL,
    summaryJson TEXT,
    error TEXT,
    inputPath TEXT,
    resultPath TEXT,
    createdAt INTEGER NOT NULL DEFAULT(unixepoch()),
    modifiedAt INTEGER NOT NULL DEFAULT(unixepoch())
) STRICT;
CREATE INDEX FW_DataJob_type ON FW_DataJob(type, createdAt);

CREATE TABLE FW_AppDataAudit (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    appName TEXT NOT NULL,
    action TEXT NOT NULL CHECK(action IN ('export','replace','delete')),
    detailJson TEXT NOT NULL,
    createdAt INTEGER NOT NULL,
    createdBy TEXT NOT NULL
) STRICT;
CREATE INDEX FW_AppDataAudit_app ON FW_AppDataAudit(appName, id);

CREATE TABLE FW_DataPreview (
    previewId TEXT PRIMARY KEY,
    accountId INTEGER NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('app-data')),
    scope TEXT NOT NULL,
    payload BLOB NOT NULL,
    expiresAt INTEGER NOT NULL
) STRICT;
CREATE INDEX FW_DataPreview_expires ON FW_DataPreview(expiresAt);

-- Archive policy per entity, and the archive catalogue in the main database.
CREATE TABLE FW_ArchivePolicy (
    entityName TEXT PRIMARY KEY,
    enabled INTEGER NOT NULL CHECK(enabled IN (0, 1)),
    businessDateField TEXT NOT NULL,
    ageDays INTEGER NOT NULL CHECK(ageDays >= 0),
    batchSize INTEGER NOT NULL CHECK(batchSize BETWEEN 1 AND 10000),
    includeAttachments INTEGER NOT NULL CHECK(includeAttachments IN (0, 1)),
    schedule TEXT NOT NULL CHECK(schedule IN ('daily', 'weekly')),
    weekday INTEGER NOT NULL CHECK(weekday BETWEEN 0 AND 6),
    timezone TEXT NOT NULL,
    lastRunAt TEXT CHECK(lastRunAt IS NULL OR length(lastRunAt) = 24),
    createdAt INTEGER NOT NULL DEFAULT(unixepoch()),
    createdBy TEXT NOT NULL,
    modifiedAt INTEGER NOT NULL DEFAULT(unixepoch()),
    modifiedBy TEXT NOT NULL
) STRICT;
CREATE TABLE FW_ArchiveDocument (
    archiveId TEXT PRIMARY KEY CHECK(length(archiveId) = 32),
    entityName TEXT NOT NULL,
    businessKey TEXT NOT NULL,
    businessDate TEXT,
    payloadPath TEXT NOT NULL UNIQUE,
    checksum TEXT NOT NULL CHECK(length(checksum) = 64),
    bytes INTEGER NOT NULL CHECK(bytes >= 0),
    createdAt INTEGER NOT NULL,
    createdBy TEXT NOT NULL,
    restoredAt INTEGER
) STRICT;
CREATE INDEX FW_ArchiveDocument_entity ON FW_ArchiveDocument(entityName, businessDate);
