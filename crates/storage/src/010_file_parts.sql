-- Uploads are private until the same device attaches a sealed payload to a
-- document revision. Incomplete payloads never appear in project listings.
CREATE TABLE payloads (
    id TEXT PRIMARY KEY,
    owner TEXT NOT NULL,
    size INTEGER NOT NULL CHECK(size > 0),
    received INTEGER NOT NULL DEFAULT 0 CHECK(received BETWEEN 0 AND size),
    digest TEXT,
    touched INTEGER NOT NULL
);
CREATE TABLE payload_parts (
    payload TEXT NOT NULL REFERENCES payloads(id) ON DELETE CASCADE,
    start INTEGER NOT NULL CHECK(start >= 0),
    data BLOB NOT NULL,
    digest TEXT NOT NULL,
    PRIMARY KEY (payload, start)
) WITHOUT ROWID;
ALTER TABLE revisions ADD COLUMN payload TEXT REFERENCES payloads(id);
ALTER TABLE revisions ADD COLUMN byte_count INTEGER;
CREATE INDEX file_references ON revisions(payload) WHERE payload IS NOT NULL;
CREATE TABLE draft_payloads (
    slot TEXT NOT NULL REFERENCES prefs(key) ON DELETE CASCADE,
    payload TEXT NOT NULL REFERENCES payloads(id),
    PRIMARY KEY(slot,payload)
) WITHOUT ROWID;
CREATE INDEX draft_references ON draft_payloads(payload);
CREATE INDEX pending_payloads ON payloads(touched);
CREATE TRIGGER last_revision_released AFTER DELETE ON revisions WHEN OLD.payload IS NOT NULL
BEGIN
    DELETE FROM payloads WHERE id=OLD.payload
      AND NOT EXISTS(SELECT 1 FROM revisions WHERE payload=OLD.payload)
      AND NOT EXISTS(SELECT 1 FROM draft_payloads WHERE payload=OLD.payload);
END;
