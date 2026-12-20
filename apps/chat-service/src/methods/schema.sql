-- The complete method is never included in the short route index.
CREATE TABLE IF NOT EXISTS method_defs(
 note INTEGER PRIMARY KEY, family INTEGER NOT NULL, version INTEGER NOT NULL, parent INTEGER,
 asset INTEGER, trial INTEGER, kind TEXT NOT NULL, fingerprint TEXT NOT NULL, body TEXT NOT NULL,
 UNIQUE(family,version));
CREATE INDEX IF NOT EXISTS method_asset ON method_defs(asset);
CREATE INDEX IF NOT EXISTS method_trial ON method_defs(trial);
CREATE TABLE IF NOT EXISTS method_state(
 family INTEGER PRIMARY KEY, revision INTEGER NOT NULL DEFAULT 0,
 active INTEGER NOT NULL DEFAULT 0, previous INTEGER NOT NULL DEFAULT 0,
 policy TEXT NOT NULL DEFAULT 'candidate');
CREATE TABLE IF NOT EXISTS method_turns(
 turn INTEGER NOT NULL, note INTEGER NOT NULL, revision INTEGER NOT NULL,
 hint TEXT NOT NULL DEFAULT '', opened INTEGER, applied INTEGER, skipped INTEGER,
 decision TEXT, effect TEXT, created INTEGER NOT NULL DEFAULT(unixepoch()),
 PRIMARY KEY(turn,note)) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS method_uses ON method_turns(note,turn DESC);
CREATE TABLE IF NOT EXISTS method_reviews(
 family INTEGER NOT NULL, revision INTEGER NOT NULL, note INTEGER NOT NULL, turn INTEGER,
 feedback TEXT NOT NULL, device TEXT NOT NULL, created INTEGER NOT NULL DEFAULT(unixepoch()),
 PRIMARY KEY(family,revision)) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS method_latest_review ON method_reviews(note,turn,revision DESC);
CREATE VIEW IF NOT EXISTS available_methods AS
 SELECT n.id,n.room,n.turn,n.project,n.created,n.document,m.family,m.version,m.parent,m.asset,m.trial,m.kind,
    m.fingerprint,m.body,s.revision,s.active,s.previous,s.policy
 FROM method_defs m JOIN route_notes n ON n.id=m.note JOIN method_state s ON m.family=s.family
 JOIN rooms r ON r.id=n.room AND r.project=n.project AND r.folder='inbox'
 JOIN turns t ON t.seq=n.turn AND t.room=n.room AND t.state='complete'
 WHERE NOT EXISTS(SELECT 1 FROM project_folders WHERE room=r.id)
 AND NOT EXISTS(SELECT 1 FROM stale_personal p WHERE p.turn=n.turn)
 AND NOT EXISTS(SELECT 1 FROM change_steps c WHERE c.turn=n.turn AND c.stale)
 AND (n.project=0 OR EXISTS(SELECT 1 FROM project_state ps WHERE ps.project=n.project AND ps.folder='inbox'));
CREATE TRIGGER IF NOT EXISTS method_close_turn AFTER DELETE ON turns BEGIN
 DELETE FROM method_turns WHERE turn=old.seq;
 DELETE FROM method_reviews WHERE turn=old.seq;
END;
CREATE TRIGGER IF NOT EXISTS method_forget_turn AFTER INSERT ON stale_personal BEGIN
 DELETE FROM method_turns WHERE turn=new.turn;
 DELETE FROM method_reviews WHERE turn=new.turn;
END;
CREATE TRIGGER IF NOT EXISTS method_close_record AFTER DELETE ON route_notes BEGIN
 DELETE FROM method_defs WHERE note=old.id;
END;
CREATE TRIGGER IF NOT EXISTS method_forget_record AFTER DELETE ON method_defs BEGIN
 DELETE FROM bindings WHERE room IN
    (SELECT t.room FROM turns t JOIN method_turns u ON u.turn=t.seq WHERE u.note=old.note);
 DELETE FROM history_events WHERE kind='method' AND ref=old.note;
 DELETE FROM method_turns WHERE note=old.note;
 DELETE FROM method_reviews WHERE note=old.note;
 UPDATE method_state SET active=0,policy='off',revision=revision+1 WHERE active=old.note;
 UPDATE method_state SET previous=0 WHERE previous=old.note;
 DELETE FROM method_state WHERE family=old.family AND NOT EXISTS(SELECT 1 FROM method_defs WHERE family=old.family);
END;
CREATE TRIGGER IF NOT EXISTS method_erase_file AFTER DELETE ON assets BEGIN
 DELETE FROM route_notes WHERE id IN (SELECT note FROM method_defs WHERE asset=old.id);
END;
CREATE TRIGGER IF NOT EXISTS method_erase_trial AFTER DELETE ON trials BEGIN
 DELETE FROM route_notes WHERE id IN (SELECT note FROM method_defs WHERE trial=old.id);
END;
CREATE TRIGGER IF NOT EXISTS method_usage AFTER INSERT ON method_turns BEGIN
 INSERT INTO history_events(turn,kind,ref) VALUES(new.turn,'method',new.note);
END;

CREATE TRIGGER IF NOT EXISTS method_read AFTER UPDATE OF opened ON method_turns
 WHEN old.opened IS NULL AND new.opened IS NOT NULL BEGIN
 INSERT INTO history_events(turn,kind,ref,version) VALUES(new.turn,'method',new.note,1);
END;
CREATE TRIGGER IF NOT EXISTS method_considered AFTER UPDATE OF decision ON method_turns
 WHEN old.decision IS NULL AND new.decision IS NOT NULL BEGIN
 INSERT INTO history_events(turn,kind,ref,version) VALUES(new.turn,'method',new.note,2);
END;
CREATE TRIGGER IF NOT EXISTS method_outcome AFTER UPDATE OF effect ON method_turns
 WHEN old.effect IS NULL AND new.effect IS NOT NULL BEGIN
 INSERT INTO history_events(turn,kind,ref,version) VALUES(new.turn,'method',new.note,3);
END;
CREATE TRIGGER IF NOT EXISTS method_evaluation AFTER INSERT ON method_reviews
 WHEN new.turn IS NOT NULL BEGIN
 INSERT INTO history_events(turn,kind,ref,version) VALUES(new.turn,'method',new.note,10+new.revision);
END;
