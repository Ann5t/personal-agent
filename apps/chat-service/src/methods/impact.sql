-- Only actual uses can initiate a retrospective. A hint, a read, a
-- hypothetical example or a later change in circumstances cannot.
CREATE VIEW method_consumers AS
 SELECT u.note,u.turn,u.decision,u.effect,n.project AS destination,0 AS borrowed,u.turn AS request
 FROM method_turns u JOIN route_notes n ON n.id=u.note
 WHERE u.opened IS NOT NULL AND u.applied IS NOT NULL AND u.skipped IS NULL
 UNION ALL
 SELECT note,answer,decision,effect,destination,1,asked FROM method_questions
 WHERE mode IN ('yes','one') AND answer IS NOT NULL AND applied IS NOT NULL;

-- There is only one outstanding request per version. A newer signal supersedes
-- earlier plans, including completed negative scans, without editing history.
CREATE TABLE method_watch(note INTEGER PRIMARY KEY, change INTEGER NOT NULL DEFAULT 1,
    cursor INTEGER NOT NULL DEFAULT 0, done INTEGER NOT NULL DEFAULT 0, trigger_turn INTEGER NOT NULL);
CREATE TABLE method_impact(
 id INTEGER PRIMARY KEY AUTOINCREMENT,note INTEGER NOT NULL,turn INTEGER NOT NULL,
 issue TEXT NOT NULL,output INTEGER NOT NULL,kind TEXT NOT NULL,detail TEXT NOT NULL,
 linked INTEGER,created INTEGER NOT NULL DEFAULT(unixepoch()),UNIQUE(note,turn,issue));
CREATE INDEX method_impact_output ON method_impact(output);
CREATE INDEX method_impact_subject ON method_impact(turn);
CREATE INDEX method_impact_link ON method_impact(linked);
CREATE TABLE method_mistakes(
 note INTEGER, issue TEXT, output INTEGER NOT NULL, PRIMARY KEY(note,issue)) WITHOUT ROWID;

CREATE TRIGGER method_check_use AFTER UPDATE OF state ON turns
 WHEN NEW.state='complete' AND OLD.state='running' BEGIN
 INSERT INTO method_watch(note,trigger_turn)
 SELECT c.note,NEW.seq FROM method_consumers c WHERE c.turn=NEW.seq
 ON CONFLICT(note) DO UPDATE SET change=change+1,done=0,trigger_turn=NEW.seq;
END;
CREATE TRIGGER method_check_hint AFTER INSERT ON method_reviews
 WHEN NEW.feedback IN ('wrong','failed') BEGIN
 UPDATE method_watch SET change=change+1,cursor=0,done=0,trigger_turn=NEW.turn WHERE note=NEW.note;
END;
CREATE TRIGGER method_check_comparison AFTER INSERT ON method_exams WHEN NEW.errors>0 BEGIN
 UPDATE method_watch SET change=change+1,cursor=0,done=0 WHERE note=NEW.note;
END;
CREATE TRIGGER method_check_correction AFTER INSERT ON history_reviews WHEN NEW.correction>0 BEGIN
 UPDATE method_watch SET change=change+1,cursor=0,done=0,
 trigger_turn=(SELECT turn FROM history_events WHERE id=NEW.correction)
 WHERE note IN (
   SELECT n.id FROM history_events h JOIN route_notes n ON n.turn=h.turn WHERE h.id=NEW.node
   UNION SELECT c.note FROM history_events h JOIN method_consumers c ON h.turn IN (c.turn,c.request) WHERE h.id=NEW.node);
END;

CREATE TRIGGER method_impact_wake AFTER UPDATE OF change ON method_watch BEGIN
 UPDATE follows SET revision=revision+1 WHERE allowed AND project IN (
    SELECT n.project FROM route_notes n JOIN turns a ON a.seq=NEW.trigger_turn
    JOIN rooms ar ON ar.id=a.room AND ar.folder IN ('inbox','archive')
    WHERE n.id=NEW.note AND n.room NOT IN(SELECT room FROM local_context)
    AND a.room NOT IN(SELECT room FROM local_context)
    AND (ar.project=n.project OR ((SELECT enabled FROM exploration_recall)
      AND EXISTS(SELECT 1 FROM follows f WHERE f.project=ar.project AND f.allowed))));
END;
CREATE TRIGGER method_impact_first AFTER INSERT ON method_watch BEGIN
 UPDATE method_watch SET change=change WHERE note=NEW.note;
END;

CREATE VIEW method_reviewable AS
 SELECT m.note,m.family,m.version,m.fingerprint,m.body,w.change,w.cursor,w.trigger_turn,
        n.project,n.room,n.turn,n.created
 FROM method_watch w JOIN method_defs m ON m.note=w.note JOIN route_notes n ON n.id=m.note
 JOIN follows f ON f.project=n.project AND f.allowed
 JOIN history_turns t ON t.seq=n.turn AND t.room=n.room AND t.origin=n.project AND t.project=n.project
 WHERE NOT w.done AND NOT t.stale AND t.state='complete'
 AND NOT EXISTS(SELECT 1 FROM local_context WHERE room=n.room)
 AND NOT EXISTS(SELECT 1 FROM project_folders WHERE room=n.room)
 AND NOT EXISTS(SELECT 1 FROM method_reviews v WHERE v.note=m.note AND v.feedback='pause'
   AND NOT EXISTS(SELECT 1 FROM method_reviews r WHERE r.note=v.note AND r.revision>v.revision AND r.feedback IN ('trial','broaden','restore')))
 AND NOT EXISTS(SELECT 1 FROM change_steps WHERE turn=n.turn AND stale);

CREATE VIEW method_visible_uses AS
 SELECT c.*,h.room,n.project AS origin FROM method_consumers c
 JOIN route_notes n ON c.note=n.id
 JOIN history_turns h ON h.seq=c.turn AND h.origin=c.destination AND h.project=c.destination
 JOIN history_turns req ON req.seq=c.request AND req.room=h.room AND req.origin=c.destination AND req.project=c.destination
 JOIN follows f ON f.project=c.destination AND f.allowed
 WHERE h.state='complete' AND NOT h.stale AND h.finding IS NOT 1 AND NOT h.result
 AND req.state='complete' AND NOT req.stale AND req.finding IS NOT 1 AND NOT req.result
 AND NOT EXISTS(SELECT 1 FROM local_context WHERE room=h.room)
 AND NOT EXISTS(SELECT 1 FROM project_folders WHERE room=h.room)
 AND NOT EXISTS(SELECT 1 FROM discoveries WHERE room=h.room)
 AND NOT EXISTS(SELECT 1 FROM change_steps WHERE turn IN (c.turn,c.request) AND stale)
 AND NOT EXISTS(SELECT 1 FROM unavailable_senders s WHERE s.turn IN (c.turn,c.request))
 AND ((NOT c.borrowed AND n.project=c.destination) OR
      (c.borrowed AND (SELECT enabled FROM exploration_recall)
       AND EXISTS(SELECT 1 FROM method_questions q JOIN method_reviews v
         ON v.note=q.note AND v.revision=q.stamp AND v.feedback='suggest_other'
         JOIN devices d ON d.id=v.device AND NOT d.revoked
         WHERE q.answer=c.turn AND NOT EXISTS(SELECT 1 FROM method_reviews x WHERE x.note=c.note AND x.feedback='unshare' AND x.revision>q.stamp))));
CREATE TRIGGER method_impact_retire AFTER DELETE ON method_defs BEGIN
 INSERT OR IGNORE INTO stale_personal SELECT DISTINCT output FROM method_impact WHERE note=OLD.note;
 DELETE FROM method_watch WHERE note=OLD.note;
 DELETE FROM method_impact WHERE note=OLD.note;
 DELETE FROM method_mistakes WHERE note=OLD.note;
END;
CREATE TRIGGER method_impact_forget AFTER DELETE ON turns BEGIN
 DELETE FROM method_impact WHERE output=OLD.seq OR turn=OLD.seq OR linked=OLD.seq;
END;
CREATE TRIGGER method_impact_changes AFTER DELETE ON method_impact BEGIN
 DELETE FROM change_stream WHERE kind='method_error' AND ref=OLD.id;
END;
CREATE TRIGGER method_impact_stale AFTER INSERT ON stale_personal BEGIN
 DELETE FROM method_impact WHERE output=NEW.turn OR turn=NEW.turn OR linked=NEW.turn;
END;
