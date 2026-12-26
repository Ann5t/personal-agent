-- The order in this log is the order of effect, not the order of prompts.
-- Each entry points at its single owner. No private text is copied.
CREATE TABLE change_stream(
  event INTEGER PRIMARY KEY AUTOINCREMENT, project INTEGER NOT NULL,
  room INTEGER NOT NULL, source INTEGER NOT NULL, kind TEXT NOT NULL,
  ref INTEGER NOT NULL DEFAULT 0, created INTEGER NOT NULL DEFAULT (unixepoch()));
CREATE INDEX changes_by_time ON change_stream(project,event);
CREATE INDEX changes_by_turn ON change_stream(source,kind);
CREATE INDEX changes_by_ref ON change_stream(kind,ref);
CREATE INDEX changes_running ON turns(seq) WHERE state='running';
CREATE TABLE local_context(room INTEGER PRIMARY KEY);
CREATE TRIGGER isolate_clues AFTER INSERT ON local_context BEGIN
 DELETE FROM work_signals WHERE turn IN (SELECT seq FROM turns WHERE room=NEW.room);
 DELETE FROM work_clues WHERE turn IN (SELECT seq FROM turns WHERE room=NEW.room);
END;
CREATE TABLE change_steps(
  turn INTEGER PRIMARY KEY, project INTEGER NOT NULL, room INTEGER NOT NULL,
  opened INTEGER NOT NULL, checked INTEGER NOT NULL, seen INTEGER NOT NULL,
  isolated INTEGER NOT NULL DEFAULT 0, closed INTEGER, stale INTEGER NOT NULL DEFAULT 0,
  late INTEGER NOT NULL DEFAULT 0);
CREATE INDEX changes_by_room ON change_steps(room,turn);
CREATE TABLE change_inputs(
  turn INTEGER NOT NULL, kind TEXT NOT NULL, source INTEGER NOT NULL,
  at_revision INTEGER NOT NULL, PRIMARY KEY(turn,kind,source)) WITHOUT ROWID;
CREATE INDEX changes_using ON change_inputs(kind,source,turn);
-- An alert never grants the right to execute. Dismissal is specific to
-- one source change and one consumer, including when a later edit arrives.
CREATE TABLE change_alerts(
  turn INTEGER NOT NULL, event INTEGER NOT NULL, level TEXT NOT NULL,
  dismissed INTEGER NOT NULL DEFAULT 0, noted INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY(turn,event)) WITHOUT ROWID;
CREATE INDEX changes_affected ON change_alerts(event,turn);
CREATE VIEW change_holds AS SELECT a.turn,a.event,a.level,a.noted FROM change_alerts a
 WHERE a.dismissed=0 AND a.level IN ('hold','revised','input','question','uncertain');
CREATE VIEW scoped_user_turns AS SELECT h.seq,h.room,h.project,t.prompt,s.device,
 (h.stale OR e.stale) AS stale,e.late
 FROM history_turns h JOIN turns t ON t.seq=h.seq JOIN turn_senders s ON s.turn=t.seq
 JOIN change_steps e ON e.turn=t.seq AND e.project=h.project AND NOT e.isolated
 WHERE NOT EXISTS(SELECT 1 FROM unavailable_senders u WHERE u.turn=t.seq)
  AND h.state='complete' AND h.origin=h.project AND NOT h.result AND h.finding IS NOT 1
 AND NOT EXISTS(SELECT 1 FROM local_context WHERE room=h.room)
 AND NOT EXISTS(SELECT 1 FROM project_folders WHERE room=h.room)
 AND NOT EXISTS(SELECT 1 FROM history_events m JOIN history_reviews v ON m.id=v.node
    WHERE m.turn=h.seq AND m.kind='user' AND (v.split OR v.correction!=0)
      AND v.id=(SELECT max(id) FROM history_reviews WHERE node=m.id));
-- A correction is effective on commit, potentially after the task already
-- checked the initial message. Its exact owner sentence is independently
-- revocable. The answer and all other text in that turn remain unavailable.
CREATE TRIGGER changes_corrected AFTER INSERT ON personal_sources
 WHEN EXISTS(SELECT 1 FROM personal_reads r JOIN personal p ON p.id=r.entry
    JOIN personal n ON n.id=NEW.entry AND n.topic=p.topic AND n.id>p.id
    WHERE r.turn=NEW.source AND p.retired AND n.kind!='hypothesis') BEGIN
 INSERT INTO change_stream(project,room,source,kind,ref)
 SELECT project,room,seq,'correction',NEW.entry FROM scoped_user_turns
 WHERE seq=NEW.source AND stale AND NOT late;
END;
CREATE TRIGGER changes_retired AFTER UPDATE OF retired ON personal WHEN NEW.retired BEGIN
 DELETE FROM change_stream WHERE kind='correction' AND ref=NEW.id;
END;
CREATE VIEW current_corrections AS
 SELECT c.event,h.seq,h.room,h.project,a.quote,a.id,a.topic,a.kind
 FROM change_stream c JOIN scoped_user_turns h ON h.seq=c.source AND h.project=c.project
 JOIN available_statements a ON a.source=h.seq AND a.id=c.ref
 WHERE c.kind='correction' AND NOT h.late AND instr(h.prompt,a.quote)>0;
CREATE TABLE change_stamps(room INTEGER PRIMARY KEY, token TEXT NOT NULL);
CREATE TRIGGER changes_attention AFTER INSERT ON change_alerts WHEN NEW.level!='uncertain' BEGIN
 INSERT INTO change_stamps SELECT room,hex(randomblob(16)) FROM change_steps WHERE turn=NEW.turn
 ON CONFLICT(room) DO UPDATE SET token=excluded.token;
END;
CREATE TRIGGER changes_clear AFTER DELETE ON change_alerts WHEN OLD.level!='uncertain' BEGIN
 INSERT INTO change_stamps SELECT room,hex(randomblob(16)) FROM change_steps WHERE turn=OLD.turn
 ON CONFLICT(room) DO UPDATE SET token=excluded.token;
END;
CREATE TRIGGER changes_checked AFTER UPDATE ON change_alerts BEGIN
 INSERT INTO change_stamps SELECT room,hex(randomblob(16)) FROM change_steps WHERE turn=NEW.turn
 ON CONFLICT(room) DO UPDATE SET token=excluded.token;
END;
CREATE TRIGGER changes_returned AFTER UPDATE OF late ON change_steps WHEN NEW.late!=OLD.late BEGIN
 INSERT INTO change_stamps VALUES(NEW.room,hex(randomblob(16)))
 ON CONFLICT(room) DO UPDATE SET token=excluded.token;
END;
-- Inside an INSERT trigger sqlite_sequence can still reflect the previous
-- statement. Include the event just written, even in a multi-row batch.
CREATE VIEW changes_latest AS
 SELECT max(coalesce((SELECT seq FROM sqlite_sequence WHERE name='change_stream'),0),
            coalesce((SELECT max(event) FROM change_stream),0)) AS revision;

CREATE VIEW change_targets AS
 SELECT seq AS turn FROM turns WHERE state='running'
 UNION SELECT turn FROM experiments WHERE state IN ('proposal','queued','running','paused') AND turn>0
 UNION SELECT source FROM work_items w WHERE EXISTS(SELECT 1 FROM work_steps s
   WHERE s.item=w.id AND s.state IN ('queued','running','waiting'))
 UNION SELECT e.turn FROM work_supplements e JOIN work_steps s ON s.id=e.step WHERE s.ended IS NULL
 UNION SELECT basis FROM work_steps WHERE ended IS NULL AND basis IS NOT NULL;
CREATE TRIGGER changes_new_turn AFTER INSERT ON turns WHEN NEW.state='running' BEGIN
 INSERT INTO change_stream(project,room,source,kind)
   SELECT project,id,NEW.seq,'message' FROM rooms WHERE id=NEW.room AND NEW.prompt!='';
 INSERT INTO change_steps(turn,project,room,opened,checked,seen,isolated)
   SELECT NEW.seq,r.project,r.id,c.revision,c.revision,c.revision,
     EXISTS(SELECT 1 FROM local_context WHERE room=r.id)
   FROM rooms r,changes_latest c WHERE r.id=NEW.room;
END;
CREATE TRIGGER changes_guided AFTER UPDATE OF prompt ON turns
  WHEN NEW.prompt!=OLD.prompt AND NEW.state='running' BEGIN
 INSERT INTO change_stream(project,room,source,kind)
   SELECT project,id,NEW.seq,'message' FROM rooms WHERE id=NEW.room;
END;
CREATE TRIGGER changes_close AFTER UPDATE OF state ON turns
  WHEN NEW.state!='running' AND OLD.state='running' BEGIN
 UPDATE change_steps SET closed=(SELECT revision FROM changes_latest) WHERE turn=NEW.seq;
 INSERT INTO change_stream(project,room,source,kind)
  SELECT project,id,NEW.seq,'answer' FROM rooms WHERE id=NEW.room AND NEW.state='complete' AND NEW.reply!='';
END;
CREATE TRIGGER changes_review AFTER INSERT ON history_reviews BEGIN
 INSERT INTO change_stream(project,room,source,kind,ref)
 SELECT NEW.project,t.room,t.seq,'review',NEW.id FROM history_events n JOIN turns t ON n.turn=t.seq WHERE n.id=NEW.node;
END;
CREATE TRIGGER changes_selection AFTER INSERT ON version_history BEGIN
 INSERT INTO change_stream(project,room,source,kind,ref) VALUES(NEW.project,0,0,'selection',NEW.asset);
END;
CREATE TRIGGER changes_wait AFTER INSERT ON waiting BEGIN
 INSERT INTO change_stream(project,room,source,kind,ref)
 SELECT project,id,0,'queued',NEW.id FROM rooms WHERE id=NEW.room;
END;
CREATE TRIGGER changes_requeue AFTER UPDATE OF body ON waiting BEGIN
 DELETE FROM change_stream WHERE kind='queued' AND ref=OLD.id;
 INSERT INTO change_stream(project,room,source,kind,ref)
 SELECT project,id,0,'queued',NEW.id FROM rooms WHERE id=NEW.room;
END;
CREATE TRIGGER changes_dequeue AFTER DELETE ON waiting BEGIN
 DELETE FROM change_stream WHERE kind='queued' AND ref=OLD.id;
END;
CREATE TRIGGER changes_drop_event AFTER DELETE ON change_stream BEGIN
 DELETE FROM change_alerts WHERE event=OLD.event;
END;
CREATE TRIGGER changes_read AFTER INSERT ON prior_reads BEGIN
 INSERT INTO change_inputs SELECT NEW.turn,'turn',NEW.source,revision FROM changes_latest WHERE 1
 ON CONFLICT DO NOTHING;
END;
CREATE TRIGGER changes_context AFTER INSERT ON context_links BEGIN
 INSERT INTO change_inputs SELECT NEW.turn,'turn',NEW.source,revision FROM changes_latest WHERE 1
 ON CONFLICT DO NOTHING;
END;
CREATE TRIGGER changes_file AFTER INSERT ON material_spans BEGIN
 INSERT INTO change_inputs SELECT NEW.turn,'asset',NEW.asset,revision FROM changes_latest WHERE 1
 ON CONFLICT DO NOTHING;
END;
CREATE TRIGGER changes_hidden AFTER INSERT ON stale_personal BEGIN
 UPDATE change_steps SET stale=1 WHERE turn=NEW.turn;
END;
CREATE TRIGGER changes_drop_file AFTER DELETE ON assets BEGIN
 DELETE FROM change_inputs WHERE kind='asset' AND source=OLD.id;
 DELETE FROM change_stream WHERE kind='selection' AND ref=OLD.id;
END;
CREATE TRIGGER changes_drop_turn AFTER DELETE ON turns BEGIN
 DELETE FROM change_stream WHERE source=OLD.seq;
 DELETE FROM change_steps WHERE turn=OLD.seq;
 DELETE FROM change_alerts WHERE turn=OLD.seq;
 DELETE FROM change_inputs WHERE turn=OLD.seq OR (kind='turn' AND source=OLD.seq);
END;
CREATE TRIGGER changes_drop_room AFTER DELETE ON rooms BEGIN
 DELETE FROM local_context WHERE room=OLD.id;
 DELETE FROM change_stamps WHERE room=OLD.id;
 DELETE FROM change_stream WHERE room=OLD.id;
END;
CREATE TRIGGER changes_unreview AFTER DELETE ON history_reviews BEGIN
 DELETE FROM change_stream WHERE kind='review' AND ref=OLD.id;
END;
-- A manual assignment can concern an older finding without a chat model turn.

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
