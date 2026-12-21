-- This release creates the complete schema once, in a single transaction.
-- Other preview packages must reject this file, including ones predating runtime.
PRAGMA user_version=5;
CREATE TABLE runtime(
    id INTEGER PRIMARY KEY CHECK(id=1),
    service TEXT NOT NULL,
    model TEXT NOT NULL,
    restore_review TEXT
);
CREATE TABLE nav_order(item INTEGER PRIMARY KEY, position INTEGER NOT NULL);
CREATE TABLE rooms(
    id INTEGER PRIMARY KEY, remote TEXT UNIQUE NOT NULL, title TEXT NOT NULL,
    folder TEXT NOT NULL DEFAULT 'inbox', last_seq INTEGER NOT NULL DEFAULT 0,
    project INTEGER NOT NULL DEFAULT 0, reader INTEGER NOT NULL DEFAULT 0);
CREATE TABLE turns(
    seq INTEGER PRIMARY KEY, prompt TEXT NOT NULL, reply TEXT NOT NULL DEFAULT '',
    state TEXT NOT NULL CHECK(state IN ('running','complete','interrupted','failed')),
    room INTEGER NOT NULL);
CREATE INDEX turns_room ON turns(room,seq);
CREATE INDEX running_turns ON turns(seq) WHERE state='running';
CREATE TABLE focus(id INTEGER NOT NULL, project INTEGER NOT NULL DEFAULT 0);
INSERT INTO focus VALUES(0,0);
CREATE TABLE projects(id INTEGER PRIMARY KEY,name TEXT NOT NULL);
CREATE TABLE assets(
    id INTEGER PRIMARY KEY,project INTEGER NOT NULL,room INTEGER,turn INTEGER,name TEXT NOT NULL,
    bytes INTEGER NOT NULL DEFAULT 0,kind TEXT NOT NULL DEFAULT 'loading',content TEXT NOT NULL DEFAULT '',
    sections INTEGER NOT NULL DEFAULT 0, pages INTEGER NOT NULL DEFAULT 0);
CREATE TABLE parts(asset INTEGER NOT NULL,idx INTEGER PRIMARY KEY,data BLOB NOT NULL);
CREATE INDEX parts_by_asset ON parts(asset,idx);
CREATE INDEX assets_by_owner ON assets(project,room,turn);
CREATE INDEX pending_uploads ON assets(id) WHERE kind='loading';
CREATE TABLE passages(
    asset INTEGER NOT NULL, part INTEGER NOT NULL, page INTEGER NOT NULL, line INTEGER NOT NULL,
    body TEXT NOT NULL, folded TEXT NOT NULL, PRIMARY KEY(asset,part)) WITHOUT ROWID;
CREATE TABLE material_ids(id INTEGER PRIMARY KEY AUTOINCREMENT);
CREATE TABLE uploads(asset INTEGER PRIMARY KEY, device TEXT NOT NULL, digest TEXT NOT NULL);
CREATE INDEX uploads_digest ON uploads(digest,asset);
-- Preserve existing ids for direct citations. For discovery/search prefer
-- a readable copy, then the oldest original in this project.
CREATE VIEW repeated_material AS
SELECT asset FROM (
  SELECT u.asset,row_number() OVER (
    PARTITION BY a.project,u.digest ORDER BY (a.kind='text') DESC,a.id
  ) AS position
  FROM uploads u JOIN assets a ON a.id=u.asset
  WHERE a.room IS NULL AND a.kind!='loading'
) WHERE position>1;
CREATE TRIGGER remove_upload AFTER DELETE ON assets BEGIN DELETE FROM uploads WHERE asset=OLD.id; END;
CREATE TABLE material_reads(turn INTEGER NOT NULL,chars INTEGER NOT NULL);
CREATE TABLE material_spans(turn INTEGER NOT NULL,asset INTEGER NOT NULL,first INTEGER NOT NULL,last INTEGER NOT NULL,kind TEXT NOT NULL DEFAULT 'position',PRIMARY KEY(turn,asset,kind,first,last)) WITHOUT ROWID;
CREATE TABLE drafts_owner(asset INTEGER PRIMARY KEY,device TEXT NOT NULL);
CREATE TRIGGER remove_owner AFTER DELETE ON assets BEGIN DELETE FROM drafts_owner WHERE asset=OLD.id; END;
CREATE TABLE waiting(id INTEGER PRIMARY KEY AUTOINCREMENT,room INTEGER NOT NULL,body TEXT NOT NULL);
CREATE TABLE devices(id TEXT PRIMARY KEY,kind TEXT NOT NULL,last_attach INTEGER NOT NULL,revoked INTEGER NOT NULL DEFAULT 0);
CREATE TABLE reading(room INTEGER PRIMARY KEY,offset REAL,depth INTEGER,anchor TEXT,ratio REAL);
CREATE TABLE actions(key TEXT PRIMARY KEY,room INTEGER NOT NULL);
CREATE TABLE seen(device TEXT,room INTEGER,seq INTEGER,PRIMARY KEY(device,room));
CREATE INDEX seen_by_room ON seen(room,seq);
