CREATE TABLE IF NOT EXISTS study_books(
 note INTEGER PRIMARY KEY, source_key TEXT NOT NULL,
 a TEXT NOT NULL, b TEXT NOT NULL, a_pages INTEGER NOT NULL,b_pages INTEGER NOT NULL,
 questions TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS study_materials(
 note INTEGER NOT NULL, asset INTEGER NOT NULL, digest TEXT NOT NULL,
 PRIMARY KEY(note,asset)) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS study_source ON study_materials(asset,note);
CREATE TABLE IF NOT EXISTS study_actions(
 note INTEGER NOT NULL, revision INTEGER NOT NULL, action TEXT NOT NULL,
 choice INTEGER NOT NULL, time_ms INTEGER NOT NULL, device TEXT NOT NULL,
 PRIMARY KEY(note,revision)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS study_seen(token TEXT PRIMARY KEY) WITHOUT ROWID;
CREATE TRIGGER IF NOT EXISTS study_remove_source AFTER DELETE ON assets BEGIN
 DELETE FROM route_notes WHERE id IN(SELECT note FROM study_materials WHERE asset=old.id);
END;
CREATE TRIGGER IF NOT EXISTS study_remove_guide AFTER DELETE ON route_notes BEGIN
 DELETE FROM study_actions WHERE note=old.id;
 DELETE FROM study_materials WHERE note=old.id;
 DELETE FROM study_books WHERE note=old.id;
END;
