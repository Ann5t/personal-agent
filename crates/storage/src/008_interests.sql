-- Only contains locally extracted short queries while the user explicitly opts in.
CREATE TABLE inbox_interests (
    anchor TEXT NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    term TEXT NOT NULL,
    PRIMARY KEY(anchor,term)
) WITHOUT ROWID;
CREATE INDEX interest_terms ON inbox_interests(term);
