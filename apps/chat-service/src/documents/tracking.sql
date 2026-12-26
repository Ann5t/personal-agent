-- Only actual incoming requests have an authoring device. Imported chat,
-- model replies, file contents and old project summaries cannot delegate.
CREATE TABLE turn_senders(turn INTEGER PRIMARY KEY,device TEXT NOT NULL);
-- In a reviewed backup the identity is stripped. A valid source remains
-- readable as history. A revoked source stays excluded after pairing again.
CREATE VIEW unavailable_senders AS SELECT s.turn FROM turn_senders s
 WHERE s.device='withdrawn' OR (s.device!='' AND NOT EXISTS (
   SELECT 1 FROM devices d WHERE d.id=s.device AND NOT d.revoked));
CREATE TABLE document_ready(signal INTEGER PRIMARY KEY AUTOINCREMENT,asset INTEGER UNIQUE NOT NULL);
-- A short date may refer to one task in this room. Zero means ambiguous.
CREATE TABLE request_files(turn INTEGER PRIMARY KEY,through INTEGER NOT NULL,exam_task INTEGER);
CREATE TRIGGER tag_material_time AFTER INSERT ON turn_senders BEGIN
 INSERT OR IGNORE INTO request_files(turn,through) VALUES (NEW.turn,coalesce((SELECT seq FROM sqlite_sequence WHERE name='document_ready'),0));
END;
CREATE TABLE document_tasks(
 id INTEGER PRIMARY KEY AUTOINCREMENT,doc INTEGER NOT NULL,origin INTEGER NOT NULL,device TEXT NOT NULL,
 project INTEGER NOT NULL,room INTEGER NOT NULL,kind TEXT NOT NULL CHECK(kind IN ('wait','use')),
 request TEXT NOT NULL,needs TEXT NOT NULL,cue TEXT NOT NULL,deadline INTEGER,occasion TEXT NOT NULL,
 created INTEGER NOT NULL DEFAULT(unixepoch()),first_file INTEGER NOT NULL DEFAULT 0,state TEXT NOT NULL DEFAULT 'open',reason TEXT NOT NULL DEFAULT '',
 dirty INTEGER NOT NULL DEFAULT 1, round INTEGER NOT NULL DEFAULT 0, accepted INTEGER,
 schedule_source INTEGER,
 UNIQUE(origin,doc,kind));
CREATE UNIQUE INDEX one_document_task ON document_tasks(doc,kind) WHERE state IN ('open','running','check');
CREATE INDEX document_wake ON document_tasks(dirty,id) WHERE state='open';
CREATE INDEX document_scope ON document_tasks(project,state);
CREATE INDEX document_expiry ON document_tasks(deadline) WHERE state IN ('open','running','check');
CREATE TABLE document_runs(
 id INTEGER PRIMARY KEY AUTOINCREMENT,task INTEGER NOT NULL,inputs TEXT NOT NULL,fingerprint TEXT NOT NULL,
 base INTEGER NOT NULL,state TEXT NOT NULL DEFAULT 'preparing',issued INTEGER,version INTEGER,
 companion INTEGER UNIQUE, page_limit INTEGER NOT NULL DEFAULT 0,
 UNIQUE(task,fingerprint));
CREATE TABLE document_bases(run INTEGER,asset INTEGER,turn INTEGER,digest TEXT NOT NULL,part INTEGER,
 quote TEXT,PRIMARY KEY(run,asset,turn)) WITHOUT ROWID;
CREATE INDEX bases_by_asset ON document_bases(asset,run);
CREATE INDEX bases_by_source ON document_bases(turn,run);
CREATE TABLE document_extracts(run INTEGER,position INTEGER,part INTEGER NOT NULL,PRIMARY KEY(run,position)) WITHOUT ROWID;
CREATE TABLE printed_copies(doc INTEGER PRIMARY KEY,version INTEGER NOT NULL);
-- An assignment can be gone while an independent original or the sender
-- of an exam notice still exists. Keep only the ability to withdraw it.
-- These IDs never provide reading rights, excerpts or task authority.
CREATE TABLE document_withdrawals(
 doc INTEGER,version INTEGER,asset INTEGER,notice INTEGER,
 PRIMARY KEY(doc,version,asset,notice)) WITHOUT ROWID;
CREATE INDEX withdrawal_file ON document_withdrawals(asset);
CREATE INDEX withdrawal_notice ON document_withdrawals(notice);
-- An owner-supplied date updates only a live assignment. It confers no
-- authority to read the rest of the source conversation.
CREATE INDEX changed_deadline ON document_tasks(schedule_source) WHERE schedule_source IS NOT NULL;
CREATE VIEW schedule_messages AS
 SELECT m.* FROM exam_messages m JOIN change_steps e ON e.turn=m.seq AND e.project=m.project
 WHERE NOT e.isolated AND NOT e.late AND NOT e.stale;
CREATE VIEW lost_deadlines AS
 SELECT w.id FROM document_tasks w WHERE w.schedule_source IS NOT NULL
 AND w.state IN ('running','open','check') AND NOT EXISTS (
   SELECT 1 FROM schedule_messages m WHERE m.seq=w.schedule_source AND m.project=w.project
   AND (w.project>0 OR w.room=m.room));
CREATE TABLE date_updates(doc INTEGER PRIMARY KEY);
CREATE TRIGGER notify_deadline AFTER UPDATE OF schedule_source ON document_tasks
 WHEN NEW.schedule_source IS NOT OLD.schedule_source BEGIN
 INSERT OR IGNORE INTO date_updates VALUES(NEW.doc);
END;
CREATE VIEW eligible_document_tasks AS
 SELECT w.* FROM document_tasks w JOIN accessible_documents d ON d.doc=w.doc AND d.entry=w.room
 JOIN devices device ON device.id=w.device AND NOT device.revoked
 JOIN turns t ON t.seq=w.origin AND t.room=w.room AND t.state='complete'
 JOIN rooms a ON a.id=d.entry AND a.folder='inbox'
 JOIN rooms b ON b.id=d.room AND b.folder='inbox'
 WHERE w.state IN ('open','running','check') AND (w.deadline IS NULL OR w.deadline>unixepoch())
 AND d.project=w.project AND NOT d.hidden
 AND (w.schedule_source IS NULL OR w.id NOT IN (SELECT id FROM lost_deadlines))
 AND NOT EXISTS(SELECT 1 FROM stale_personal WHERE turn=w.origin)
 AND NOT EXISTS(SELECT 1 FROM local_context WHERE room IN (a.id,b.id))
 AND NOT EXISTS(SELECT 1 FROM change_holds h WHERE h.turn=w.origin AND h.level='hold');
CREATE VIEW runnable_documents AS SELECT * FROM eligible_document_tasks WHERE state!='check';
-- Signals cost no model call. A new material can wake an existing assignment
-- but never creates one. No draft picks or unsent passages are signals.
CREATE TRIGGER wake_material AFTER UPDATE OF turn,kind ON assets
 WHEN NEW.kind NOT IN ('loading','processing') AND (NEW.room IS NULL OR NEW.turn IS NOT NULL) BEGIN
 INSERT OR IGNORE INTO document_ready(asset) SELECT NEW.id WHERE NEW.kind='text';
 UPDATE document_tasks SET dirty=1 WHERE project=NEW.project AND state='open'
 AND (NEW.room IS NULL OR NEW.room=room OR kind='use');
END;
CREATE TRIGGER forget_ready AFTER DELETE ON assets BEGIN
 DELETE FROM document_ready WHERE asset=OLD.id;
END;
CREATE TRIGGER wake_selection AFTER INSERT ON version_history BEGIN
 UPDATE document_tasks SET dirty=1 WHERE project=NEW.project AND state='open';
END;
CREATE TRIGGER wake_pin AFTER INSERT ON material_pins BEGIN
 UPDATE document_tasks SET dirty=1 WHERE room=NEW.room AND state='open';
END;
CREATE TRIGGER wake_unpin AFTER DELETE ON material_pins BEGIN
 UPDATE document_tasks SET dirty=1 WHERE room=OLD.room AND state='open';
END;
CREATE TRIGGER wake_prompt AFTER UPDATE OF state ON turns WHEN OLD.state='running' BEGIN
 UPDATE document_tasks SET dirty=1 WHERE project=(SELECT project FROM rooms WHERE id=NEW.room)
  AND state='open' AND (NEW.room=room OR NEW.room NOT IN (SELECT room FROM local_context));
END;
CREATE TRIGGER wake_context AFTER DELETE ON local_context BEGIN
 UPDATE document_tasks SET dirty=1 WHERE project=(SELECT project FROM rooms WHERE id=OLD.room) AND state='open';
END;
CREATE TRIGGER wake_room AFTER UPDATE OF folder,project ON rooms WHEN NEW.folder='inbox' BEGIN
 UPDATE document_tasks SET dirty=1 WHERE project=NEW.project AND state='open';
END;
CREATE TRIGGER wake_device AFTER UPDATE OF revoked ON devices WHEN NEW.revoked BEGIN
 DELETE FROM documents WHERE id IN (SELECT d.doc FROM document_withdrawals d
   JOIN turn_senders s ON s.turn=d.notice WHERE s.device=NEW.id);
 UPDATE document_tasks SET state='closed',reason='交办设备已撤权，跟进结束' WHERE device=NEW.id AND state IN ('open','running','check');
 DELETE FROM document_runs WHERE companion IS NOT NULL AND id IN
  (SELECT b.run FROM document_bases b JOIN turn_senders s ON s.turn=b.turn WHERE s.device=NEW.id);
END;
CREATE TRIGGER withdraw_task_turn BEFORE DELETE ON turns BEGIN
 DELETE FROM documents WHERE id IN (SELECT doc FROM document_withdrawals WHERE notice=OLD.seq);
 DELETE FROM turn_senders WHERE turn=OLD.seq;
 DELETE FROM request_files WHERE turn=OLD.seq;
 DELETE FROM document_tasks WHERE origin=OLD.seq;
 UPDATE document_tasks SET accepted=NULL,dirty=1 WHERE accepted=OLD.seq;
END;
CREATE TRIGGER forget_document_tasks AFTER DELETE ON documents BEGIN
 DELETE FROM document_tasks WHERE doc=OLD.id;
 DELETE FROM printed_copies WHERE doc=OLD.id;
 DELETE FROM date_updates WHERE doc=OLD.id;
END;
CREATE TRIGGER forget_task_runs AFTER DELETE ON document_tasks BEGIN
 DELETE FROM document_runs WHERE task=OLD.id;
END;
CREATE TRIGGER forget_run_bases AFTER DELETE ON document_runs BEGIN
 UPDATE document_tasks SET reason='通知来源已撤回，保留完整稿。',dirty=1
 WHERE id=OLD.task AND OLD.companion IS NOT NULL AND state='open';
 DELETE FROM document_extracts WHERE run=OLD.id;
 DELETE FROM documents WHERE id=OLD.companion;
 DELETE FROM document_reads WHERE turn=-OLD.id;
 DELETE FROM document_bases WHERE run=OLD.id;
END;
CREATE TRIGGER forget_printed_copy AFTER DELETE ON document_prints BEGIN
 DELETE FROM printed_copies WHERE doc=OLD.doc AND version=OLD.version;
END;

-- One run may have depended on several originals. Deleting any of them
-- removes the resulting revision, its print and dependent later editions,
-- including an inbound link from a project chat. Keep the independent
-- manuscript and its high watermark; never reuse a withdrawn version id.
CREATE TRIGGER withdraw_revision_file BEFORE DELETE ON assets BEGIN
 -- Version 1 is a standalone excerpt. Later revisions were applied to
 -- a manuscript with a pre-existing, independent edition.
 DELETE FROM documents WHERE id IN (SELECT doc FROM document_withdrawals WHERE asset=OLD.id AND version=1);
 UPDATE documents SET version=(SELECT max(v.version) FROM document_versions v
   WHERE v.doc=documents.id AND v.version<(SELECT min(w.version) FROM document_withdrawals w
    WHERE w.doc=documents.id AND w.asset=OLD.id))
 WHERE id IN (SELECT doc FROM document_withdrawals WHERE asset=OLD.id);
 DELETE FROM document_runs WHERE id IN (SELECT run FROM document_bases WHERE asset=OLD.id);
 UPDATE document_tasks SET dirty=1 WHERE project=OLD.project AND state='open'
   AND (OLD.room IS NULL OR OLD.turn IS NOT NULL);
END;
CREATE TRIGGER withdraw_revision_message BEFORE DELETE ON turns BEGIN
 DELETE FROM document_runs WHERE id IN (SELECT run FROM document_bases WHERE turn=OLD.seq);
END;
CREATE TRIGGER withdraw_derived_revision BEFORE DELETE ON document_runs
  WHEN OLD.version IS NOT NULL AND OLD.state='applied' AND OLD.companion IS NULL BEGIN
 UPDATE document_tasks SET state='closed',reason='原件已移除，相关修订已撤回' WHERE id=OLD.task;
 UPDATE documents SET version=(SELECT max(version) FROM document_versions WHERE doc=documents.id AND version<OLD.version)
   WHERE id=(SELECT doc FROM document_tasks WHERE id=OLD.task) AND version>=OLD.version;
END;
CREATE TRIGGER drop_revision_evidence AFTER DELETE ON document_versions BEGIN
 DELETE FROM document_withdrawals WHERE doc=OLD.doc AND version=OLD.version;
 DELETE FROM document_runs WHERE companion IS NOT NULL AND base=OLD.version
    AND task IN(SELECT id FROM document_tasks WHERE doc=OLD.doc);
 UPDATE document_tasks SET state='closed',reason='原件已移除，相关修订已撤回' WHERE doc=OLD.doc
   AND id IN (SELECT task FROM document_runs WHERE version=OLD.version AND companion IS NULL);
 UPDATE document_runs SET state='withdrawn',version=NULL,inputs='[]'
    WHERE version=OLD.version AND companion IS NULL AND task IN (SELECT id FROM document_tasks WHERE doc=OLD.doc);
 DELETE FROM document_bases WHERE run IN (SELECT id FROM document_runs WHERE state='withdrawn');
END;
