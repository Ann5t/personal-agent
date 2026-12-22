-- The model connection is the only writer of account snapshots. Other
-- connections may spend a single allowance in the same write transaction.
CREATE TABLE quota_runtime(
 id INTEGER PRIMARY KEY CHECK(id=1),book TEXT NOT NULL DEFAULT '{}',
 beat INTEGER NOT NULL DEFAULT 0,busy INTEGER NOT NULL DEFAULT 1,
 resource_ok INTEGER NOT NULL DEFAULT 0,blocked INTEGER NOT NULL DEFAULT 0,
 reason TEXT NOT NULL DEFAULT '',refresh INTEGER NOT NULL DEFAULT 0,scope TEXT NOT NULL DEFAULT '');
INSERT OR IGNORE INTO quota_runtime(id) VALUES(1);
CREATE TABLE quota_policy(
 account TEXT PRIMARY KEY, floor INTEGER NOT NULL CHECK(floor BETWEEN 0 AND 100),revision INTEGER NOT NULL);
CREATE TABLE quota_workers(
 key TEXT PRIMARY KEY,project INTEGER NOT NULL,rev INTEGER NOT NULL,asset INTEGER NOT NULL,
 opened INTEGER NOT NULL DEFAULT(unixepoch()),started INTEGER NOT NULL DEFAULT 0);
CREATE TABLE quota_calls(
 ticket TEXT PRIMARY KEY,owner TEXT NOT NULL,mode TEXT NOT NULL,category TEXT NOT NULL,
 bytes INTEGER NOT NULL,state TEXT NOT NULL,account TEXT NOT NULL,opened INTEGER NOT NULL,
 closed INTEGER,isolated INTEGER NOT NULL DEFAULT 1,usage TEXT);
CREATE INDEX quota_live ON quota_calls(account,state);
CREATE INDEX quota_sent_mode ON quota_calls(mode) WHERE state='sent';
CREATE INDEX quota_unsettled ON quota_calls(account,ticket) WHERE state!='settled';
CREATE INDEX quota_receipts ON quota_calls(owner,state);
CREATE TABLE quota_holds(
 ticket TEXT NOT NULL,bucket TEXT NOT NULL,label TEXT NOT NULL,length INTEGER NOT NULL,
 resets INTEGER NOT NULL,initial REAL NOT NULL,points REAL NOT NULL,
 PRIMARY KEY(ticket,bucket,label)) WITHOUT ROWID;
CREATE TABLE quota_samples(
 ticket TEXT NOT NULL,account TEXT NOT NULL,bucket TEXT NOT NULL,label TEXT NOT NULL,length INTEGER NOT NULL,
 category TEXT NOT NULL,bytes INTEGER NOT NULL,points REAL NOT NULL,
 observed INTEGER NOT NULL,
 PRIMARY KEY(ticket,bucket,label,length)) WITHOUT ROWID;
CREATE INDEX quota_recent ON quota_samples(account,bucket,length,observed);
-- Aggregate ordinary demand survives overlapping calls. A delta belongs
-- to the account window once, never to one guessed call per worker.
CREATE TABLE quota_demand(
 account TEXT NOT NULL,bucket TEXT NOT NULL,label TEXT NOT NULL,length INTEGER NOT NULL,
 resets INTEGER NOT NULL,observed INTEGER NOT NULL,mark REAL NOT NULL,points REAL NOT NULL,
 PRIMARY KEY(account,bucket,label,length,resets)) WITHOUT ROWID;
-- Private, temporary checkpoints. Only verified local decisions are reusable,
-- never actions or network results. A revision or account change invalidates them.
CREATE TABLE review_progress(
 project INTEGER,asset INTEGER,rev INTEGER NOT NULL,account TEXT NOT NULL,page TEXT,
 decision TEXT NOT NULL,owner TEXT NOT NULL,started INTEGER NOT NULL,
 PRIMARY KEY(project,asset,page)) WITHOUT ROWID;
CREATE TRIGGER progress_revoke AFTER UPDATE OF revision,allowed ON follows BEGIN
 DELETE FROM review_progress WHERE project=NEW.project;
END;
CREATE TRIGGER progress_forget AFTER DELETE ON follows BEGIN
 DELETE FROM review_progress WHERE project=OLD.project;
END;
CREATE TRIGGER progress_completed AFTER UPDATE OF state ON source_tasks WHEN NEW.state NOT IN ('review','stalled') BEGIN
 DELETE FROM review_progress WHERE asset=OLD.asset;
END;
CREATE TRIGGER progress_removed AFTER DELETE ON turns BEGIN
 DELETE FROM review_progress WHERE project=(SELECT project FROM rooms WHERE id=OLD.room);
END;
CREATE TRIGGER progress_file AFTER DELETE ON assets BEGIN
 DELETE FROM review_progress WHERE project=OLD.project OR asset=OLD.id;
END;
CREATE TABLE quota_deferred(
 project INTEGER NOT NULL,asset INTEGER NOT NULL,reason TEXT NOT NULL,
 category TEXT NOT NULL,bytes INTEGER NOT NULL,rev INTEGER NOT NULL,
 checked INTEGER NOT NULL DEFAULT(unixepoch()), PRIMARY KEY(project,asset));
CREATE TRIGGER quota_remove_file AFTER DELETE ON assets BEGIN
 DELETE FROM quota_deferred WHERE asset=OLD.id;
END;
CREATE TRIGGER quota_remove_project AFTER DELETE ON projects BEGIN
 DELETE FROM quota_deferred WHERE project=OLD.id;
 DELETE FROM review_progress WHERE project=OLD.id;
END;
CREATE TRIGGER quota_change_grant AFTER UPDATE OF allowed ON follows BEGIN
 DELETE FROM quota_deferred WHERE project=NEW.project;
END;
CREATE TRIGGER quota_end_turn AFTER UPDATE OF state ON turns
 WHEN OLD.state='running' AND NEW.state!='running' BEGIN
 UPDATE quota_calls SET closed=unixepoch(), state=CASE WHEN NEW.state='complete' THEN 'spent' ELSE 'unknown' END
 WHERE ticket='turn/'||NEW.seq AND state='sent';
END;
CREATE TRIGGER quota_end_side AFTER UPDATE OF state ON margin_posts
 WHEN OLD.state='running' AND NEW.state!='running' BEGIN
 UPDATE quota_calls SET closed=unixepoch(), state=CASE WHEN NEW.state='complete' THEN 'spent' ELSE 'unknown' END
 WHERE ticket='side/'||NEW.id AND state='sent';
END;
CREATE TRIGGER quota_end_check AFTER UPDATE OF ended ON work_steps
 WHEN NEW.ended IS NOT NULL AND OLD.ended IS NULL BEGIN
 UPDATE quota_calls SET closed=unixepoch(),state=CASE WHEN NEW.state='done' THEN 'spent' ELSE 'unknown' END
 WHERE ticket='check/'||NEW.id AND state='sent';
END;
CREATE TRIGGER quota_drop_check AFTER DELETE ON work_steps BEGIN
 UPDATE quota_calls SET closed=unixepoch(),state='unknown' WHERE ticket='check/'||OLD.id AND state='sent';
END;
CREATE TRIGGER quota_drop_turn AFTER DELETE ON turns BEGIN
 UPDATE quota_calls SET closed=unixepoch(),state='unknown' WHERE ticket='turn/'||OLD.seq AND state='sent';
END;
CREATE TRIGGER quota_drop_side AFTER DELETE ON margin_posts BEGIN
 UPDATE quota_calls SET closed=unixepoch(),state='unknown' WHERE ticket='side/'||OLD.id AND state='sent';
END;
CREATE TRIGGER quota_no_worker AFTER DELETE ON quota_workers BEGIN
 UPDATE quota_calls SET state='unknown',closed=unixepoch() WHERE owner=OLD.key AND state='sent';
END;
