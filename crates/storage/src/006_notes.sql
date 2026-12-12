-- Authoritative link between an adopted project answer and its editable note.
-- Historical text remains in revisions and the original message is immutable.
CREATE TABLE project_notes (
    message TEXT PRIMARY KEY REFERENCES messages(id),
    document TEXT NOT NULL UNIQUE REFERENCES documents(id)
);
