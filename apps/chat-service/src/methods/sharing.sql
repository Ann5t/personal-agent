-- A portable lesson is offered by the owner of the original card. An
-- ordinary "use in this project" never expands this boundary.
CREATE TABLE portable_methods(note INTEGER PRIMARY KEY,exam INTEGER NOT NULL,device TEXT NOT NULL,stamp INTEGER NOT NULL);
CREATE TABLE method_questions(
 asked INTEGER PRIMARY KEY,note INTEGER NOT NULL,stamp INTEGER NOT NULL,exam INTEGER NOT NULL,
 destination INTEGER NOT NULL,topic INTEGER NOT NULL,signal TEXT NOT NULL,
 last_question INTEGER NOT NULL,answer INTEGER UNIQUE,mode TEXT,opened INTEGER,applied INTEGER,decision TEXT,effect TEXT);
CREATE INDEX method_dest ON method_questions(destination,note,asked DESC);
CREATE INDEX method_from ON method_questions(note,applied);
CREATE TABLE method_clarifications(turn INTEGER PRIMARY KEY,asked INTEGER NOT NULL);
CREATE TABLE method_tastes(note INTEGER,turn INTEGER,choice TEXT NOT NULL,revision INTEGER NOT NULL,PRIMARY KEY(note,turn)) WITHOUT ROWID;
CREATE VIEW current_portable AS
 SELECT m.*,p.stamp AS sharing,p.exam FROM portable_methods p JOIN available_methods m ON m.id=p.note
 JOIN devices d ON d.id=p.device AND NOT d.revoked
 WHERE m.project>0 AND m.active=m.id AND m.policy IN ('trial','project')
 AND NOT EXISTS(SELECT 1 FROM local_context c WHERE c.room=m.room)
 AND NOT EXISTS(SELECT 1 FROM change_steps s WHERE s.turn=m.turn AND s.late)
 AND p.exam=(SELECT max(id) FROM method_exams WHERE note=p.note);
CREATE TRIGGER unshare_scope AFTER UPDATE OF active,policy ON method_state
 WHEN OLD.active!=NEW.active OR NEW.policy='off' OR OLD.policy='project' AND NEW.policy='trial' BEGIN
 DELETE FROM portable_methods WHERE note=OLD.active;
END;
CREATE TRIGGER unshare_results AFTER INSERT ON method_exams BEGIN
 DELETE FROM portable_methods WHERE note=NEW.note;
END;
CREATE TRIGGER unshare_error AFTER INSERT ON method_challenges BEGIN
 DELETE FROM portable_methods WHERE note=NEW.note;
END;
CREATE TRIGGER unshare_owner AFTER UPDATE OF revoked ON devices WHEN NEW.revoked BEGIN
 DELETE FROM portable_methods WHERE device=NEW.id;
END;
CREATE TRIGGER unshare_card AFTER DELETE ON method_defs BEGIN
 DELETE FROM portable_methods WHERE note=OLD.note;
 DELETE FROM method_questions WHERE note=OLD.note;
 DELETE FROM method_tastes WHERE note=OLD.note;
END;
CREATE TRIGGER unshare_clear AFTER DELETE ON portable_methods BEGIN
 DELETE FROM bindings WHERE room IN(
  SELECT t.room FROM method_questions q JOIN turns t ON q.asked=t.seq WHERE q.note=OLD.note);
 DELETE FROM method_questions WHERE note=OLD.note AND applied IS NULL;
END;
CREATE TRIGGER unshare_incomplete AFTER UPDATE OF state ON turns WHEN NEW.state IN ('failed','interrupted') BEGIN
 DELETE FROM method_questions WHERE asked=NEW.seq;
END;
CREATE TRIGGER unshare_turn AFTER DELETE ON turns BEGIN
 DELETE FROM method_questions WHERE asked=OLD.seq OR answer=OLD.seq;
 DELETE FROM method_tastes WHERE turn=OLD.seq;
 DELETE FROM method_clarifications WHERE turn=OLD.seq;
END;
CREATE TRIGGER unshare_prior AFTER INSERT ON stale_personal BEGIN
 DELETE FROM method_questions WHERE asked=NEW.turn OR answer=NEW.turn;
 DELETE FROM method_tastes WHERE turn=NEW.turn;
 DELETE FROM method_clarifications WHERE turn=NEW.turn;
END;
CREATE TRIGGER unshare_clarifications AFTER DELETE ON method_questions BEGIN
 DELETE FROM method_clarifications WHERE asked=OLD.asked;
END;
