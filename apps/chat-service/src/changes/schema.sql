-- The order in this log is the order of effect, not the order of prompts.
-- Each entry points at its single owner. No private text is copied.
CREATE TABLE IF NOT EXISTS change_stream(
  event INTEGER PRIMARY KEY AUTOINCREMENT, project INTEGER NOT NULL,
  room INTEGER NOT NULL, source INTEGER NOT NULL, kind TEXT NOT NULL,
  ref INTEGER NOT NULL DEFAULT 0, created INTEGER NOT NULL DEFAULT (unixepoch()));
CREATE INDEX IF NOT EXISTS changes_by_time ON change_stream(project,event);
CREATE INDEX IF NOT EXISTS changes_by_turn ON change_stream(source,kind);
CREATE INDEX IF NOT EXISTS changes_by_ref ON change_stream(kind,ref);
CREATE INDEX IF NOT EXISTS changes_running ON turns(seq) WHERE state='running';
CREATE TABLE IF NOT EXISTS local_context(room INTEGER PRIMARY KEY);
CREATE TABLE IF NOT EXISTS change_steps(
  turn INTEGER PRIMARY KEY, project INTEGER NOT NULL, room INTEGER NOT NULL,
  opened INTEGER NOT NULL, checked INTEGER NOT NULL, seen INTEGER NOT NULL,
  isolated INTEGER NOT NULL DEFAULT 0, closed INTEGER, stale INTEGER NOT NULL DEFAULT 0,
  late INTEGER NOT NULL DEFAULT 0);
CREATE INDEX IF NOT EXISTS changes_by_room ON change_steps(room,turn);
CREATE TABLE IF NOT EXISTS change_inputs(
  turn INTEGER NOT NULL, kind TEXT NOT NULL, source INTEGER NOT NULL,
  at_revision INTEGER NOT NULL, PRIMARY KEY(turn,kind,source)) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS changes_using ON change_inputs(kind,source,turn);
-- An alert never grants the right to execute. Dismissal is specific to
-- one source change and one consumer, including when a later edit arrives.
CREATE TABLE IF NOT EXISTS change_alerts(
  turn INTEGER NOT NULL, event INTEGER NOT NULL, level TEXT NOT NULL,
  dismissed INTEGER NOT NULL DEFAULT 0, noted INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY(turn,event)) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS changes_affected ON change_alerts(event,turn);
CREATE VIEW IF NOT EXISTS change_holds AS SELECT a.turn,a.event,a.level,a.noted FROM change_alerts a
 WHERE a.dismissed=0 AND a.level IN ('hold','revised','input','question','uncertain');
CREATE TABLE IF NOT EXISTS change_stamps(room INTEGER PRIMARY KEY, token TEXT NOT NULL);
CREATE TRIGGER IF NOT EXISTS changes_attention AFTER INSERT ON change_alerts WHEN NEW.level!='uncertain' BEGIN
 INSERT INTO change_stamps SELECT room,hex(randomblob(16)) FROM change_steps WHERE turn=NEW.turn
 ON CONFLICT(room) DO UPDATE SET token=excluded.token;
END;
CREATE TRIGGER IF NOT EXISTS changes_clear AFTER DELETE ON change_alerts WHEN OLD.level!='uncertain' BEGIN
 INSERT INTO change_stamps SELECT room,hex(randomblob(16)) FROM change_steps WHERE turn=OLD.turn
 ON CONFLICT(room) DO UPDATE SET token=excluded.token;
END;
CREATE TRIGGER IF NOT EXISTS changes_checked AFTER UPDATE ON change_alerts BEGIN
 INSERT INTO change_stamps SELECT room,hex(randomblob(16)) FROM change_steps WHERE turn=NEW.turn
 ON CONFLICT(room) DO UPDATE SET token=excluded.token;
END;
CREATE TRIGGER IF NOT EXISTS changes_returned AFTER UPDATE OF late ON change_steps WHEN NEW.late!=OLD.late BEGIN
 INSERT INTO change_stamps VALUES(NEW.room,hex(randomblob(16)))
 ON CONFLICT(room) DO UPDATE SET token=excluded.token;
END;
CREATE VIEW IF NOT EXISTS changes_latest AS
 SELECT coalesce((SELECT seq FROM sqlite_sequence WHERE name='change_stream'),0) AS revision;
DROP VIEW IF EXISTS change_targets;
CREATE VIEW change_targets AS
 SELECT seq AS turn FROM turns WHERE state='running'
 UNION SELECT turn FROM experiments WHERE state IN ('proposal','queued','running','paused') AND turn>0
 UNION SELECT source FROM work_items w WHERE EXISTS(SELECT 1 FROM work_steps s
   WHERE s.item=w.id AND s.state IN ('queued','running','waiting'))
 UNION SELECT basis FROM work_steps WHERE ended IS NULL AND basis IS NOT NULL;
CREATE TRIGGER IF NOT EXISTS changes_new_turn AFTER INSERT ON turns WHEN NEW.state='running' BEGIN
 INSERT INTO change_stream(project,room,source,kind)
   SELECT project,id,NEW.seq,'message' FROM rooms WHERE id=NEW.room AND NEW.prompt!='';
 INSERT INTO change_steps(turn,project,room,opened,checked,seen,isolated)
   SELECT NEW.seq,r.project,r.id,c.revision,c.revision,c.revision,
     EXISTS(SELECT 1 FROM local_context WHERE room=r.id)
   FROM rooms r,changes_latest c WHERE r.id=NEW.room;
END;
CREATE TRIGGER IF NOT EXISTS changes_guided AFTER UPDATE OF prompt ON turns
  WHEN NEW.prompt!=OLD.prompt AND NEW.state='running' BEGIN
 INSERT INTO change_stream(project,room,source,kind)
   SELECT project,id,NEW.seq,'message' FROM rooms WHERE id=NEW.room;
END;
CREATE TRIGGER IF NOT EXISTS changes_close AFTER UPDATE OF state ON turns
  WHEN NEW.state!='running' AND OLD.state='running' BEGIN
 UPDATE change_steps SET closed=(SELECT revision FROM changes_latest) WHERE turn=NEW.seq;
 INSERT INTO change_stream(project,room,source,kind)
  SELECT project,id,NEW.seq,'answer' FROM rooms WHERE id=NEW.room AND NEW.state='complete' AND NEW.reply!='';
END;
CREATE TRIGGER IF NOT EXISTS changes_review AFTER INSERT ON history_reviews BEGIN
 INSERT INTO change_stream(project,room,source,kind,ref)
 SELECT NEW.project,t.room,t.seq,'review',NEW.id FROM history_events n JOIN turns t ON n.turn=t.seq WHERE n.id=NEW.node;
END;
CREATE TRIGGER IF NOT EXISTS changes_selection AFTER INSERT ON version_history BEGIN
 INSERT INTO change_stream(project,room,source,kind,ref) VALUES(NEW.project,0,0,'selection',NEW.asset);
END;
CREATE TRIGGER IF NOT EXISTS changes_wait AFTER INSERT ON waiting BEGIN
 INSERT INTO change_stream(project,room,source,kind,ref)
 SELECT project,id,0,'queued',NEW.id FROM rooms WHERE id=NEW.room;
END;
CREATE TRIGGER IF NOT EXISTS changes_requeue AFTER UPDATE OF body ON waiting BEGIN
 DELETE FROM change_stream WHERE kind='queued' AND ref=OLD.id;
 INSERT INTO change_stream(project,room,source,kind,ref)
 SELECT project,id,0,'queued',NEW.id FROM rooms WHERE id=NEW.room;
END;
CREATE TRIGGER IF NOT EXISTS changes_dequeue AFTER DELETE ON waiting BEGIN
 DELETE FROM change_stream WHERE kind='queued' AND ref=OLD.id;
END;
CREATE TRIGGER IF NOT EXISTS changes_drop_event AFTER DELETE ON change_stream BEGIN
 DELETE FROM change_alerts WHERE event=OLD.event;
END;
CREATE TRIGGER IF NOT EXISTS changes_read AFTER INSERT ON prior_reads BEGIN
 INSERT INTO change_inputs SELECT NEW.turn,'turn',NEW.source,revision FROM changes_latest WHERE 1
 ON CONFLICT DO NOTHING;
END;
CREATE TRIGGER IF NOT EXISTS changes_context AFTER INSERT ON context_links BEGIN
 INSERT INTO change_inputs SELECT NEW.turn,'turn',NEW.source,revision FROM changes_latest WHERE 1
 ON CONFLICT DO NOTHING;
END;
CREATE TRIGGER IF NOT EXISTS changes_file AFTER INSERT ON material_spans BEGIN
 INSERT INTO change_inputs SELECT NEW.turn,'asset',NEW.asset,revision FROM changes_latest WHERE 1
 ON CONFLICT DO NOTHING;
END;
CREATE TRIGGER IF NOT EXISTS changes_hidden AFTER INSERT ON stale_personal BEGIN
 UPDATE change_steps SET stale=1 WHERE turn=NEW.turn;
END;
CREATE TRIGGER IF NOT EXISTS changes_drop_file AFTER DELETE ON assets BEGIN
 DELETE FROM change_inputs WHERE kind='asset' AND source=OLD.id;
 DELETE FROM change_stream WHERE kind='selection' AND ref=OLD.id;
END;
CREATE TRIGGER IF NOT EXISTS changes_drop_turn AFTER DELETE ON turns BEGIN
 DELETE FROM change_stream WHERE source=OLD.seq;
 DELETE FROM change_steps WHERE turn=OLD.seq;
 DELETE FROM change_alerts WHERE turn=OLD.seq;
 DELETE FROM change_inputs WHERE turn=OLD.seq OR (kind='turn' AND source=OLD.seq);
END;
CREATE TRIGGER IF NOT EXISTS changes_drop_room AFTER DELETE ON rooms BEGIN
 DELETE FROM local_context WHERE room=OLD.id;
 DELETE FROM change_stamps WHERE room=OLD.id;
 DELETE FROM change_stream WHERE room=OLD.id;
END;
CREATE TRIGGER IF NOT EXISTS changes_unreview AFTER DELETE ON history_reviews BEGIN
 DELETE FROM change_stream WHERE kind='review' AND ref=OLD.id;
END;
-- A manual assignment can concern an older finding without a chat model turn.
DROP TRIGGER IF EXISTS changes_work;
CREATE TRIGGER changes_work AFTER INSERT ON work_steps BEGIN
 INSERT INTO change_steps(turn,project,room,opened,checked,seen)
  SELECT w.source,r.project,r.id,c.revision,c.revision,c.revision FROM work_items w
  JOIN rooms r ON r.id=w.room,changes_latest c WHERE w.id=NEW.item
  ON CONFLICT DO NOTHING;
 INSERT INTO change_steps(turn,project,room,opened,checked,seen)
  SELECT t.seq,r.project,r.id,c.revision,c.revision,c.revision
  FROM turns t JOIN rooms r ON r.id=t.room,changes_latest c WHERE t.seq=NEW.basis
  ON CONFLICT DO NOTHING;
END;
-- Older packages had no change cursor. Rebuild from the current scope,
-- without inventing decisions, dates or grants.
INSERT INTO change_steps(turn,project,room,opened,checked,seen)
 SELECT t.seq,r.project,r.id,c.revision,c.revision,c.revision FROM change_targets a
 JOIN turns t ON t.seq=a.turn JOIN rooms r ON r.id=t.room,changes_latest c
 WHERE NOT EXISTS(SELECT 1 FROM change_steps q WHERE q.turn=t.seq)
 ON CONFLICT DO NOTHING;
-- A withdrawal can predate both the trigger and the step it invalidates.
UPDATE change_steps SET stale=1 WHERE stale=0 AND turn IN (SELECT turn FROM stale_personal);
-- Older readers logged passages even when the experiment had no file inputs.
-- Register surviving pairs now without replacing a known first-read revision.
INSERT INTO change_inputs(turn,kind,source,at_revision)
 SELECT s.turn,'asset',s.asset,c.revision FROM (SELECT DISTINCT turn,asset FROM material_spans) s
 JOIN turns t ON t.seq=s.turn JOIN assets a ON a.id=s.asset,changes_latest c
 WHERE 1 ON CONFLICT DO NOTHING;
