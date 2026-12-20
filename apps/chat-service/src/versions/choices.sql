-- Only an explicit choice in a particular chat narrows its project catalog.
CREATE TABLE IF NOT EXISTS material_pins(
 room INTEGER NOT NULL, project INTEGER NOT NULL, family BLOB NOT NULL, asset INTEGER NOT NULL,
 PRIMARY KEY(room,asset), UNIQUE(room,family)) WITHOUT ROWID;
CREATE TRIGGER IF NOT EXISTS forget_pin_room AFTER DELETE ON rooms BEGIN
 DELETE FROM material_pins WHERE room=OLD.id;
END;
CREATE TRIGGER IF NOT EXISTS move_pin_room AFTER UPDATE OF project ON rooms
 WHEN OLD.project!=NEW.project BEGIN
 DELETE FROM material_pins WHERE room=OLD.id;
END;

-- Dismissals are scoped to content in this project, not the filename or device.
CREATE TABLE IF NOT EXISTS material_choices(
 revision INTEGER PRIMARY KEY AUTOINCREMENT, project INTEGER NOT NULL,
 digest TEXT NOT NULL, muted INTEGER NOT NULL, UNIQUE(project,digest));
CREATE TRIGGER IF NOT EXISTS drop_material_choices AFTER DELETE ON projects BEGIN
 DELETE FROM material_choices WHERE project=OLD.id;
END;
CREATE INDEX IF NOT EXISTS material_read_by ON material_spans(asset,turn);
CREATE VIEW IF NOT EXISTS read_attachments AS
 SELECT a.project,a.room,a.id,a.name,u.digest,coalesce(g.stamp,0) AS stamp,
 coalesce(g.selected,0) AS selected,coalesce(d.revision,0) AS revision,coalesce(d.muted,0) AS muted,
 (SELECT count(DISTINCT m.turn) FROM material_spans m JOIN turns t ON t.seq=m.turn
   WHERE m.asset=a.id AND t.room=a.room AND t.state='complete'
    AND NOT EXISTS(SELECT 1 FROM stale_personal WHERE turn=m.turn)) AS readings
 FROM assets a JOIN uploads u ON u.asset=a.id JOIN rooms r ON r.id=a.room AND r.project=a.project
 JOIN turns origin ON origin.room=r.id AND origin.seq=a.turn
 LEFT JOIN version_groups g ON a.project=g.project AND a.name=g.name
 LEFT JOIN material_choices d ON d.project=a.project AND d.digest=u.digest
 WHERE a.project>0 AND a.room>0 AND r.folder='inbox' AND origin.state!='running'
 AND a.kind IN ('text','original')
 AND NOT EXISTS(SELECT 1 FROM uploads other JOIN assets b ON b.id=other.asset
   WHERE other.digest=u.digest AND b.project=a.project AND b.room IS NULL AND b.kind!='loading');
