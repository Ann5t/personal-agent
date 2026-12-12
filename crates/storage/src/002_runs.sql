-- An approval and its delivery state share one record and one transaction.
CREATE TABLE runs (
    id TEXT PRIMARY KEY,
    space TEXT NOT NULL REFERENCES spaces(id),
    message TEXT NOT NULL REFERENCES messages(id),
    target TEXT NOT NULL,
    active INTEGER NOT NULL,
    waiting INTEGER NOT NULL,
    due INTEGER NOT NULL,
    data TEXT NOT NULL,
    summary TEXT NOT NULL,
    request TEXT UNIQUE
);
CREATE INDEX runs_thread ON runs(space, message);
CREATE INDEX runs_active ON runs(active, target, due);
CREATE INDEX runs_waiting ON runs(waiting, space);

-- A separate journal belongs to the execution device, even when both roles are local.
-- Acknowledged records keep the id and fingerprint, without retaining another copy of the script.
CREATE TABLE receipts (
    owner TEXT NOT NULL,
    id TEXT NOT NULL,
    fingerprint TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('received','armed','pending','acked')),
    event TEXT,
    PRIMARY KEY (owner, id)
);
CREATE INDEX receipts_unsent ON receipts(owner,state);
