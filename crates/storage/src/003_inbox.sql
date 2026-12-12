-- Derive everything from the original sources, which may be withdrawn.
CREATE TABLE inbox_excluded(space TEXT PRIMARY KEY REFERENCES spaces(id));
CREATE TABLE inbox_muted(topic TEXT PRIMARY KEY);
CREATE TABLE notices(
    id TEXT PRIMARY KEY,
    identity TEXT NOT NULL UNIQUE,
    anchor TEXT NOT NULL REFERENCES messages(id),
    peer TEXT REFERENCES messages(id),
    topic TEXT NOT NULL,
    title TEXT NOT NULL,
    summary TEXT NOT NULL,
    url TEXT NOT NULL,
    via TEXT NOT NULL,
    created INTEGER NOT NULL,
    seen INTEGER NOT NULL DEFAULT 0,
    archived INTEGER NOT NULL DEFAULT 0,
    reply TEXT REFERENCES spaces(id)
);
CREATE INDEX notices_by_date ON notices(archived,created DESC);
CREATE INDEX notices_by_message ON notices(anchor);
CREATE TABLE inbox_calls(
    id TEXT PRIMARY KEY,
    day INTEGER NOT NULL,
    fingerprint TEXT NOT NULL,
    started INTEGER NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('started','failed','done','cancelled')),
    UNIQUE(day,fingerprint)
);
CREATE INDEX recent_calls ON inbox_calls(started);
-- Keep digests only. An unused result should not become tomorrow's "news".
CREATE TABLE inbox_visited(identity TEXT PRIMARY KEY, observed INTEGER NOT NULL);
CREATE INDEX visits_by_date ON inbox_visited(observed);
CREATE INDEX notices_by_topic ON notices(topic,created DESC);
CREATE INDEX previous_search ON inbox_calls(fingerprint,started DESC);
CREATE VIEW assistant_spaces AS
 SELECT s.id,s.title,s.parent FROM spaces s LEFT JOIN spaces p ON p.id=s.parent
 WHERE s.archived=0 AND coalesce(p.archived,0)=0
 AND NOT EXISTS(SELECT 1 FROM inbox_excluded e WHERE e.space=s.id OR e.space=s.parent);
CREATE VIEW visible_notices AS
 SELECT n.*,a.space AS scope,b.space AS other,s.title AS location,t.title AS related
 FROM notices n JOIN messages a ON a.id=n.anchor JOIN assistant_spaces s ON s.id=a.space
 LEFT JOIN messages b ON b.id=n.peer LEFT JOIN assistant_spaces t ON t.id=b.space
 WHERE n.peer IS NULL OR t.id IS NOT NULL;
