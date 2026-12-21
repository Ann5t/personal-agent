-- The model connection is the only writer of account snapshots. Other
-- connections may spend a single allowance in the same write transaction.
CREATE TABLE IF NOT EXISTS quota_runtime(
 id INTEGER PRIMARY KEY CHECK(id=1),book TEXT NOT NULL DEFAULT '{}',
 beat INTEGER NOT NULL DEFAULT 0,busy INTEGER NOT NULL DEFAULT 1,
 resource_ok INTEGER NOT NULL DEFAULT 0,blocked INTEGER NOT NULL DEFAULT 0,
 reason TEXT NOT NULL DEFAULT '',refresh INTEGER NOT NULL DEFAULT 0,scope TEXT NOT NULL DEFAULT '');
INSERT OR IGNORE INTO quota_runtime(id) VALUES(1);
CREATE TABLE IF NOT EXISTS quota_policy(
 account TEXT PRIMARY KEY, floor INTEGER NOT NULL CHECK(floor BETWEEN 0 AND 100),revision INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS quota_workers(
 key TEXT PRIMARY KEY,project INTEGER NOT NULL,rev INTEGER NOT NULL,asset INTEGER NOT NULL,
 opened INTEGER NOT NULL DEFAULT(unixepoch()));
CREATE TABLE IF NOT EXISTS quota_calls(
 ticket TEXT PRIMARY KEY,owner TEXT NOT NULL,mode TEXT NOT NULL,category TEXT NOT NULL,
 bytes INTEGER NOT NULL,state TEXT NOT NULL,account TEXT NOT NULL,opened INTEGER NOT NULL,
 closed INTEGER,isolated INTEGER NOT NULL DEFAULT 1,usage TEXT);
CREATE INDEX IF NOT EXISTS quota_live ON quota_calls(account,state);
CREATE INDEX IF NOT EXISTS quota_sent_mode ON quota_calls(mode) WHERE state='sent';
CREATE INDEX IF NOT EXISTS quota_unsettled ON quota_calls(account,ticket) WHERE state!='settled';
CREATE INDEX IF NOT EXISTS quota_receipts ON quota_calls(owner,state);
CREATE TABLE IF NOT EXISTS quota_holds(
 ticket TEXT NOT NULL,bucket TEXT NOT NULL,label TEXT NOT NULL,length INTEGER NOT NULL,
 resets INTEGER NOT NULL,initial REAL NOT NULL,points REAL NOT NULL,
 PRIMARY KEY(ticket,bucket,label)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS quota_samples(
 ticket TEXT NOT NULL,account TEXT NOT NULL,bucket TEXT NOT NULL,label TEXT NOT NULL,length INTEGER NOT NULL,
 category TEXT NOT NULL,bytes INTEGER NOT NULL,points REAL NOT NULL,
 observed INTEGER NOT NULL,ordinary INTEGER NOT NULL,
 PRIMARY KEY(ticket,bucket,label,length)) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS quota_recent ON quota_samples(account,bucket,length,observed);
CREATE TABLE IF NOT EXISTS quota_deferred(
 project INTEGER NOT NULL,asset INTEGER NOT NULL,reason TEXT NOT NULL,
 category TEXT NOT NULL,bytes INTEGER NOT NULL,rev INTEGER NOT NULL,
 checked INTEGER NOT NULL DEFAULT(unixepoch()), PRIMARY KEY(project,asset));
CREATE TRIGGER IF NOT EXISTS quota_remove_file AFTER DELETE ON assets BEGIN
 DELETE FROM quota_deferred WHERE asset=OLD.id;
END;
CREATE TRIGGER IF NOT EXISTS quota_remove_project AFTER DELETE ON projects BEGIN
 DELETE FROM quota_deferred WHERE project=OLD.id;
END;
CREATE TRIGGER IF NOT EXISTS quota_change_grant AFTER UPDATE OF allowed ON follows BEGIN
 DELETE FROM quota_deferred WHERE project=NEW.project;
END;
CREATE TRIGGER IF NOT EXISTS quota_end_turn AFTER UPDATE OF state ON turns
 WHEN OLD.state='running' AND NEW.state!='running' BEGIN
 UPDATE quota_calls SET closed=unixepoch(), state=CASE WHEN NEW.state='complete' THEN 'spent' ELSE 'unknown' END
 WHERE ticket='turn/'||NEW.seq AND state='sent';
END;
CREATE TRIGGER IF NOT EXISTS quota_end_side AFTER UPDATE OF state ON margin_posts
 WHEN OLD.state='running' AND NEW.state!='running' BEGIN
 UPDATE quota_calls SET closed=unixepoch(), state=CASE WHEN NEW.state='complete' THEN 'spent' ELSE 'unknown' END
 WHERE ticket='side/'||NEW.id AND state='sent';
END;
CREATE TRIGGER IF NOT EXISTS quota_end_check AFTER UPDATE OF ended ON work_steps
 WHEN NEW.ended IS NOT NULL AND OLD.ended IS NULL BEGIN
 UPDATE quota_calls SET closed=unixepoch(),state=CASE WHEN NEW.state='done' THEN 'spent' ELSE 'unknown' END
 WHERE ticket='check/'||NEW.id AND state='sent';
END;
CREATE TRIGGER IF NOT EXISTS quota_drop_check AFTER DELETE ON work_steps BEGIN
 UPDATE quota_calls SET closed=unixepoch(),state='unknown' WHERE ticket='check/'||OLD.id AND state='sent';
END;
CREATE TRIGGER IF NOT EXISTS quota_drop_turn AFTER DELETE ON turns BEGIN
 UPDATE quota_calls SET closed=unixepoch(),state='unknown' WHERE ticket='turn/'||OLD.seq AND state='sent';
END;
CREATE TRIGGER IF NOT EXISTS quota_drop_side AFTER DELETE ON margin_posts BEGIN
 UPDATE quota_calls SET closed=unixepoch(),state='unknown' WHERE ticket='side/'||OLD.id AND state='sent';
END;
CREATE TRIGGER IF NOT EXISTS quota_no_worker AFTER DELETE ON quota_workers BEGIN
 UPDATE quota_calls SET state='unknown',closed=unixepoch() WHERE owner=OLD.key AND state='sent';
END;
-- No old observation or worker owns the next process. Work that might
-- already have cost something retains its hold until a fresh reading.
UPDATE quota_runtime SET book='{}',beat=0,busy=1,resource_ok=0,blocked=0,reason='',refresh=0,scope='';
DELETE FROM quota_workers;
UPDATE quota_calls SET state='unknown',closed=unixepoch() WHERE state='sent';
