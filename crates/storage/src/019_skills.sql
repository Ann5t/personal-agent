-- Only user-installed, inert instructions. Turning discovery on requires an explicit action.
CREATE TABLE skills(
    id TEXT PRIMARY KEY,
    space TEXT REFERENCES spaces(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK(revision > 0),
    automatic BOOLEAN NOT NULL,
    description TEXT NOT NULL,
    body TEXT NOT NULL,
    resources TEXT NOT NULL
);
CREATE UNIQUE INDEX skill_names ON skills(coalesce(space,''),name);
