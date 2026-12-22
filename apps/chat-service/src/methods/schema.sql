-- The complete method is never included in the short route index.
CREATE TABLE method_defs(
 note INTEGER PRIMARY KEY, family INTEGER NOT NULL, version INTEGER NOT NULL, parent INTEGER,
 asset INTEGER, trial INTEGER, kind TEXT NOT NULL, fingerprint TEXT NOT NULL, body TEXT NOT NULL,
 UNIQUE(family,version));
CREATE INDEX method_asset ON method_defs(asset);
CREATE INDEX method_trial ON method_defs(trial);
CREATE TABLE method_state(
 family INTEGER PRIMARY KEY, revision INTEGER NOT NULL DEFAULT 0,
 active INTEGER NOT NULL DEFAULT 0, previous INTEGER NOT NULL DEFAULT 0,
 policy TEXT NOT NULL DEFAULT 'candidate');
CREATE TABLE method_turns(
 turn INTEGER NOT NULL, note INTEGER NOT NULL, revision INTEGER NOT NULL,
 hint TEXT NOT NULL DEFAULT '', opened INTEGER, applied INTEGER, skipped INTEGER,
 decision TEXT, effect TEXT, created INTEGER NOT NULL DEFAULT(unixepoch()),
 PRIMARY KEY(turn,note)) WITHOUT ROWID;
CREATE INDEX method_uses ON method_turns(note,turn DESC);
CREATE TABLE method_reviews(
 family INTEGER NOT NULL, revision INTEGER NOT NULL, note INTEGER NOT NULL, turn INTEGER,
 feedback TEXT NOT NULL, device TEXT NOT NULL, created INTEGER NOT NULL DEFAULT(unixepoch()),
 PRIMARY KEY(family,revision)) WITHOUT ROWID;
CREATE INDEX method_latest_review ON method_reviews(note,turn,revision DESC);
-- Keep only the fact that a revision was challenged if the underlying
-- attempt disappears. A lost source is never proof of a successful retest.
CREATE TABLE method_challenges(
 note INTEGER NOT NULL,revision INTEGER NOT NULL,
 PRIMARY KEY(note,revision)) WITHOUT ROWID;
CREATE TRIGGER method_challenge AFTER INSERT ON method_reviews
 WHEN NEW.feedback IN ('failed','wrong','missed') BEGIN
 INSERT INTO method_challenges VALUES(NEW.note,NEW.revision);
END;
CREATE VIEW method_cases AS
 SELECT m.note,c.note AS original,c.revision,v.turn
 FROM method_defs m JOIN method_challenges c ON c.note IN (
     WITH RECURSIVE lineage(id) AS (
       SELECT m.note UNION
       SELECT d.parent FROM lineage a JOIN method_defs d ON d.note=a.id WHERE d.parent IS NOT NULL
     ) SELECT id FROM lineage)
 LEFT JOIN method_reviews v ON v.family=m.family AND v.revision=c.revision AND v.note=c.note;
CREATE VIEW available_methods AS
 SELECT n.id,n.room,n.turn,n.project,n.created,n.document,m.family,m.version,m.parent,m.asset,m.trial,m.kind,
    m.fingerprint,m.body,s.revision,s.active,s.previous,s.policy
 FROM method_defs m JOIN route_notes n ON n.id=m.note JOIN method_state s ON m.family=s.family
 JOIN rooms r ON r.id=n.room AND r.project=n.project AND r.folder='inbox'
 JOIN turns t ON t.seq=n.turn AND t.room=n.room AND t.state='complete'
 WHERE NOT EXISTS(SELECT 1 FROM project_folders WHERE room=r.id)
 AND NOT EXISTS(SELECT 1 FROM stale_personal p WHERE p.turn=n.turn)
 AND NOT EXISTS(SELECT 1 FROM change_steps c WHERE c.turn=n.turn AND c.stale)
 AND (n.project=0 OR EXISTS(SELECT 1 FROM project_state ps WHERE ps.project=n.project AND ps.folder='inbox'));
-- Only the local comparison runner needs to match the supplied question.
-- Tombstoned and out-of-scope uses cannot be claimed as reproductions.
CREATE VIEW method_replay_sources AS
 SELECT m.id AS note,t.seq AS turn,t.prompt
 FROM available_methods m JOIN rooms r ON r.project=m.project AND r.folder='inbox'
 JOIN turns t ON t.room=r.id AND t.state='complete'
 WHERE (r.id=m.room OR r.id NOT IN (SELECT room FROM local_context))
 AND NOT EXISTS(SELECT 1 FROM stale_personal p WHERE p.turn=t.seq)
 AND NOT EXISTS(SELECT 1 FROM unavailable_senders s WHERE s.turn=t.seq)
 AND NOT EXISTS(SELECT 1 FROM project_folders WHERE room=r.id);
CREATE VIEW method_replay_inputs AS
 SELECT c.note,c.revision,c.turn,t.prompt
 FROM method_cases c JOIN method_replay_sources t ON c.note=t.note AND t.turn=c.turn;
CREATE TRIGGER method_close_turn AFTER DELETE ON turns BEGIN
 DELETE FROM method_turns WHERE turn=old.seq;
 DELETE FROM method_reviews WHERE turn=old.seq;
END;
CREATE TRIGGER method_forget_turn AFTER INSERT ON stale_personal BEGIN
 DELETE FROM method_turns WHERE turn=new.turn;
 DELETE FROM method_reviews WHERE turn=new.turn;
END;
CREATE TRIGGER method_close_record AFTER DELETE ON route_notes BEGIN
 DELETE FROM method_defs WHERE note=old.id;
END;
CREATE TRIGGER method_forget_record AFTER DELETE ON method_defs BEGIN
 DELETE FROM bindings WHERE room IN
    (SELECT t.room FROM turns t JOIN method_turns u ON u.turn=t.seq WHERE u.note=old.note);
 DELETE FROM history_events WHERE kind='method' AND ref=old.note;
 DELETE FROM method_turns WHERE note=old.note;
 DELETE FROM method_reviews WHERE note=old.note;
 DELETE FROM method_challenges WHERE note=old.note;
 UPDATE method_state SET active=0,policy='off',revision=revision+1 WHERE active=old.note;
 UPDATE method_state SET previous=0 WHERE previous=old.note;
 DELETE FROM method_state WHERE family=old.family AND NOT EXISTS(SELECT 1 FROM method_defs WHERE family=old.family);
END;
CREATE TRIGGER method_erase_file AFTER DELETE ON assets BEGIN
 DELETE FROM route_notes WHERE id IN (SELECT note FROM method_defs WHERE asset=old.id);
END;
CREATE TRIGGER method_erase_trial AFTER DELETE ON trials BEGIN
 DELETE FROM route_notes WHERE id IN (SELECT note FROM method_defs WHERE trial=old.id);
END;
CREATE TRIGGER method_usage AFTER INSERT ON method_turns BEGIN
 INSERT INTO history_events(turn,kind,ref) VALUES(new.turn,'method',new.note);
END;

CREATE TRIGGER method_read AFTER UPDATE OF opened ON method_turns
 WHEN old.opened IS NULL AND new.opened IS NOT NULL BEGIN
 INSERT INTO history_events(turn,kind,ref,version) VALUES(new.turn,'method',new.note,1);
END;
CREATE TRIGGER method_considered AFTER UPDATE OF decision ON method_turns
 WHEN old.decision IS NULL AND new.decision IS NOT NULL BEGIN
 INSERT INTO history_events(turn,kind,ref,version) VALUES(new.turn,'method',new.note,2);
END;
CREATE TRIGGER method_outcome AFTER UPDATE OF effect ON method_turns
 WHEN old.effect IS NULL AND new.effect IS NOT NULL BEGIN
 INSERT INTO history_events(turn,kind,ref,version) VALUES(new.turn,'method',new.note,3);
END;
CREATE TRIGGER method_evaluation AFTER INSERT ON method_reviews
 WHEN new.turn IS NOT NULL BEGIN
 INSERT INTO history_events(turn,kind,ref,version) VALUES(new.turn,'method',new.note,10+new.revision);
END;

-- Only the operator's local comparison tool writes these rows. A pasted reply
-- or a dynamic tool call cannot publish a score. Raw cases stay outside chat.

CREATE TABLE method_exams(
 id INTEGER PRIMARY KEY AUTOINCREMENT, note INTEGER NOT NULL, fingerprint TEXT NOT NULL,
 version INTEGER NOT NULL, service TEXT NOT NULL, model TEXT NOT NULL,
 receipt TEXT NOT NULL UNIQUE, held INTEGER NOT NULL, improved INTEGER NOT NULL,
 errors INTEGER NOT NULL, summary TEXT NOT NULL CHECK(json_valid(summary)),
 created INTEGER NOT NULL DEFAULT(unixepoch()));
CREATE INDEX method_reports ON method_exams(note,id DESC);
CREATE TABLE method_retests(
 exam INTEGER NOT NULL,revision INTEGER NOT NULL,
 PRIMARY KEY(exam,revision)) WITHOUT ROWID;
CREATE TRIGGER method_drop_retests AFTER DELETE ON method_exams BEGIN
 DELETE FROM method_retests WHERE exam=OLD.id;
END;
CREATE TABLE method_seen(
 digest TEXT PRIMARY KEY, first_seen INTEGER NOT NULL DEFAULT(unixepoch())) WITHOUT ROWID;
CREATE TRIGGER method_erase_exams AFTER DELETE ON method_defs BEGIN
 DELETE FROM method_exams WHERE note=old.note;
END;
CREATE TRIGGER method_renew AFTER INSERT ON method_exams
WHEN EXISTS(SELECT 1 FROM method_state WHERE active=new.note AND policy='project') BEGIN
 UPDATE method_state SET revision=revision+1,policy='trial' WHERE active=new.note;
 INSERT INTO method_reviews(family,revision,note,feedback,device)
 SELECT family,revision,new.note,
     CASE WHEN new.errors>0 OR new.improved<1 OR new.held<3 THEN 'regression' ELSE 'recheck' END,
     'local-check' FROM method_state WHERE active=new.note;
 INSERT INTO route_choices(note,rev,preference,device)
 SELECT new.note,revision,1,'local-check' FROM method_state WHERE active=new.note;
 DELETE FROM bindings WHERE room IN (SELECT t.room FROM method_turns u JOIN turns t ON t.seq=u.turn
     WHERE u.note=new.note);
END;
