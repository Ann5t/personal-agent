-- One original request, many independent chat entries. The revision is
-- local to the document; a file name never identifies a task or an entry.
CREATE TABLE documents(
 id INTEGER PRIMARY KEY AUTOINCREMENT, project INTEGER NOT NULL, source INTEGER NOT NULL,
 goal TEXT NOT NULL, version INTEGER NOT NULL DEFAULT 0, high INTEGER NOT NULL DEFAULT 0,
 created INTEGER NOT NULL DEFAULT(unixepoch()), UNIQUE(source,goal));
CREATE INDEX documents_scope ON documents(project,id);
CREATE TABLE document_versions(
 doc INTEGER, version INTEGER, author INTEGER NOT NULL, detail TEXT NOT NULL, pages INTEGER NOT NULL,
 created INTEGER NOT NULL DEFAULT(unixepoch()),PRIMARY KEY(doc,version)) WITHOUT ROWID;
CREATE TABLE document_links(
 doc INTEGER, turn INTEGER, version INTEGER NOT NULL, reason TEXT NOT NULL,
 PRIMARY KEY(doc,turn,version)) WITHOUT ROWID;
CREATE INDEX document_origins ON document_links(turn,doc);
-- Text is stored only when the corresponding part actually changes. The
-- insertion anchor stays even after a deletion, preserving sibling order.
CREATE TABLE document_edits(
 doc INTEGER, part INTEGER, version INTEGER, anchor INTEGER NOT NULL,
 kind TEXT NOT NULL, body TEXT NOT NULL, kept INTEGER NOT NULL,
 owner INTEGER NOT NULL, PRIMARY KEY(doc,part,version)) WITHOUT ROWID;
CREATE INDEX document_edits_by_version ON document_edits(doc,version);
CREATE TABLE document_reviews(
 id INTEGER PRIMARY KEY AUTOINCREMENT,doc INTEGER NOT NULL,part INTEGER NOT NULL,version INTEGER NOT NULL,
 based INTEGER NOT NULL,proposed TEXT NOT NULL,reason TEXT NOT NULL,seen INTEGER NOT NULL,
 decision INTEGER);
CREATE INDEX document_pending ON document_reviews(doc,decision,id);
CREATE TABLE document_prints(doc INTEGER,version INTEGER,sha TEXT NOT NULL,pages INTEGER NOT NULL,bytes INTEGER NOT NULL,
 created INTEGER NOT NULL DEFAULT(unixepoch()),PRIMARY KEY(doc,version)) WITHOUT ROWID;
CREATE TABLE document_reads(turn INTEGER,doc INTEGER,version INTEGER,part INTEGER,
 PRIMARY KEY(turn,doc,version,part)) WITHOUT ROWID;
-- An edit named in the current owner request is being prepared. Pure
-- reviews and searches must not delay publication.
CREATE TABLE document_intents(doc INTEGER,turn INTEGER,request TEXT NOT NULL,
 PRIMARY KEY(doc,turn)) WITHOUT ROWID;
-- Keep the version that was actually consulted, never its text or the
-- temporary proof of reading used to authorize an update.
CREATE TABLE document_citations(turn INTEGER,doc INTEGER,version INTEGER NOT NULL,
 PRIMARY KEY(turn,doc)) WITHOUT ROWID;
CREATE INDEX document_readers ON document_citations(doc,turn);
CREATE TRIGGER document_close AFTER UPDATE OF state ON turns WHEN NEW.state!='running' BEGIN
 INSERT OR IGNORE INTO document_citations
 SELECT r.turn,r.doc,max(r.version) FROM document_reads r
 WHERE NEW.state='complete' AND r.turn=NEW.seq AND r.part>0
 AND NOT EXISTS(SELECT 1 FROM document_links l WHERE l.doc=r.doc AND l.turn=r.turn)
 GROUP BY r.turn,r.doc;
 DELETE FROM document_reads WHERE turn=NEW.seq;
 DELETE FROM document_intents WHERE turn=NEW.seq;
END;
CREATE TABLE document_requests(origin TEXT,key TEXT,doc INTEGER NOT NULL,version INTEGER NOT NULL,signature TEXT NOT NULL,
 PRIMARY KEY(origin,key)) WITHOUT ROWID;
CREATE INDEX document_receipts ON document_requests(doc,version);
CREATE VIEW document_origins_live AS
 SELECT d.id AS doc,d.project,d.goal,d.source,d.version,t.room
 FROM documents d JOIN history_turns t ON t.seq=d.source AND d.project=t.project
 -- An interrupted reply cannot revoke already saved revisions.
 WHERE NOT t.stale
  AND NOT EXISTS (SELECT 1 FROM document_runs r JOIN document_tasks w ON r.task=w.id
   JOIN document_bases b ON b.run=r.id WHERE r.companion=d.id AND (
    EXISTS (SELECT 1 FROM document_links l WHERE l.doc=w.doc AND l.version<=r.base AND NOT EXISTS(
       SELECT 1 FROM history_turns h WHERE h.seq=l.turn AND h.project=d.project AND NOT h.stale
       AND (h.room=t.room OR NOT EXISTS(SELECT 1 FROM local_context WHERE room IN(h.room,t.room)))))
    OR EXISTS(SELECT 1 FROM history_events m JOIN history_reviews v ON m.id=v.node
        WHERE m.turn=b.turn AND m.kind='user' AND (v.split OR v.correction!=0)
          AND v.id=(SELECT max(id) FROM history_reviews WHERE node=m.id))))
 AND NOT EXISTS (SELECT 1 FROM document_links l WHERE l.doc=d.id AND NOT EXISTS(
   SELECT 1 FROM history_turns x WHERE x.seq=l.turn AND x.project=d.project
   AND NOT x.stale
   AND (x.room=t.room OR NOT EXISTS(SELECT 1 FROM local_context WHERE room IN (t.room,x.room)))));
CREATE VIEW accessible_documents AS
 SELECT d.*,a.id AS entry FROM document_origins_live d JOIN rooms a ON a.project=d.project
 WHERE a.folder IN ('inbox','archive') AND (a.id=d.room OR NOT EXISTS(
   SELECT 1 FROM local_context WHERE room IN (d.room,a.id)));
CREATE VIEW document_entries AS
 SELECT a.*,l.turn,l.version AS linked,l.reason FROM document_links l
 JOIN turns t ON t.seq=l.turn JOIN accessible_documents a ON a.doc=l.doc AND a.entry=t.room
 WHERE l.version=(SELECT max(version) FROM document_links WHERE doc=l.doc AND turn=l.turn);
-- Only the owner's reading surface includes citations. In particular they
-- cannot make a later attachment in this room eligible for automatic edits.
CREATE VIEW document_views AS
 SELECT * FROM document_entries
 UNION ALL
 SELECT a.*,c.turn,c.version,CASE WHEN c.version=a.version THEN '本次查阅'
   ELSE '当时查阅第 '||c.version||' 版' END
 FROM document_citations c JOIN history_turns t ON t.seq=c.turn
 JOIN accessible_documents a ON a.doc=c.doc AND a.entry=t.room
 JOIN prior_reads p ON p.turn=t.seq AND p.source=a.source
 WHERE t.state='complete' AND NOT t.stale;
CREATE TRIGGER document_detach BEFORE DELETE ON turns BEGIN
 DELETE FROM document_reads WHERE turn=OLD.seq;
 DELETE FROM document_citations WHERE turn=OLD.seq;
 DELETE FROM document_intents WHERE turn=OLD.seq;
 DELETE FROM documents WHERE source=OLD.seq;
 -- Rewind only derived revisions. An independent, earlier export survives.
 UPDATE documents SET version=(SELECT max(v.version) FROM document_versions v WHERE v.doc=documents.id
     AND v.version<(SELECT min(version) FROM document_versions WHERE doc=documents.id AND author=OLD.seq))
 WHERE id IN (SELECT doc FROM document_versions WHERE author=OLD.seq);
 DELETE FROM document_links WHERE turn=OLD.seq;
END;
CREATE TRIGGER document_rewind AFTER UPDATE OF version ON documents WHEN NEW.version<OLD.version BEGIN
 DELETE FROM document_versions WHERE doc=OLD.id AND version>NEW.version;
 DELETE FROM document_links WHERE doc=OLD.id AND version>NEW.version;
 DELETE FROM document_citations WHERE doc=OLD.id AND version>NEW.version;
 DELETE FROM document_edits WHERE doc=OLD.id AND version>NEW.version;
 DELETE FROM document_reviews WHERE doc=OLD.id AND version>NEW.version;
 UPDATE document_reviews SET decision=NULL WHERE doc=OLD.id AND decision>NEW.version;
 DELETE FROM document_prints WHERE doc=OLD.id AND version>NEW.version;
 DELETE FROM document_reads WHERE doc=OLD.id;
 DELETE FROM document_requests WHERE doc=OLD.id AND version>NEW.version;
END;
CREATE TRIGGER document_forget AFTER DELETE ON documents BEGIN
 DELETE FROM document_intents WHERE doc=OLD.id;
 DELETE FROM document_versions WHERE doc=OLD.id;
 DELETE FROM document_links WHERE doc=OLD.id;
 DELETE FROM document_citations WHERE doc=OLD.id;
 DELETE FROM document_edits WHERE doc=OLD.id;
 DELETE FROM document_reviews WHERE doc=OLD.id;
 DELETE FROM document_prints WHERE doc=OLD.id;
 DELETE FROM document_reads WHERE doc=OLD.id;
 DELETE FROM document_requests WHERE doc=OLD.id;
END;
