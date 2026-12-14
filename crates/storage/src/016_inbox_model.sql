-- The text itself stays in messages. Re-validate the source before both model
-- and search calls. Reservations count through errors, restarts and opt-outs.
CREATE TABLE topic_batches (
    id TEXT PRIMARY KEY,
    started INTEGER NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('pending','complete','failed','discarded'))
);
CREATE INDEX topic_usage ON topic_batches(started);
CREATE TABLE topic_review (
    anchor TEXT PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
    batch TEXT NOT NULL REFERENCES topic_batches(id) ON DELETE CASCADE
);
CREATE TABLE topic_proposals (
    anchor TEXT NOT NULL REFERENCES topic_review(anchor) ON DELETE CASCADE,
    term TEXT NOT NULL,
    PRIMARY KEY(anchor,term)
) WITHOUT ROWID;
CREATE VIEW follow_topics AS
    SELECT anchor,term FROM inbox_interests
    UNION SELECT anchor,term FROM topic_proposals;
CREATE INDEX completed_responses ON messages(space,json_extract(details,'$.choice.service'),json_extract(details,'$.reply_to'))
 WHERE role='assistant' AND phase='complete';
