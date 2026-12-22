-- Pointers only. Matching a conversation is not a work assignment.
CREATE TABLE exam_topics(turn INTEGER PRIMARY KEY,room INTEGER NOT NULL,project INTEGER NOT NULL);
CREATE INDEX exam_rooms ON exam_topics(room,turn);
CREATE INDEX exam_project ON exam_topics(project,turn);
CREATE TABLE paper_notices(
 id INTEGER PRIMARY KEY AUTOINCREMENT,project INTEGER NOT NULL,turn INTEGER NOT NULL,
 asset INTEGER NOT NULL,part INTEGER NOT NULL,UNIQUE(turn,asset));
CREATE INDEX exam_source ON paper_notices(project,id);
CREATE INDEX exam_file ON paper_notices(asset);
CREATE TABLE exam_refresh(room INTEGER PRIMARY KEY);

CREATE TRIGGER exam_prompts AFTER UPDATE OF state ON turns
 WHEN OLD.state='running' AND NEW.state='complete' AND EXISTS(SELECT 1 FROM turn_senders WHERE turn=NEW.seq)
 AND (instr(NEW.prompt,'考') OR instr(NEW.prompt,'开卷') OR instr(lower(NEW.prompt),'a4') OR instr(NEW.prompt,'Ａ４')) BEGIN
 INSERT OR IGNORE INTO exam_topics SELECT NEW.seq,r.id,r.project FROM rooms r WHERE r.id=NEW.room
 AND (instr(NEW.prompt,'考试') OR instr(NEW.prompt,'考场') OR instr(NEW.prompt,'开卷') OR instr(NEW.prompt,'期末考'));
 INSERT OR IGNORE INTO paper_notices(project,turn,asset,part)
 SELECT r.project,NEW.seq,0,1 FROM rooms r WHERE r.id=NEW.room
 AND (instr(lower(NEW.prompt),'a4') OR instr(NEW.prompt,'Ａ４') OR instr(NEW.prompt,'张纸'));
END;
CREATE TRIGGER exam_material AFTER INSERT ON document_ready WHEN EXISTS(
 SELECT 1 FROM exam_topics WHERE project=(SELECT project FROM assets WHERE id=NEW.asset)) BEGIN
 INSERT OR IGNORE INTO paper_notices(project,turn,asset,part)
 SELECT a.project,coalesce(a.turn,0),a.id,p.part FROM passages p JOIN assets a ON a.id=p.asset
 WHERE p.asset=NEW.asset AND (instr(p.folded,'a4') OR instr(p.folded,'ａ４') OR instr(p.body,'张纸'))
 ORDER BY p.part LIMIT 1;
END;
CREATE TRIGGER exam_added AFTER INSERT ON paper_notices BEGIN
 INSERT OR IGNORE INTO exam_refresh SELECT room FROM exam_topics WHERE project=NEW.project;
END;
CREATE TRIGGER exam_gone AFTER DELETE ON paper_notices BEGIN
 INSERT OR IGNORE INTO exam_refresh SELECT room FROM exam_topics WHERE project=OLD.project;
END;
CREATE TRIGGER exam_unlink AFTER DELETE ON turns BEGIN
 DELETE FROM exam_topics WHERE turn=OLD.seq;
 DELETE FROM paper_notices WHERE turn=OLD.seq;
END;
CREATE TRIGGER exam_remove AFTER DELETE ON assets BEGIN
 DELETE FROM paper_notices WHERE asset=OLD.id;
END;
CREATE TRIGGER exam_lock AFTER INSERT ON local_context BEGIN
 INSERT OR IGNORE INTO exam_refresh SELECT room FROM exam_topics WHERE project=(SELECT project FROM rooms WHERE id=NEW.room);
END;
CREATE TRIGGER exam_revoke AFTER UPDATE OF revoked ON devices WHEN NEW.revoked BEGIN
 DELETE FROM paper_notices WHERE turn IN(SELECT turn FROM turn_senders WHERE device=NEW.id);
END;
CREATE VIEW exam_messages AS
 SELECT h.seq,h.room,h.project,t.prompt FROM history_turns h JOIN turns t ON t.seq=h.seq
 JOIN turn_senders s ON s.turn=h.seq JOIN devices d ON d.id=s.device AND NOT d.revoked
 WHERE NOT h.stale AND h.state='complete' AND h.origin=h.project AND NOT h.result AND h.finding IS NOT 1
 AND h.room NOT IN(SELECT room FROM local_context) AND h.room NOT IN(SELECT room FROM project_folders)
 AND NOT EXISTS(SELECT 1 FROM history_events e JOIN history_reviews v ON v.node=e.id
  WHERE e.kind='user' AND e.turn=h.seq AND (v.split OR v.correction!=0)
   AND v.id=(SELECT max(id) FROM history_reviews WHERE node=e.id));
