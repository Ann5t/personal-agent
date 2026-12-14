-- Public cache, absent from project search, model input and portable backups.
CREATE TABLE inbox_files (
    id TEXT PRIMARY KEY,
    notice TEXT NOT NULL REFERENCES notices(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    url TEXT NOT NULL,
    digest TEXT NOT NULL,
    mime TEXT NOT NULL,
    size INTEGER NOT NULL CHECK(size>0),
    content BLOB NOT NULL,
    payload TEXT REFERENCES payloads(id),
    CHECK ((payload IS NULL AND length(content)=size) OR (payload IS NOT NULL AND length(content)=0)),
    UNIQUE(notice,url),
    UNIQUE(notice,digest)
);
INSERT INTO inbox_files SELECT id,notice,name,url,digest,'application/pdf',length(body),body,NULL FROM inbox_pdf ORDER BY rowid;
DROP TABLE inbox_pdf;
CREATE INDEX notice_references ON inbox_files(payload) WHERE payload IS NOT NULL;
DROP TRIGGER last_revision_released;
CREATE TRIGGER last_revision_released AFTER DELETE ON revisions WHEN OLD.payload IS NOT NULL
BEGIN
    DELETE FROM payloads WHERE id=OLD.payload
      AND NOT EXISTS(SELECT 1 FROM inbox_files WHERE payload=OLD.payload)
      AND NOT EXISTS(SELECT 1 FROM revisions WHERE payload=OLD.payload)
      AND NOT EXISTS(SELECT 1 FROM draft_payloads WHERE payload=OLD.payload);
END;
CREATE TRIGGER last_notice_released AFTER DELETE ON inbox_files WHEN OLD.payload IS NOT NULL
BEGIN
    DELETE FROM payloads WHERE id=OLD.payload
      AND NOT EXISTS(SELECT 1 FROM inbox_files WHERE payload=OLD.payload)
      AND NOT EXISTS(SELECT 1 FROM revisions WHERE payload=OLD.payload)
      AND NOT EXISTS(SELECT 1 FROM draft_payloads WHERE payload=OLD.payload);
END;

ALTER TABLE notices ADD COLUMN download_issue TEXT NOT NULL DEFAULT '';
