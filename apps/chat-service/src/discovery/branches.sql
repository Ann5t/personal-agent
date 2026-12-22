-- A problem can have many alternatives. Reading a finding or changing its
-- title never grants the right to keep working on it. Source bodies stay
-- with their owning turns. The keys are for comparison, not display.
CREATE TABLE research_paths(
    id INTEGER PRIMARY KEY AUTOINCREMENT, project INTEGER NOT NULL,
    root TEXT NOT NULL, method TEXT NOT NULL, probe TEXT NOT NULL,
    previous INTEGER, experiment INTEGER UNIQUE,
    created INTEGER NOT NULL DEFAULT (unixepoch()),
    UNIQUE(project,root,method,probe));
CREATE INDEX research_method ON research_paths(project,method,probe);
CREATE TABLE research_basis(
    path INTEGER NOT NULL, turn INTEGER NOT NULL,
    quote TEXT NOT NULL, statement TEXT NOT NULL, PRIMARY KEY(path,turn,quote)) WITHOUT ROWID;
CREATE INDEX research_turn ON research_basis(turn,path);
CREATE INDEX research_statement ON research_basis(statement,path);
CREATE INDEX research_quote ON research_basis(quote,path);
CREATE TABLE research_findings(
    room INTEGER PRIMARY KEY, path INTEGER NOT NULL,
    presented INTEGER NOT NULL DEFAULT (unixepoch()));
CREATE INDEX research_result ON research_findings(path);
CREATE TRIGGER forget_research_basis AFTER DELETE ON turns BEGIN
    DELETE FROM research_basis WHERE turn=OLD.seq;
END;
CREATE TRIGGER forget_research_room AFTER DELETE ON rooms BEGIN
    DELETE FROM research_findings WHERE room=OLD.id;
END;
CREATE TRIGGER forget_research_project AFTER DELETE ON projects BEGIN
    DELETE FROM research_paths WHERE project=OLD.id;
END;
CREATE TRIGGER forget_research_path AFTER DELETE ON research_paths BEGIN
    DELETE FROM research_basis WHERE path=OLD.id;
    DELETE FROM research_findings WHERE path=OLD.id;
END;
CREATE VIEW occupied_research AS
 SELECT p.project,p.root,p.id AS path,e.state='running' OR EXISTS(
   SELECT 1 FROM trials t WHERE t.experiment=e.id AND t.state='running') AS running
 FROM research_paths p
 JOIN experiments e ON e.id=p.experiment
 WHERE e.background=1 AND (e.state IN ('queued','running') OR EXISTS(
   SELECT 1 FROM trials t WHERE t.experiment=e.id AND t.state='running'))
 UNION ALL
 SELECT p.project,p.root,p.id,1 FROM research_paths p
 JOIN research_findings a ON a.path=p.id JOIN work_items w ON w.room=a.room
 JOIN work_steps s ON s.item=w.id WHERE s.mode='spare' AND s.ended IS NULL
 AND (s.state='running' OR s.issued IS NOT NULL);
