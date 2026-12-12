-- The prepared context never changes after the user sends. It is dropped
-- when the answer is final. Old callers continue to see an ordinary message.
CREATE TABLE goals (
    message TEXT PRIMARY KEY REFERENCES messages(id),
    prepared TEXT,
    data TEXT NOT NULL
);
CREATE INDEX live_goals ON goals(message) WHERE prepared IS NOT NULL;
