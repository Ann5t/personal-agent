CREATE TABLE prefs (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE TABLE services (
    id TEXT PRIMARY KEY,
    config TEXT NOT NULL,
    secret BLOB NOT NULL,
    created INTEGER NOT NULL
);
CREATE TABLE spaces (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL CHECK (kind IN ('project','chat')),
    title TEXT NOT NULL,
    parent TEXT REFERENCES spaces(id),
    archived INTEGER NOT NULL DEFAULT 0,
    config TEXT NOT NULL,
    created INTEGER NOT NULL,
    updated INTEGER NOT NULL,
    revision INTEGER NOT NULL DEFAULT 1,
    CHECK (kind = 'chat' OR parent IS NULL),
    CHECK (id <> parent)
);
CREATE INDEX spaces_parent ON spaces(parent);
CREATE TABLE messages (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    space TEXT NOT NULL REFERENCES spaces(id),
    role TEXT NOT NULL CHECK (role IN ('user','assistant')),
    body TEXT NOT NULL,
    phase TEXT NOT NULL CHECK (phase IN ('pending','running','complete','stopped','failed','interrupted')),
    created INTEGER NOT NULL,
    details TEXT NOT NULL
);
CREATE INDEX messages_by_space ON messages(space,seq);
CREATE INDEX active_messages ON messages(phase) WHERE phase IN ('pending','running');
CREATE TABLE documents (
    id TEXT PRIMARY KEY,
    space TEXT NOT NULL REFERENCES spaces(id),
    shared INTEGER NOT NULL,
    name TEXT NOT NULL,
    version INTEGER NOT NULL,
    updated INTEGER NOT NULL
);
CREATE INDEX documents_by_space ON documents(space,shared);
CREATE TABLE revisions (
    document TEXT REFERENCES documents(id),
    version INTEGER NOT NULL,
    created INTEGER NOT NULL,
    mime TEXT NOT NULL,
    content BLOB NOT NULL,
    digest TEXT NOT NULL,
    extracted TEXT NOT NULL,
    source TEXT NOT NULL,
    PRIMARY KEY (document,version)
);
CREATE INDEX identical_uploads ON revisions(digest);
CREATE TABLE commands (
    id TEXT PRIMARY KEY,
    fingerprint TEXT NOT NULL,
    result TEXT NOT NULL,
    created INTEGER NOT NULL
);
INSERT INTO prefs VALUES ('revision','0');
