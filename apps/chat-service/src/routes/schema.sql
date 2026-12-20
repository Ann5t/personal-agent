-- A proposal is not a user decision. A new comparison always creates a
-- version, even after a proposed direction was set aside.
CREATE TABLE IF NOT EXISTS route_notes(
 id INTEGER PRIMARY KEY AUTOINCREMENT, project INTEGER NOT NULL,room INTEGER NOT NULL,
 turn INTEGER NOT NULL, created INTEGER NOT NULL DEFAULT (unixepoch()),
 document TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS routes_for_room ON route_notes(room,id);
CREATE INDEX IF NOT EXISTS routes_from_turn ON route_notes(turn);
CREATE TABLE IF NOT EXISTS route_choices(
 note INTEGER NOT NULL,rev INTEGER NOT NULL,preference INTEGER NOT NULL,
 device TEXT NOT NULL,created INTEGER NOT NULL DEFAULT(unixepoch()),
 PRIMARY KEY(note,rev)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS public_checks(
 id INTEGER PRIMARY KEY AUTOINCREMENT, project INTEGER NOT NULL,room INTEGER NOT NULL,
 turn INTEGER NOT NULL,origin TEXT NOT NULL,scope INTEGER NOT NULL,
 provider TEXT NOT NULL,term TEXT NOT NULL,address TEXT NOT NULL,reason TEXT NOT NULL,
 token TEXT NOT NULL UNIQUE,state TEXT NOT NULL DEFAULT 'pending',
 created INTEGER NOT NULL DEFAULT(unixepoch()),decided INTEGER,device TEXT,sent INTEGER,
 receipt INTEGER,response TEXT,
 UNIQUE(turn,origin,provider,term));
CREATE INDEX IF NOT EXISTS checks_for_room ON public_checks(room,id);
CREATE INDEX IF NOT EXISTS checks_for_project ON public_checks(project,origin,id);
CREATE INDEX IF NOT EXISTS checks_for_dispatch ON public_checks(state,id);
CREATE TABLE IF NOT EXISTS route_index(
 seq INTEGER PRIMARY KEY AUTOINCREMENT,project INTEGER NOT NULL,room INTEGER NOT NULL,
 note INTEGER,lookup INTEGER,watch INTEGER NOT NULL);
CREATE UNIQUE INDEX IF NOT EXISTS route_note ON route_index(note);
CREATE UNIQUE INDEX IF NOT EXISTS route_lookup ON route_index(lookup);
CREATE INDEX IF NOT EXISTS route_room_entries ON route_index(room,seq);
CREATE INDEX IF NOT EXISTS route_watch_entries ON route_index(project,watch,seq);
CREATE TRIGGER IF NOT EXISTS route_capture AFTER INSERT ON route_notes BEGIN
 INSERT INTO route_index(project,room,note,watch) VALUES(new.project,new.room,new.id,0);
 INSERT INTO history_events(turn,kind,ref) VALUES(new.turn,'route',new.id);
END;
CREATE TRIGGER IF NOT EXISTS route_prefer AFTER INSERT ON route_choices BEGIN
 INSERT INTO history_events(turn,kind,ref,version) SELECT turn,'preference',id,new.rev FROM route_notes WHERE id=new.note;
 INSERT INTO change_stream(project,room,source,kind,ref) SELECT project,room,turn,'preference',last_insert_rowid()
 FROM route_notes WHERE id=new.note;
END;
CREATE VIEW IF NOT EXISTS route_preferences AS
 SELECT e.id AS event,n.id AS note,n.project,n.turn,n.room,
 json_extract(n.document,'$.goal')||' · '||CASE WHEN json_extract(n.document,'$.kind')='test'
 THEN CASE c.preference WHEN 0 THEN '撤回标记' WHEN 1 THEN '核对过记录' WHEN 2 THEN '用于拟合' WHEN 3 THEN '留作复核，独立性待查' ELSE '需要更正' END
 WHEN json_extract(n.document,'$.kind')='method' THEN json_extract(n.document,'$.options['||(c.preference-1)||'].name')
 WHEN c.preference=0 THEN '暂不倾向任何一个方案'
 ELSE '倾向'||json_extract(n.document,'$.options['||(c.preference-1)||'].name') END||'（未授权执行）' AS body
 FROM history_events e JOIN route_notes n ON n.id=e.ref AND e.turn=n.turn
 JOIN route_choices c ON c.rev=e.version AND c.note=n.id WHERE e.kind='preference';
CREATE TRIGGER IF NOT EXISTS route_query AFTER INSERT ON public_checks BEGIN
 INSERT INTO route_index(project,room,lookup,watch) VALUES(new.project,new.room,new.id,new.origin='watch');
 INSERT INTO history_events(turn,kind,ref) VALUES(new.turn,'query',new.id);
END;
CREATE TRIGGER IF NOT EXISTS route_receipt AFTER UPDATE OF receipt ON public_checks WHEN new.receipt IS NOT NULL BEGIN
 INSERT INTO history_events(turn,kind,ref) VALUES(new.turn,'lookup',new.id);
END;
CREATE TRIGGER IF NOT EXISTS route_remove_lookup AFTER DELETE ON public_checks BEGIN
 DELETE FROM history_events WHERE kind IN ('query','lookup') AND ref=old.id;
 DELETE FROM route_index WHERE lookup=old.id;
END;
CREATE TRIGGER IF NOT EXISTS route_remove_note AFTER DELETE ON route_notes BEGIN
 DELETE FROM history_events WHERE kind IN ('route','preference') AND ref=old.id;
 DELETE FROM route_index WHERE note=old.id;
 DELETE FROM route_choices WHERE note=old.id;
END;
CREATE TRIGGER IF NOT EXISTS route_hide_personal AFTER INSERT ON stale_personal BEGIN
 DELETE FROM route_notes WHERE turn=new.turn;
 DELETE FROM public_checks WHERE turn=new.turn;
END;
CREATE TRIGGER IF NOT EXISTS route_remove_turn AFTER DELETE ON turns BEGIN
 DELETE FROM route_notes WHERE turn=old.seq;
 DELETE FROM public_checks WHERE turn=old.seq;
END;
CREATE TRIGGER IF NOT EXISTS route_remove_room AFTER DELETE ON rooms BEGIN
 DELETE FROM route_notes WHERE room=old.id;
 DELETE FROM public_checks WHERE room=old.id;
END;
CREATE TRIGGER IF NOT EXISTS route_change_scope AFTER UPDATE OF project,folder ON rooms
 WHEN old.folder!=new.folder OR old.project!=new.project BEGIN
 UPDATE public_checks SET state='withdrawn' WHERE room=old.id AND state IN ('pending','approved');
 UPDATE public_checks SET state='late' WHERE room=old.id AND state='sent';
END;
CREATE TRIGGER IF NOT EXISTS route_revoke AFTER UPDATE OF revoked ON devices WHEN new.revoked=1 BEGIN
 UPDATE public_checks SET state='withdrawn' WHERE device=old.id AND state='approved';
 UPDATE public_checks SET state='late' WHERE device=old.id AND state='sent';
END;
CREATE TRIGGER IF NOT EXISTS route_stop_watch AFTER UPDATE OF allowed ON follows WHEN new.allowed=0 BEGIN
 UPDATE public_checks SET state='withdrawn' WHERE project=new.project AND origin='watch' AND state IN ('pending','approved');
 UPDATE public_checks SET state='late' WHERE project=new.project AND origin='watch' AND state='sent';
END;
-- Never replay an uncertain outside request on service startup.
UPDATE public_checks SET state='unknown' WHERE state='sent';
UPDATE public_checks SET state='withdrawn' WHERE state='approved';

-- Retain only separation tokens, never original measurements or names. An
-- undo, deletion or a second upload must not retroactively make data unseen.
CREATE TABLE IF NOT EXISTS record_uses(
    token BLOB PRIMARY KEY, purpose INTEGER NOT NULL CHECK(purpose IN (2,3))
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS record_assets ON route_notes(json_extract(document,'$.source.asset'))
 WHERE json_extract(document,'$.kind')='test';
CREATE TRIGGER IF NOT EXISTS records_remove_asset AFTER DELETE ON assets BEGIN
 DELETE FROM route_notes WHERE json_extract(document,'$.kind')='test'
 AND json_extract(document,'$.source.asset')=old.id;
END;
CREATE TRIGGER IF NOT EXISTS records_remove_trial AFTER DELETE ON trials BEGIN
 DELETE FROM route_notes WHERE json_extract(document,'$.kind')='test'
 AND json_extract(document,'$.source.trial')=old.id;
END;
