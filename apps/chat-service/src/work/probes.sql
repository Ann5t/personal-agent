-- A suggested simulation becomes eligible only after a selected watch and
-- an independently authorized lab. Physical controls are never eligible.
CREATE TABLE work_probes(
 experiment INTEGER PRIMARY KEY,item INTEGER NOT NULL,step INTEGER UNIQUE NOT NULL,
 program TEXT NOT NULL, hypothesis TEXT NOT NULL, distinction TEXT NOT NULL,
 used INTEGER NOT NULL DEFAULT 0,
 UNIQUE(item,program),UNIQUE(item,hypothesis));
CREATE INDEX work_probe_history ON work_probes(item,experiment);
CREATE TRIGGER work_close_aux_grant AFTER UPDATE OF allowed ON follows WHEN NEW.allowed=0 BEGIN
 UPDATE experiments SET state='paused',reason='补充来源的范围已关闭',control=control+1,rev=rev+1
 WHERE background AND state IN ('queued','running') AND id IN (
   SELECT p.experiment FROM work_probes p JOIN work_items w ON w.id=p.item
   JOIN lab_sources s ON p.experiment=s.experiment JOIN turns t ON t.seq=s.turn
   JOIN rooms r ON r.id=t.room WHERE s.turn!=w.source AND w.project!=NEW.project AND r.project=NEW.project);
END;
CREATE VIEW work_observations AS
 SELECT p.item,p.experiment,p.used,e.best,e.completed,e.state,e.plan FROM work_probes p
 JOIN experiments e ON e.id=p.experiment JOIN work_visible w ON w.id=p.item
 WHERE e.project=w.project AND e.background AND e.state IN ('target','limit','flat','ended')
 AND e.best IS NOT NULL AND e.completed>0 AND EXISTS(
   SELECT 1 FROM trials t WHERE t.experiment=e.id AND t.step=e.completed AND t.state='ok')
 AND NOT EXISTS(SELECT 1 FROM lab_sources s WHERE s.experiment=e.id AND (
      EXISTS(SELECT 1 FROM work_blocked WHERE turn=s.turn) OR
      EXISTS(SELECT 1 FROM stale_personal WHERE turn=s.turn) OR
      NOT EXISTS(SELECT 1 FROM turns t JOIN rooms r ON t.room=r.id AND r.folder='inbox'
          WHERE t.seq=s.turn AND t.state='complete' AND (s.turn=w.source OR (
           (r.project=e.project OR EXISTS(SELECT 1 FROM follows f WHERE f.project=r.project AND f.allowed)
            OR EXISTS(SELECT 1 FROM research_origins a WHERE a.experiment=e.id AND a.turn=s.turn))
           AND NOT EXISTS(SELECT 1 FROM local_context WHERE room=t.room))))));
CREATE TRIGGER work_observed AFTER UPDATE OF issued,ended ON work_steps
 WHEN (NEW.issued IS NOT NULL OR NEW.state='failed') AND NEW.mode='spare' BEGIN
 UPDATE work_probes SET used=1 WHERE experiment=NEW.observation;
 UPDATE work_clues SET used=1 WHERE item=NEW.item AND turn IN
  (SELECT turn FROM work_supplements WHERE step=NEW.id AND external=1);
END;
CREATE TRIGGER work_unwatch AFTER UPDATE OF watching ON work_items
 WHEN NEW.watching=0 AND OLD.watching=1 BEGIN
 UPDATE experiments SET state='paused',reason='已取消这条跟进',control=control+1,rev=rev+1
 WHERE background AND state IN ('queued','running') AND id IN
   (SELECT experiment FROM work_probes WHERE item=OLD.id);
 DELETE FROM work_clues WHERE item=OLD.id AND used=0;
END;
CREATE TRIGGER work_probe_forget AFTER DELETE ON work_items BEGIN
 UPDATE experiments SET state='paused',reason='跟进来源不可用',control=control+1,rev=rev+1
 WHERE background AND state IN ('queued','running') AND id IN
    (SELECT experiment FROM work_probes WHERE item=OLD.id);
 DELETE FROM work_probes WHERE item=OLD.id;
END;
CREATE TRIGGER work_forget_observation BEFORE DELETE ON experiments BEGIN
 INSERT OR IGNORE INTO stale_personal SELECT output FROM work_steps WHERE output IS NOT NULL AND observation=OLD.id;
 UPDATE work_steps SET state='interrupted',ended=unixepoch(),reason='原实验已撤回'
 WHERE observation=OLD.id AND ended IS NULL;
 DELETE FROM work_probes WHERE experiment=OLD.id;
END;
CREATE TRIGGER work_probe_source_closed AFTER INSERT ON stale_personal BEGIN
 UPDATE experiments SET state='paused',reason='实验依据已撤回',control=control+1,rev=rev+1
 WHERE background AND state IN ('queued','running') AND id IN
    (SELECT experiment FROM lab_sources WHERE turn=NEW.turn);
END;
