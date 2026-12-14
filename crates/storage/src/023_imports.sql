-- A resumable project import belongs to one authenticated client. Normal
-- document queries and backups never expose the uncommitted selection.
CREATE TABLE imports (
    id TEXT PRIMARY KEY,
    owner TEXT NOT NULL,
    space TEXT NOT NULL REFERENCES spaces(id) ON DELETE CASCADE,
    files TEXT NOT NULL CHECK(json_valid(files)),
    position INTEGER NOT NULL DEFAULT 0,
    skipped INTEGER NOT NULL DEFAULT 0,
    payload TEXT REFERENCES payloads(id) ON DELETE SET NULL,
    touched INTEGER NOT NULL
);
CREATE UNIQUE INDEX active_import ON imports(owner,space) WHERE files<>'[]';
