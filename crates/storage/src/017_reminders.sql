CREATE TABLE reminders (
    id TEXT PRIMARY KEY,
    anchor TEXT NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    fingerprint TEXT NOT NULL,
    due INTEGER NOT NULL,
    active INTEGER NOT NULL,
    data TEXT NOT NULL
);
CREATE INDEX reminders_due ON reminders(active,due);
CREATE INDEX reminders_origin ON reminders(anchor);
-- Scheduling receipts are local UI records. Do not send them to a provider
-- as chat context or let a new question refer to them implicitly.
DROP VIEW model_history;
CREATE VIEW model_history AS
 SELECT m.* FROM messages m WHERE coalesce(json_extract(m.details,'$.local_note'),0)=0
 AND NOT EXISTS (SELECT 1 FROM memories k
   WHERE k.message=CASE WHEN m.role='user' THEN m.id ELSE json_extract(m.details,'$.reply_to') END
   AND k.automatic=1);
