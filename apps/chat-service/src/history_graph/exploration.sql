-- A project may be researched without access to the rest of the account.
-- This separate owner choice expands *reads*, never jobs, labs or the network.
CREATE TABLE exploration_recall(id INTEGER PRIMARY KEY CHECK(id=1),
    enabled INTEGER NOT NULL DEFAULT 0, rev INTEGER NOT NULL DEFAULT 1);
INSERT INTO exploration_recall(id) VALUES(1);
CREATE TABLE research_evidence(path INTEGER,node INTEGER,project INTEGER NOT NULL,
    PRIMARY KEY(path,node)) WITHOUT ROWID;
CREATE INDEX research_by_node ON research_evidence(node,path);
CREATE INDEX research_by_project ON research_evidence(project,path);
CREATE TRIGGER research_purge AFTER DELETE ON research_paths BEGIN
 DELETE FROM research_evidence WHERE path=OLD.id;
END;
CREATE TRIGGER research_withdraw BEFORE DELETE ON research_evidence BEGIN
 INSERT OR IGNORE INTO stale_personal SELECT d.initial FROM discoveries d JOIN research_findings f
     ON d.room=f.room WHERE f.path=OLD.path;
 UPDATE experiments SET state='paused',reason='跟进的原始依据已撤回',control=control+1,rev=rev+1
 WHERE state IN ('queued','running') AND id IN (
    SELECT p.experiment FROM research_findings f JOIN work_items w ON w.room=f.room
    JOIN work_probes p ON p.item=w.id WHERE f.path=OLD.path);
 UPDATE experiments SET state='paused',reason='需重新核对原始依据',control=control+1,rev=rev+1
 WHERE id=(SELECT experiment FROM research_paths WHERE id=OLD.path) AND state IN ('queued','running');
END;
CREATE TRIGGER research_no_origin AFTER DELETE ON history_events BEGIN
 DELETE FROM research_evidence WHERE node=OLD.id;
END;
CREATE TRIGGER research_superseded AFTER INSERT ON history_reviews WHEN NEW.split OR NEW.correction!=0 BEGIN
 DELETE FROM research_evidence WHERE node=NEW.node;
END;
CREATE TRIGGER research_scope AFTER UPDATE OF enabled ON exploration_recall WHEN NEW.enabled!=OLD.enabled BEGIN
 UPDATE follows SET revision=revision+1 WHERE allowed;
 DELETE FROM research_evidence WHERE NOT NEW.enabled AND project!=(SELECT project FROM research_paths WHERE id=path);
END;
CREATE TRIGGER research_scope_off AFTER UPDATE OF allowed ON follows WHEN OLD.allowed AND NOT NEW.allowed BEGIN
 DELETE FROM research_evidence WHERE project=NEW.project AND project!=(SELECT project FROM research_paths WHERE id=path);
END;
CREATE VIEW research_nodes AS SELECT n.*,e.created FROM history_current n
 JOIN history_events e ON e.id=n.node JOIN history_turns t ON t.seq=n.seq
 WHERE t.state='complete' AND NOT t.stale AND n.project=t.origin
 AND NOT n.split AND NOT EXISTS(SELECT 1 FROM local_context WHERE room=t.room)
 AND NOT EXISTS(SELECT 1 FROM discoveries WHERE room=t.room)
 AND NOT EXISTS(SELECT 1 FROM project_folders WHERE room=t.room)
 AND NOT EXISTS(SELECT 1 FROM follows f WHERE f.project=n.project AND NOT f.allowed);
-- A later simulation can still use the same exact source while the owner
-- allows it. No other turn from the external room is granted.
CREATE VIEW research_origins AS
 SELECT a.experiment,h.turn,b.node,b.project FROM (
    SELECT experiment,id AS path FROM research_paths WHERE experiment IS NOT NULL
    UNION ALL
    SELECT p.experiment,f.path FROM work_probes p JOIN work_visible w ON w.id=p.item
    JOIN research_findings f ON f.room=w.room) a
 JOIN research_evidence b ON b.path=a.path JOIN history_events h ON h.id=b.node
 JOIN history_turns t ON t.seq=h.turn AND t.project=b.project AND t.origin=b.project
 WHERE t.state='complete' AND NOT t.stale AND (SELECT enabled FROM exploration_recall)
 AND NOT EXISTS(SELECT 1 FROM follows f WHERE f.project=b.project AND NOT f.allowed)
 AND NOT EXISTS(SELECT 1 FROM local_context WHERE room=t.room);
-- Live runs must also recheck node-specific visibility. Keep progress history
-- independent of research_nodes because it contains observations itself.
CREATE VIEW research_inputs AS
 SELECT o.experiment,o.turn FROM research_origins o JOIN research_nodes n ON n.node=o.node
 WHERE NOT n.correction;
-- These directed relations retain their roles. A read or a summary cannot
-- consume an alternative as an experiment. Manual links can be undone.
CREATE VIEW research_relations AS
 SELECT turn AS dest,via AS src,kind,created FROM history_events h
 WHERE via>0 AND kind IN ('read','resume','memory','branch')
 AND (kind!='branch' OR NOT EXISTS(SELECT 1 FROM history_events u WHERE u.turn=h.turn AND
       u.via=h.via AND u.kind='unlink' AND u.ref=h.ref AND u.id>h.id))
 UNION ALL SELECT n.correction_turn,n.seq,'correction',r.created
 FROM history_current n JOIN history_events r ON r.id=n.revision WHERE n.correction>0 AND NOT n.split;
