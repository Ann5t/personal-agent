-- Queue pointers, never a second copy of a private message. An idle tick
-- drains new, completed turns once, with no language model call for ranking.
CREATE INDEX watched_projects ON work_items(project,id) WHERE watching=1;
CREATE TABLE work_signals(turn INTEGER PRIMARY KEY);
CREATE TRIGGER signal_project AFTER UPDATE OF state ON turns
 WHEN OLD.state='running' AND NEW.state='complete' AND NEW.prompt!='' BEGIN
 INSERT OR IGNORE INTO work_signals
  SELECT NEW.seq FROM rooms r JOIN follows f ON r.project=f.project AND f.allowed
  WHERE r.id=NEW.room AND r.folder='inbox'
    AND NOT EXISTS(SELECT 1 FROM local_context WHERE room=r.id)
    AND NOT EXISTS(SELECT 1 FROM discoveries WHERE room=r.id)
    AND EXISTS(SELECT 1 FROM work_items w WHERE w.watching=1 AND w.project=r.project);
END;
CREATE TABLE work_clues(
 item INTEGER,turn INTEGER,signature TEXT NOT NULL,used INTEGER NOT NULL DEFAULT 0,
 PRIMARY KEY(item,turn),UNIQUE(item,signature)) WITHOUT ROWID;
CREATE INDEX work_from_clue ON work_clues(turn,item);
CREATE VIEW live_work_clues AS
 SELECT c.item,c.turn,c.used FROM work_clues c JOIN work_items w ON w.id=c.item
 JOIN turns t ON t.seq=c.turn AND t.state='complete' AND t.room!=w.room
 JOIN rooms r ON r.id=t.room AND r.folder='inbox' AND r.project=w.project
 WHERE NOT EXISTS(SELECT 1 FROM local_context WHERE room=t.room)
 AND NOT EXISTS(SELECT 1 FROM stale_personal WHERE turn=t.seq)
 AND NOT EXISTS(SELECT 1 FROM work_blocked WHERE turn=t.seq);
CREATE VIEW fresh_work_clues AS SELECT item,turn FROM live_work_clues WHERE used=0;
CREATE TRIGGER release_clues AFTER DELETE ON work_items BEGIN
 DELETE FROM work_clues WHERE item=OLD.id;
END;
CREATE TRIGGER forget_clues AFTER DELETE ON turns BEGIN
 DELETE FROM work_signals WHERE turn=OLD.seq;
 DELETE FROM work_clues WHERE turn=OLD.seq;
END;
CREATE TRIGGER close_clues AFTER UPDATE OF allowed ON follows WHEN NEW.allowed=0 BEGIN
 DELETE FROM work_signals WHERE turn IN (SELECT seq FROM turns t JOIN rooms r ON t.room=r.id WHERE r.project=NEW.project);
 DELETE FROM work_clues WHERE item IN (SELECT id FROM work_items WHERE project=NEW.project);
END;
CREATE TRIGGER withdraw_clue BEFORE DELETE ON work_clues BEGIN
 UPDATE work_steps SET state='interrupted',reason='补充资料的范围已变',ended=unixepoch()
 WHERE item=OLD.item AND ended IS NULL AND id IN
  (SELECT step FROM work_supplements WHERE turn=OLD.turn AND external=1);
END;
CREATE TRIGGER relocate_clues AFTER UPDATE OF folder,project ON rooms
 WHEN NEW.folder!=OLD.folder OR NEW.project!=OLD.project BEGIN
 DELETE FROM work_signals WHERE turn IN (SELECT seq FROM turns WHERE room=OLD.id);
 DELETE FROM work_clues WHERE turn IN (SELECT seq FROM turns WHERE room=OLD.id);
END;
