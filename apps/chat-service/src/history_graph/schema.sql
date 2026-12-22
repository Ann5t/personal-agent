-- An event is either a source pointer, an edge between two stages (via ->
-- turn), or an explicit review. Identity is insertion order, not chat order.
-- Never cache a prompt, answer, file name or measurement in this index.

CREATE TABLE history_events(
 id INTEGER PRIMARY KEY AUTOINCREMENT, turn INTEGER NOT NULL, kind TEXT NOT NULL,
 ref INTEGER NOT NULL DEFAULT 0, via INTEGER NOT NULL DEFAULT 0, created INTEGER NOT NULL DEFAULT(unixepoch()),
 version INTEGER NOT NULL DEFAULT 0);
CREATE UNIQUE INDEX history_source ON history_events(kind,ref,turn,via,version)
 WHERE kind!='review';
CREATE INDEX history_user_order ON history_events(turn DESC,id DESC) WHERE kind='user';
CREATE INDEX history_stage_events ON history_events(turn,id);
CREATE INDEX history_references ON history_events(kind,ref,turn);
CREATE INDEX history_from ON history_events(via,id,turn) WHERE via>0;
CREATE INDEX history_to ON history_events(turn,id,via) WHERE via>0;
CREATE INDEX history_user_links ON history_events(turn,via,ref,id)
 WHERE kind IN ('branch','unlink');
CREATE TABLE history_invalidations(id INTEGER PRIMARY KEY, revision INTEGER NOT NULL);
INSERT OR IGNORE INTO history_invalidations VALUES(1,0);
CREATE TABLE history_reviews(
 id INTEGER PRIMARY KEY, node INTEGER NOT NULL, project INTEGER NOT NULL, prior INTEGER NOT NULL,
 adopted INTEGER NOT NULL, split INTEGER NOT NULL, correction INTEGER NOT NULL,
 undoable INTEGER NOT NULL);
CREATE INDEX history_reviewed ON history_reviews(node,id);
CREATE INDEX history_correction ON history_reviews(correction,id) WHERE correction>0;
-- Index the latest reviewed decision, not every word of every chat. A
-- term match identifies a candidate only. Visibility is checked on read.
CREATE TABLE decision_terms(
 project INTEGER,term INTEGER,review INTEGER,
 PRIMARY KEY(project,term,review)) WITHOUT ROWID;
CREATE INDEX decision_revision ON decision_terms(review);
CREATE TRIGGER decision_forgotten AFTER DELETE ON history_reviews BEGIN
 DELETE FROM decision_terms WHERE review=OLD.id;
END;
CREATE TRIGGER correction_forgotten AFTER UPDATE OF correction ON history_reviews
 WHEN NEW.correction<0 BEGIN
 DELETE FROM decision_terms WHERE review=OLD.id;
END;

-- Only the local pointers used to render the stage summary are precomputed.
-- Neighbours and their grants are resolved when the user opens the stage.
CREATE TABLE history_stages(
 turn INTEGER PRIMARY KEY, latest INTEGER NOT NULL, covered INTEGER NOT NULL DEFAULT 0,
 owner INTEGER, answer INTEGER, outcome INTEGER);
CREATE INDEX history_pending ON history_stages(covered,turn) WHERE latest>covered;
CREATE TRIGGER history_append AFTER INSERT ON history_events WHEN NEW.turn>0 BEGIN

 INSERT INTO history_stages(turn,latest) VALUES(NEW.turn,NEW.id)
 ON CONFLICT(turn) DO UPDATE SET latest=excluded.latest;
END;
CREATE TRIGGER history_withdraw BEFORE DELETE ON history_events BEGIN
 UPDATE history_invalidations SET revision=revision+1;
 DELETE FROM history_reviews WHERE node=OLD.id OR id=OLD.id;
 -- A removed correction can no longer be quoted or silently undo itself.
 UPDATE history_reviews SET correction=-1 WHERE correction=OLD.id AND correction>0;
 DELETE FROM history_events WHERE kind='review' AND ref=OLD.id;
 DELETE FROM history_stages WHERE turn=OLD.turn AND OLD.turn>0;
 INSERT INTO history_stages(turn,latest)
  SELECT turn,id FROM history_events WHERE turn=OLD.turn AND OLD.turn>0 AND id<>OLD.id ORDER BY id DESC LIMIT 1;
END;
CREATE TRIGGER history_hide_source AFTER INSERT ON stale_personal BEGIN
 UPDATE history_invalidations SET revision=revision+1;
END;
CREATE TRIGGER history_scope_changed AFTER UPDATE OF project,folder ON rooms
 WHEN NEW.project!=OLD.project OR NEW.folder!=OLD.folder BEGIN
 UPDATE history_invalidations SET revision=revision+1;
END;
CREATE TRIGGER history_project_hidden AFTER UPDATE OF folder ON project_state
 WHEN NEW.folder!=OLD.folder BEGIN
 UPDATE history_invalidations SET revision=revision+1;
END;

-- The live scope always wins, even for a historical query. Discovery rooms
-- live in ordinary chat; their finding may refer to a different project.
CREATE VIEW history_turns AS
 SELECT t.seq,t.room,r.project,t.state,
    CASE WHEN d.initial=t.seq OR x.seq IS NOT NULL THEN d.project ELSE r.project END AS origin,
    d.initial=t.seq AS finding,x.seq IS NOT NULL AS result,
    EXISTS(SELECT 1 FROM stale_personal WHERE turn=t.seq) AS stale
 FROM turns t JOIN rooms r ON r.id=t.room
 LEFT JOIN discoveries d ON d.room=r.id
 LEFT JOIN discovery_results x ON x.seq=t.seq AND x.room=r.id
 WHERE r.folder IN ('inbox','archive')
 AND (r.project=0 OR EXISTS(SELECT 1 FROM project_state p WHERE p.project=r.project AND p.folder='inbox'))
 -- Withdrawing the original finding or its project does not withdraw
 -- later independent turns in the conversation the owner started.
 AND ((t.seq IS NOT d.initial AND x.seq IS NULL) OR (
    (d.project IS NULL OR d.project=0 OR EXISTS(
       SELECT 1 FROM project_state p WHERE p.project=d.project AND p.folder='inbox'))
    AND NOT EXISTS(SELECT 1 FROM source_news n WHERE n.room=r.id AND n.retired=1)));

CREATE VIEW history_nodes AS
 SELECT e.id AS node,t.project,t.origin,t.room,t.seq,
   CASE WHEN e.kind='assistant' AND t.finding THEN 'finding'
        WHEN e.kind='assistant' AND t.result THEN 'result' ELSE e.kind END AS kind,
   e.ref,e.created
 FROM history_events e JOIN history_turns t ON t.seq=e.turn
 WHERE e.via=0 AND e.kind!='review' AND (NOT t.stale OR e.kind IN ('statement','material')) AND
 CASE e.kind
  WHEN 'material' THEN EXISTS(SELECT 1 FROM assets a WHERE a.id=e.ref
    AND a.project=t.project AND a.kind!='loading' AND
    (a.room IS NULL OR (a.room=t.room AND a.turn IS NOT NULL)))
  WHEN 'statement' THEN EXISTS(SELECT 1 FROM available_statements p WHERE p.id=e.ref AND p.source=t.seq)
  WHEN 'proposal' THEN EXISTS(SELECT 1 FROM experiments x WHERE x.id=e.ref AND x.turn=t.seq AND x.project=t.project)
  WHEN 'approval' THEN EXISTS(SELECT 1 FROM experiments x WHERE x.id=e.ref AND x.turn=t.seq AND x.project=t.project)
  WHEN 'trial' THEN EXISTS(SELECT 1 FROM trials a JOIN experiments x ON x.id=a.experiment
    WHERE a.id=e.ref AND x.turn=t.seq AND x.project=t.project)
  WHEN 'observation' THEN EXISTS(SELECT 1 FROM trials a JOIN work_observations x ON x.experiment=a.experiment
    JOIN work_items w ON w.id=x.item WHERE a.id=e.ref AND w.source=t.seq AND w.project=t.origin)
  WHEN 'run' THEN EXISTS(SELECT 1 FROM calculations c WHERE c.id=e.ref AND c.turn=t.seq)
  WHEN 'assignment' THEN EXISTS(SELECT 1 FROM work_steps s JOIN work_visible w ON w.id=s.item
    WHERE s.id=e.ref AND w.source=t.seq)
  ELSE t.state='complete' AND NOT t.stale END;

-- This view is for scoped retrieval. A correction is a pointer to the
-- owner's words; nobody acquires execution rights by reading it.

CREATE VIEW history_current AS
 SELECT n.node,n.project,n.room,n.seq,n.kind,n.ref,coalesce(r.id,n.node) AS revision,
  coalesce(r.adopted,0) AS adopted,coalesce(r.split,0) AS split,
  CASE WHEN coalesce(r.correction,0)=0 THEN 0 ELSE coalesce(u.id,-1) END AS correction,
  u.turn AS correction_turn
 FROM history_nodes n
 LEFT JOIN history_reviews r ON r.id=(SELECT max(id) FROM history_reviews WHERE node=n.node AND project=n.project)
 -- A direct LEFT JOIN to history_nodes materializes the entire graph for
 -- each recalled turn. Check only the pointed-to node and its latest review.
 LEFT JOIN history_events u ON u.id=r.correction AND r.correction>0
  AND EXISTS(SELECT 1 FROM history_nodes x WHERE x.node=u.id AND x.kind='user'
             AND x.project=n.project AND x.origin=n.project)
  AND NOT coalesce((SELECT split OR correction!=0 FROM history_reviews
                    WHERE node=u.id AND project=n.project ORDER BY id DESC LIMIT 1),0)
 WHERE n.origin=n.project;
