-- A saved statement always has a reviewable source. Keep a revision even after
-- forgetting so an old editor on another device cannot silently recreate it.
CREATE TABLE memories(
    message TEXT PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
    body TEXT NOT NULL CHECK(length(body)<=600),
    personal INTEGER NOT NULL CHECK(personal IN(0,1)),
    automatic INTEGER NOT NULL CHECK(automatic IN(0,1)),
    revision INTEGER NOT NULL CHECK(revision>=1),
    updated INTEGER NOT NULL
);
CREATE INDEX memories_recent ON memories(updated DESC, message);
CREATE TABLE memory_paused(space TEXT PRIMARY KEY REFERENCES spaces(id) ON DELETE CASCADE);
-- User-visible history stays verbatim. Suppress a superseded remember request
-- and its answer when preparing model history or retrieving an earlier passage.
CREATE VIEW model_history AS
 SELECT m.* FROM messages m
 WHERE NOT EXISTS (SELECT 1 FROM memories k
   WHERE k.message=CASE WHEN m.role='user' THEN m.id ELSE json_extract(m.details,'$.reply_to') END
   AND k.automatic=1);
