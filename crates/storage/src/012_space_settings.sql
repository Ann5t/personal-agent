ALTER TABLE spaces ADD COLUMN instructions TEXT NOT NULL DEFAULT '';
ALTER TABLE spaces ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0 CHECK(pinned IN(0,1));
ALTER TABLE spaces ADD COLUMN removed INTEGER;
CREATE INDEX spaces_removed ON spaces(removed) WHERE removed IS NOT NULL;
DROP VIEW assistant_spaces;
CREATE VIEW assistant_spaces AS
 SELECT s.id,s.title,s.parent FROM spaces s LEFT JOIN spaces p ON p.id=s.parent
 WHERE s.archived=0 AND s.removed IS NULL AND p.removed IS NULL AND coalesce(p.archived,0)=0
 AND NOT EXISTS(SELECT 1 FROM inbox_excluded e WHERE e.space=s.id OR e.space=s.parent);
