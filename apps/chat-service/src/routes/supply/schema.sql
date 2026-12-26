-- A requirement is attached to an immutable plan. Only the state of the
-- local checklist changes. There is no vendor dispatch or purchase operation.
CREATE TABLE build_steps(
 note INTEGER PRIMARY KEY, part TEXT NOT NULL, tool TEXT NOT NULL, word TEXT NOT NULL,
 step TEXT NOT NULL, spec TEXT NOT NULL, drawing INTEGER, number INTEGER,
 due TEXT, review TEXT, mode TEXT NOT NULL, rev INTEGER NOT NULL DEFAULT 1,
 device TEXT NOT NULL, source INTEGER, state TEXT, lookup INTEGER,
 stamp TEXT NOT NULL DEFAULT '', dirty INTEGER NOT NULL DEFAULT 1, revisit TEXT);
CREATE INDEX build_next ON build_steps(revisit) WHERE mode='active';
CREATE INDEX build_ready ON build_steps(dirty) WHERE dirty;
CREATE TABLE build_log(
 id INTEGER PRIMARY KEY AUTOINCREMENT,note INTEGER NOT NULL,kind TEXT NOT NULL,
 source INTEGER,created INTEGER NOT NULL DEFAULT(unixepoch()),device TEXT);
CREATE INDEX build_history ON build_log(note,id);
CREATE TABLE build_mentions(note INTEGER,turn INTEGER,PRIMARY KEY(note,turn)) WITHOUT ROWID;
CREATE INDEX build_affected ON build_mentions(turn);
CREATE TABLE build_offers(
 id INTEGER PRIMARY KEY AUTOINCREMENT,origin INTEGER NOT NULL,check_id INTEGER,
 evidence TEXT NOT NULL, recorded INTEGER NOT NULL, token TEXT NOT NULL UNIQUE);
CREATE TABLE build_lines(offer INTEGER,note INTEGER,stamp TEXT NOT NULL,PRIMARY KEY(offer,note)) WITHOUT ROWID;
CREATE INDEX build_price ON build_lines(note,offer);
CREATE INDEX build_receipt ON build_offers(check_id);
CREATE INDEX build_message ON build_offers(origin);
-- Keep the binding even after cancelling a search. An approved worker must
-- recheck the current step before sending, and again before accepting a reply.
CREATE TABLE build_queries(check_id INTEGER,note INTEGER,stamp TEXT NOT NULL,PRIMARY KEY(check_id,note)) WITHOUT ROWID;
CREATE UNIQUE INDEX build_lookup ON public_checks(series,page) WHERE series>0;
CREATE VIEW build_requests AS
 SELECT q.id,links.check_id,links.note,links.stamp FROM public_checks q
 JOIN build_queries links ON links.check_id=CASE WHEN q.series>0 THEN
   (SELECT id FROM public_checks WHERE series=q.series AND series>0 AND page=1) ELSE q.id END;
CREATE TABLE build_closed(note INTEGER PRIMARY KEY,source INTEGER,state TEXT,stamp TEXT NOT NULL,at INTEGER NOT NULL);
CREATE TABLE build_archive(note INTEGER,offer INTEGER,PRIMARY KEY(note,offer)) WITHOUT ROWID;
CREATE TABLE build_notices(room INTEGER PRIMARY KEY);

-- Check all participating rooms again on every read. A projected deadline
-- or a previous acknowledgement never keeps a withdrawn source alive.
CREATE VIEW build_inputs AS SELECT seq,room,project,prompt,device FROM scoped_user_turns WHERE NOT stale;
-- Reading the superseded memory makes the assistant's reply stale even in
-- the correction turn. Only a still-current fact can inform a dependency.
-- It cannot create a plan, grant consent, or revive a price or attachment.
CREATE VIEW build_conditions AS
 SELECT seq,room,project,prompt,0 AS fact FROM build_inputs
 UNION ALL
 SELECT seq,room,project,quote,id FROM current_corrections WHERE kind='fact';
CREATE VIEW build_visible AS SELECT p.*,n.project,n.room,n.turn,n.created,r.folder
 FROM build_steps p JOIN route_notes n ON p.note=n.id JOIN rooms r ON r.id=n.room
 JOIN build_inputs h ON h.seq=n.turn AND h.room=r.id AND h.project=n.project
 WHERE ((p.device='' AND p.mode!='active') OR
        (p.device!='withdrawn' AND EXISTS(SELECT 1 FROM devices d WHERE d.id=p.device AND NOT d.revoked)))
  AND NOT EXISTS(SELECT 1 FROM change_steps e WHERE e.turn=n.turn AND e.late);
CREATE TRIGGER build_capture AFTER INSERT ON build_steps BEGIN
 INSERT INTO build_log(note,kind,device) VALUES(NEW.note,NEW.mode,NEW.device);
 INSERT OR IGNORE INTO build_mentions SELECT NEW.note,h.seq FROM build_conditions h
 JOIN route_notes n ON n.id=NEW.note AND n.project=h.project
 WHERE instr(lower(h.prompt),NEW.word)>0;
END;
CREATE TRIGGER build_update AFTER UPDATE OF state ON turns
 WHEN NEW.state='complete' AND OLD.state='running' AND EXISTS(SELECT 1 FROM build_steps) BEGIN
 INSERT OR IGNORE INTO build_mentions SELECT p.note,NEW.seq FROM build_steps p
 JOIN route_notes n ON n.id=p.note JOIN rooms r ON r.id=NEW.room AND r.project=n.project
 WHERE p.mode!='done' AND instr(lower(NEW.prompt),p.word)>0;
 UPDATE build_steps SET dirty=1 WHERE note IN (SELECT note FROM build_mentions WHERE turn=NEW.seq
 UNION SELECT id FROM route_notes WHERE turn=NEW.seq
  UNION SELECT l.note FROM build_offers q JOIN build_lines l ON q.id=l.offer WHERE q.origin=NEW.seq
  UNION SELECT n.id FROM route_notes n JOIN rooms r ON r.id=NEW.room AND r.project=n.project
    WHERE instr(NEW.prompt,'停') OR instr(NEW.prompt,'取消') OR instr(NEW.prompt,'别')
      OR instr(NEW.prompt,'不要') OR instr(NEW.prompt,'不再') OR NEW.prompt LIKE '%stop %'
      OR NEW.prompt LIKE '%pause %' OR NEW.prompt LIKE '%cancel %');
END;
CREATE TRIGGER build_lose_lookup AFTER DELETE ON public_checks BEGIN
 DELETE FROM build_queries WHERE check_id=OLD.id;
 DELETE FROM build_offers WHERE check_id=OLD.id;
 UPDATE build_steps SET dirty=1,lookup=NULL WHERE lookup=OLD.id;
END;
CREATE TRIGGER build_price_update AFTER UPDATE OF state ON public_checks WHEN NEW.state!=OLD.state BEGIN
 UPDATE build_steps SET dirty=1 WHERE lookup IN (SELECT check_id FROM build_requests WHERE id=NEW.id);
END;
CREATE TRIGGER build_forget_step AFTER DELETE ON route_notes WHEN EXISTS(SELECT 1 FROM build_steps WHERE note=OLD.id) BEGIN
 DELETE FROM build_closed WHERE note=OLD.id;
 DELETE FROM build_archive WHERE note=OLD.id;
 DELETE FROM change_stream WHERE kind='supply' AND ref=OLD.id;
 DELETE FROM build_offers WHERE id IN(SELECT offer FROM build_lines WHERE note=OLD.id);
 DELETE FROM build_mentions WHERE note=OLD.id;
 DELETE FROM build_log WHERE note=OLD.id;
 DELETE FROM build_steps WHERE note=OLD.id;
END;
CREATE TRIGGER build_forget_quote AFTER DELETE ON build_offers BEGIN
 DELETE FROM build_archive WHERE offer=OLD.id;
 UPDATE build_steps SET dirty=1 WHERE note IN(SELECT note FROM build_lines WHERE offer=OLD.id);
 DELETE FROM build_lines WHERE offer=OLD.id;
END;
CREATE TRIGGER build_forget_message AFTER DELETE ON turns BEGIN
 DELETE FROM build_offers WHERE origin=OLD.seq;
 UPDATE build_steps SET dirty=1 WHERE source=OLD.seq;
 DELETE FROM build_mentions WHERE turn=OLD.seq;
END;
CREATE TRIGGER build_forget_input AFTER INSERT ON stale_personal BEGIN
 DELETE FROM build_offers WHERE origin=NEW.turn;
 UPDATE build_steps SET dirty=1 WHERE source=NEW.turn;
 -- Keep the candidate id. The live scope/statement is checked on every read.
END;
CREATE TRIGGER build_retire_fact AFTER UPDATE OF retired ON personal
 WHEN NEW.retired AND NOT OLD.retired AND OLD.kind='fact' BEGIN
 UPDATE build_steps SET dirty=1 WHERE source IN
   (SELECT source FROM personal_sources WHERE entry=OLD.id);
END;
CREATE TRIGGER build_review_change AFTER INSERT ON history_reviews BEGIN
 UPDATE build_steps SET dirty=1 WHERE note IN (SELECT x.note FROM build_mentions x
 JOIN history_events h ON x.turn=h.turn WHERE h.id=NEW.node);
END;
CREATE TRIGGER build_scope AFTER UPDATE OF folder,project ON rooms WHEN OLD.folder!=NEW.folder OR OLD.project!=NEW.project BEGIN
 UPDATE build_steps SET dirty=1 WHERE note IN (SELECT id FROM route_notes WHERE project IN(OLD.project,NEW.project));
END;
CREATE TRIGGER build_revoke AFTER UPDATE OF revoked ON devices WHEN OLD.revoked!=NEW.revoked BEGIN
 UPDATE build_steps SET dirty=1;
END;
CREATE TRIGGER build_local AFTER INSERT ON local_context BEGIN
 UPDATE build_steps SET dirty=1 WHERE note IN(SELECT id FROM route_notes WHERE project=(SELECT project FROM rooms WHERE id=NEW.room));
END;
CREATE TRIGGER build_unlock AFTER DELETE ON local_context BEGIN
 UPDATE build_steps SET dirty=1;
END;
CREATE TRIGGER build_drawing AFTER DELETE ON assets BEGIN
 UPDATE build_steps SET dirty=1 WHERE drawing=OLD.id;
END;
CREATE TRIGGER build_assets AFTER INSERT ON version_history BEGIN
 UPDATE build_steps SET dirty=1 WHERE drawing IN(SELECT id FROM assets WHERE project=NEW.project AND name=NEW.name);
END;
CREATE TRIGGER build_new_asset AFTER INSERT ON assets WHEN EXISTS(SELECT 1 FROM build_steps) BEGIN
 UPDATE build_steps SET dirty=1 WHERE drawing IN(SELECT id FROM assets WHERE project=NEW.project AND name=NEW.name);
END;
CREATE TRIGGER build_resume AFTER DELETE ON change_stream
 WHEN OLD.kind='message' AND EXISTS(SELECT 1 FROM build_steps) BEGIN
 UPDATE build_steps SET dirty=1 WHERE mode='active' AND note IN(SELECT id FROM route_notes WHERE project=OLD.project);
END;
CREATE TRIGGER build_stale AFTER UPDATE OF stale,late ON change_steps WHEN NEW.stale OR NEW.late BEGIN
 UPDATE build_steps SET dirty=1 WHERE source=NEW.turn OR note IN(SELECT id FROM route_notes WHERE turn=NEW.turn);
END;
CREATE TRIGGER build_dependencies AFTER UPDATE OF stamp ON build_steps WHEN NEW.stamp!=OLD.stamp BEGIN
 INSERT OR IGNORE INTO build_notices SELECT room FROM turns WHERE seq IN(NEW.source,OLD.source);
 INSERT OR IGNORE INTO build_notices SELECT room FROM route_notes WHERE id=NEW.note;
 DELETE FROM change_stream WHERE kind='supply' AND ref=NEW.note;
 INSERT INTO change_stream(project,room,source,kind,ref)
 SELECT n.project,n.room,n.turn,'supply',n.id FROM route_notes n WHERE n.id=NEW.note AND
   NEW.state IN ('drawing','source','later','expired','paused','stopped');
END;
