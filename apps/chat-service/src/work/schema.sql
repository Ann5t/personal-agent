-- One finding is a stable subject. Its conversation is an entry point, not a grant.
CREATE TABLE work_items(
 id INTEGER PRIMARY KEY AUTOINCREMENT,
 room INTEGER NOT NULL, source INTEGER NOT NULL UNIQUE, project INTEGER NOT NULL,
 revision INTEGER NOT NULL DEFAULT 1, watching INTEGER NOT NULL DEFAULT 0,
 watcher TEXT NOT NULL DEFAULT '', checked INTEGER, touched INTEGER NOT NULL DEFAULT(unixepoch()));
CREATE INDEX work_by_room ON work_items(room,source);
CREATE TRIGGER open_work_item AFTER INSERT ON discoveries BEGIN
 INSERT OR IGNORE INTO work_items(room,source,project) VALUES(NEW.room,NEW.initial,NEW.project);
END;

CREATE TABLE work_steps(
 id INTEGER PRIMARY KEY AUTOINCREMENT, item INTEGER NOT NULL, device TEXT NOT NULL,
 scope TEXT NOT NULL, source_revision INTEGER NOT NULL, mode TEXT NOT NULL CHECK(mode IN ('normal','spare')),
 state TEXT NOT NULL, attempt INTEGER NOT NULL DEFAULT 0, issued INTEGER, ended INTEGER,
 created INTEGER NOT NULL DEFAULT(unixepoch()), output INTEGER, reason TEXT NOT NULL DEFAULT '',
 until_event TEXT NOT NULL DEFAULT 'one_check', charge TEXT, basis INTEGER, observation INTEGER,
 input_bytes INTEGER NOT NULL DEFAULT 0,failures INTEGER NOT NULL DEFAULT 0,retry_at INTEGER NOT NULL DEFAULT 0);
-- The first finding and newest update live on the step. Retain intervening
-- supplements by id and Unicode offsets, never a second copy of the text.
CREATE TABLE work_supplements(step INTEGER,turn INTEGER,at_char INTEGER NOT NULL,until_char INTEGER NOT NULL,external INTEGER NOT NULL,
 PRIMARY KEY(step,turn)) WITHOUT ROWID;
CREATE INDEX work_by_supplement ON work_supplements(turn,step);
CREATE INDEX work_by_position ON work_supplements(step,until_char);
CREATE TRIGGER work_capture AFTER INSERT ON work_steps WHEN NEW.basis IS NOT NULL BEGIN
 INSERT INTO work_supplements
 SELECT NEW.id,seq,finish-size,finish,external FROM (
    SELECT seq,size,external,sum(size) OVER(ORDER BY seq) AS finish FROM (
    SELECT t.seq,length(t.prompt)+length(t.reply) AS size,0 AS external
    FROM work_items w JOIN turns t ON t.room=w.room JOIN turn_trace u ON u.turn=t.seq
    WHERE w.id=NEW.item AND t.seq>CASE WHEN NEW.mode='normal' THEN w.source ELSE coalesce(w.checked,w.source) END
        AND t.seq<NEW.basis
        AND t.state='complete' AND t.prompt!=''
        AND NOT EXISTS(SELECT 1 FROM stale_personal WHERE turn=t.seq)
        AND NOT EXISTS(SELECT 1 FROM change_steps WHERE turn=t.seq AND (late OR stale))
    UNION ALL
    SELECT c.turn,length(t.prompt)+length(t.reply),1 FROM fresh_work_clues c JOIN turns t ON t.seq=c.turn
      WHERE NEW.mode='spare' AND c.item=NEW.item));
END;
CREATE TRIGGER work_release AFTER DELETE ON work_steps BEGIN
 DELETE FROM work_supplements WHERE step=OLD.id;
END;
CREATE UNIQUE INDEX work_one_active ON work_steps(item) WHERE ended IS NULL;
CREATE INDEX work_by_item ON work_steps(item,id);
CREATE INDEX work_waiting ON work_steps(mode,state,id) WHERE ended IS NULL;
CREATE TABLE work_actions(
 device TEXT NOT NULL, request TEXT NOT NULL, item INTEGER NOT NULL,
 action TEXT NOT NULL, step INTEGER, expected INTEGER NOT NULL, accepted INTEGER NOT NULL,
 signature TEXT NOT NULL, created INTEGER NOT NULL DEFAULT(unixepoch()), PRIMARY KEY(device,request));
CREATE INDEX work_action_subject ON work_actions(item);
CREATE VIEW work_visible AS
 SELECT w.* FROM work_items w JOIN rooms r ON r.id=w.room JOIN turns t ON t.seq=w.source AND t.room=w.room
 WHERE r.folder='inbox' AND NOT EXISTS(SELECT 1 FROM project_state p WHERE p.project=w.project AND p.folder!='inbox')
 AND NOT EXISTS(SELECT 1 FROM stale_personal WHERE turn=w.source)
 AND NOT EXISTS(SELECT 1 FROM source_news n WHERE n.room=w.room AND n.retired=1);
-- The same device may approve a project and leave independent chats private.
-- Only the original finding can use its own grant alone.

CREATE VIEW work_allowed AS
 SELECT s.id,s.item,s.attempt,s.mode,w.project,w.room,w.source,s.device,s.scope,s.state,s.basis,s.retry_at
 FROM work_steps s JOIN work_visible w ON w.id=s.item JOIN devices d ON d.id=s.device AND d.revoked=0
 JOIN rooms r ON r.id=w.room
 WHERE s.ended IS NULL AND s.state IN ('queued','running','returning') AND
 (s.observation IS NULL OR EXISTS(SELECT 1 FROM work_observations o WHERE o.item=w.id AND o.experiment=s.observation)) AND
 (s.basis IS NULL OR EXISTS(SELECT 1 FROM turns t WHERE t.room=w.room AND t.seq=s.basis AND t.state='complete'
   AND NOT EXISTS(SELECT 1 FROM stale_personal WHERE turn=s.basis))) AND
 NOT EXISTS(SELECT 1 FROM work_supplements e WHERE e.step=s.id AND NOT EXISTS(
    SELECT 1 FROM turns t WHERE t.seq=e.turn AND t.state='complete'
     AND ((NOT e.external AND t.room=w.room) OR (e.external AND s.mode='spare' AND EXISTS(
          SELECT 1 FROM live_work_clues c WHERE c.item=s.item AND c.turn=e.turn)))
     AND NOT EXISTS(SELECT 1 FROM stale_personal WHERE turn=t.seq))) AND
 (s.mode='normal' OR (w.watching AND EXISTS(SELECT 1 FROM follows f WHERE f.project=w.project AND f.allowed=1)
   AND (s.basis IS NULL OR s.basis=w.source OR EXISTS(SELECT 1 FROM follows f WHERE f.project=r.project AND f.allowed=1))));

-- Late results may remain in the owner's history, never as fresh input.
CREATE VIEW work_blocked AS
 SELECT a.turn FROM change_steps a WHERE a.stale OR a.late OR EXISTS(
  SELECT 1 FROM change_holds h WHERE h.turn=a.turn AND h.level!='uncertain');

CREATE VIEW work_obsolete AS
 SELECT s.id FROM work_steps s JOIN work_items w ON w.id=s.item
 WHERE s.ended IS NULL AND s.state='queued' AND (
   (s.observation IS NOT NULL AND NOT EXISTS(SELECT 1 FROM work_observations WHERE experiment=s.observation))
   OR
   EXISTS(SELECT 1 FROM change_steps WHERE turn IN (w.source,s.basis) AND (late OR stale))
   OR EXISTS(SELECT 1 FROM stale_personal WHERE turn IN (w.source,s.basis))
   OR (s.basis IS NOT NULL AND NOT EXISTS(SELECT 1 FROM turns t WHERE t.seq=s.basis AND t.room=w.room))
   OR EXISTS(SELECT 1 FROM work_supplements e WHERE e.step=s.id AND
       (EXISTS(SELECT 1 FROM change_steps WHERE turn=e.turn AND (late OR stale))
        OR NOT EXISTS(SELECT 1 FROM turns t WHERE t.seq=e.turn AND
           ((NOT e.external AND t.room=w.room) OR (e.external AND EXISTS(
            SELECT 1 FROM live_work_clues c WHERE c.item=s.item AND c.turn=e.turn)))))));
-- Advance once an issued step ends, including recovery after a lost reply.
-- A later manual check of an older source cannot rewind the cursor.
CREATE TRIGGER work_consumed AFTER UPDATE OF ended ON work_steps
 WHEN OLD.ended IS NULL AND NEW.ended IS NOT NULL AND NEW.issued IS NOT NULL BEGIN
 UPDATE work_items SET checked=max(coalesce(checked,source),coalesce(NEW.basis,source)) WHERE id=NEW.item;
END;

-- A check has no independently reusable knowledge once its inputs are withdrawn.
-- Only accept an output that matches both the origin and the room.
CREATE VIEW work_references AS
 SELECT s.id AS step,s.output AS turn,t.seq AS source
 FROM work_steps s JOIN work_items w ON s.item=w.id
 JOIN discovery_results x ON x.seq=s.output AND x.room=w.room AND x.origin='check/'||s.id
 JOIN turns dest ON dest.seq=x.seq AND dest.room=x.room
 JOIN turns t ON t.seq IN (w.source,s.basis) AND t.room=w.room AND t.seq<x.seq
 UNION ALL SELECT s.id,s.output,u.turn FROM work_steps s JOIN work_supplements u ON u.step=s.id
 JOIN work_items w ON w.id=s.item JOIN turns t ON t.seq=u.turn AND (t.room=w.room OR u.external)
 JOIN discovery_results x ON x.seq=s.output AND x.room=w.room AND x.origin='check/'||s.id
 WHERE u.turn<x.seq;
CREATE TRIGGER work_link_output AFTER UPDATE OF output ON work_steps
 WHEN NEW.output IS NOT NULL BEGIN
 INSERT OR IGNORE INTO prior_reads(turn,source) SELECT turn,source FROM work_references WHERE step=NEW.id;
 INSERT OR IGNORE INTO prior_reads(turn,source) SELECT NEW.output,turn FROM lab_sources WHERE experiment=NEW.observation;
END;

-- Scope changes never turn a stale request back into permission to run.
CREATE TRIGGER work_forget_discovery AFTER DELETE ON discoveries BEGIN
 DELETE FROM work_items WHERE source=OLD.initial;
END;
CREATE TRIGGER work_forget_source AFTER DELETE ON turns BEGIN
 DELETE FROM work_items WHERE source=OLD.seq;
 UPDATE work_steps SET state='interrupted',reason='补充依据已撤回',ended=unixepoch()
 WHERE ended IS NULL AND (basis=OLD.seq OR id IN (SELECT step FROM work_supplements WHERE turn=OLD.seq));
END;
CREATE TRIGGER work_retire_source AFTER UPDATE OF retired ON source_news WHEN NEW.retired=1 BEGIN
 DELETE FROM work_items WHERE room=NEW.room;
END;
CREATE TRIGGER work_forget_item AFTER DELETE ON work_items BEGIN
 DELETE FROM work_actions WHERE item=OLD.id;
 DELETE FROM work_steps WHERE item=OLD.id;
END;
CREATE TRIGGER work_move AFTER UPDATE OF folder,project ON rooms
 WHEN OLD.project!=NEW.project OR NEW.folder!=OLD.folder BEGIN
 UPDATE work_steps SET state='interrupted',reason='对话位置已变，需重新确认',ended=unixepoch()
 WHERE ended IS NULL AND item IN (SELECT id FROM work_items WHERE room=OLD.id);
 UPDATE work_items SET revision=revision+1,watching=0,watcher='' WHERE room=OLD.id;
 UPDATE work_items SET project=NEW.project WHERE room=OLD.id AND NOT EXISTS(SELECT 1 FROM discoveries WHERE room=OLD.id);
END;
CREATE TRIGGER work_lost_reference AFTER INSERT ON stale_personal BEGIN
 UPDATE work_steps SET state='interrupted',reason='原依据已撤回',ended=unixepoch()
 WHERE ended IS NULL AND (basis=NEW.turn OR id IN (SELECT step FROM work_supplements WHERE turn=NEW.turn) OR item IN (SELECT id FROM work_items WHERE source=NEW.turn));
END;
CREATE TRIGGER work_close_project AFTER UPDATE OF folder ON project_state
 WHEN NEW.folder!='inbox' BEGIN
 UPDATE work_steps SET state='interrupted',reason='项目已归档',ended=unixepoch()
 WHERE ended IS NULL AND item IN (SELECT id FROM work_items WHERE project=NEW.project);
 UPDATE work_items SET revision=revision+1,watching=0,watcher='' WHERE project=NEW.project;
END;

CREATE TRIGGER work_grant_closed AFTER UPDATE OF allowed ON follows WHEN NEW.allowed=0 BEGIN
 UPDATE work_items SET revision=revision+1 WHERE project=NEW.project OR id IN (
   SELECT s.item FROM work_steps s JOIN turns t ON s.basis=t.seq JOIN rooms r ON r.id=t.room
   WHERE r.project=NEW.project AND s.ended IS NULL AND s.mode='spare' AND s.basis!=work_items.source);
 UPDATE work_steps SET state='interrupted',reason='跟进范围已关闭',ended=unixepoch()
 WHERE mode='spare' AND ended IS NULL AND (item IN (SELECT id FROM work_items WHERE project=NEW.project)
    OR EXISTS(SELECT 1 FROM work_items w JOIN rooms r ON w.room=r.id
      WHERE w.id=work_steps.item AND work_steps.basis!=w.source AND r.project=NEW.project));
END;
CREATE TRIGGER work_revoke_device AFTER UPDATE OF revoked ON devices WHEN NEW.revoked=1 BEGIN
 UPDATE work_items SET revision=revision+1 WHERE id IN (SELECT item FROM work_steps WHERE ended IS NULL AND device=NEW.id);
 UPDATE work_steps SET state='interrupted',reason='交办设备已移除',ended=unixepoch()
 WHERE device=NEW.id AND ended IS NULL;
 UPDATE work_items SET revision=revision+1,watching=0,watcher='' WHERE watcher=NEW.id;
END;
